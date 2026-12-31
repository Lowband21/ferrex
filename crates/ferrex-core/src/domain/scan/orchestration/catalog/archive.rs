//! Optional post-publication work. A single scanner owns the rate limit,
//! including redirects and requests from concurrent libraries.
mod protocol;
#[cfg(test)]
mod tests;

use super::{LibraryId, Mutex, PostgresCatalogRepository, WalkControl};
use crate::database::repositories::catalog::CoverCandidate;
use protocol::{Failure, Reply, Transport};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout_at};

#[derive(Debug, Default)]
struct Pace {
    next: Option<Instant>,
    unavailable: Option<Instant>,
}

#[derive(Debug)]
pub(super) struct Archive {
    transport: Box<dyn Transport>,
    pace: Mutex<Pace>,
}

impl Archive {
    pub(super) fn new() -> Option<Self> {
        Some(Self {
            transport: Box::new(protocol::client()?),
            pace: Mutex::default(),
        })
    }

    async fn request(
        &self,
        repo: &PostgresCatalogRepository,
        cover: &CoverCandidate,
        control: &WalkControl,
    ) -> Result<(Vec<u8>, u32, u32), Failure> {
        let mut url = format!(
            "https://coverartarchive.org/release/{}/front-500",
            cover.release
        );
        let mut image = None;
        for hop in 0..=3 {
            control
                .checkpoint()
                .await
                .map_err(|_| Failure::Superseded)?;
            let mut pace = self.pace.lock().await;
            if pace.unavailable.is_some_and(|until| until > Instant::now()) {
                return Err(Failure::Superseded);
            }
            if let Some(next) = pace.next {
                sleep_until(next).await;
            }
            // Recheck after waiting. Run no requests for a new generation,
            // hidden library, changed release, competing pin or local cover.
            if !repo.needs_front(cover).await.unwrap_or(false)
                || control.state() != super::ScanState::Running
            {
                return Err(Failure::Superseded);
            }
            pace.next = Some(Instant::now() + Duration::from_secs(1));
            let response = self.transport.fetch(&url).await;
            if let Err(Failure::Unavailable(seconds)) = &response {
                pace.unavailable =
                    Some(Instant::now() + Duration::from_secs(*seconds as u64));
            }
            drop(pace);
            match response? {
                Reply::Jpeg(bytes) => return protocol::normalize(bytes).await,
                Reply::Redirect(to) if hop < 3 && to != url => {
                    let id = protocol::redirect(&to, cover.release)
                        .ok_or(Failure::Invalid)?;
                    if image.as_deref().is_some_and(|previous| previous != id) {
                        return Err(Failure::Invalid);
                    }
                    image = Some(id.to_owned());
                    url = to;
                }
                Reply::Redirect(_) => return Err(Failure::Invalid),
            }
        }
        Err(Failure::Invalid)
    }

    pub(super) async fn fill(
        &self,
        repo: &PostgresCatalogRepository,
        library: LibraryId,
        generation: i64,
        control: &WalkControl,
    ) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let Ok(candidates) = repo.missing_fronts(library, generation).await
        else {
            tracing::warn!("Could not check for missing Music covers");
            return;
        };
        for cover in candidates {
            if control.checkpoint().await.is_err() {
                return;
            }
            if !cover.cached && Instant::now() >= deadline {
                continue;
            }
            let (picture, retry) = if cover.cached {
                (None, None)
            } else {
                match timeout_at(deadline, self.request(repo, &cover, control))
                    .await
                {
                    Ok(Ok(picture)) => (Some(picture), None),
                    Ok(Err(Failure::Unavailable(seconds))) => {
                        (None, Some(seconds))
                    }
                    Ok(Err(Failure::Invalid | Failure::Missing)) => {
                        (None, Some(86400))
                    }
                    Ok(Err(Failure::Superseded)) | Err(_) => continue,
                }
            };
            if control.checkpoint().await.is_err() {
                return;
            }
            if repo.publish_front(&cover, picture, retry).await.is_err() {
                tracing::warn!("Could not save a Music cover result");
                return;
            }
        }
    }
}
