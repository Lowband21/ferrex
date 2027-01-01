//! Posters of titles that a source has and no library.
//!
//! Consoles never ask a provider themselves. It would learn who looks at what,
//! and a page on the Internet cannot show a picture from inside a house.

use super::Origins;
use crate::infra::review::art;
use axum::body::Bytes;
use ferrex_console::origins::COVER;
use ferrex_core::infra::media::artwork::fitted_artwork;
use std::{
    path::Path,
    time::{Duration, SystemTime},
};
use tokio::{fs, sync::Semaphore};
use tracing::{debug, warn};
use url::Url;
use uuid::Uuid;

/// The longer side of one, as many dots as a list needs on a sharp screen.
const LONGEST: u32 = 513;
/// So many are fetched at once. A page has a hundred of them.
static AT_ONCE: Semaphore = Semaphore::const_new(6);
/// Nobody asks for one that was not there again for so long.
const MISSING: Duration = Duration::from_secs(86_400);

/// Where a console gets a poster that a source says is at `cover`.
pub fn address(origin: Uuid, offer: Uuid, cover: &str) -> Option<String> {
    let at = Url::parse(cover).ok()?;
    // Most of them are pictures of TMDB, which this server knows how to get.
    if at.host_str() == Some("image.tmdb.org") {
        let name = at.path().rsplit('/').next()?;
        return art::address(art::SMALL, name);
    }
    let here = COVER.replace("{id}", &origin.to_string());
    Some(here.replace("{offer}", &offer.to_string()))
}

/// The poster of an offer as a JPEG, from the `cache` or from its source.
pub async fn picture(
    origins: &Origins,
    cache: &Path,
    origin: Uuid,
    offer: Uuid,
    cover: &str,
) -> Option<Bytes> {
    let folder = cache.join("covers");
    // Another address is another picture.
    let name = Uuid::new_v5(&offer, cover.as_bytes());
    let path = folder.join(format!("{name}.jpg"));
    if let Ok(known) = fs::read(&path).await
        && (!known.is_empty() || is_recent(&path).await)
    {
        return (!known.is_empty()).then(|| known.into());
    }
    let _turn = AT_ONCE.acquire().await.ok()?;
    let connection = origins.get(origin).await.ok()?;
    let found = connection.provider().picture(cover).await;
    let found = found.map_err(|error| error.code());
    let small = match found {
        Ok(found) => {
            // Reading a picture takes a while, and it is somebody else's.
            let small = move || fitted_artwork(&found, LONGEST);
            let small = tokio::task::spawn_blocking(small).await;
            small.unwrap_or(Err("it breaks the reader"))
        }
        Err(why) => Err(why),
    };
    let small = match small {
        Ok((small, ..)) => small,
        Err(why) => {
            debug!(%offer, why, "a source has no poster");
            Vec::new()
        }
    };
    if let Err(error) = art::keep(&folder, path, &small).await {
        warn!(%offer, %error, "a poster was not kept");
    }
    art::forget_old(&folder).await;
    (!small.is_empty()).then(|| small.into())
}

async fn is_recent(path: &Path) -> bool {
    let Ok(about) = fs::metadata(path).await else {
        return false;
    };
    let age = about.modified().ok();
    let age = age.and_then(|at| SystemTime::now().duration_since(at).ok());
    age.is_some_and(|age| age < MISSING)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_gets_every_poster_from_this_server() {
        let [origin, offer] = [1, 2].map(Uuid::from_u128);
        let at = |cover: &str| address(origin, offer, cover);
        for size in ["w600_and_h900_bestv2", "original", "w185"] {
            let cover = format!("https://image.tmdb.org/t/p/{size}/8Y43.jpg");
            assert_eq!(
                at(&cover).as_deref(),
                Some("/api/v1/admin/review/art/w185/8Y43.jpg")
            );
        }
        let other = at("http://tv.example.org:8080/images/1.jpg").unwrap();
        assert_eq!(
            other,
            format!("/api/v1/admin/origins/{origin}/offers/{offer}/cover")
        );
        assert_eq!(at("https://image.tmdb.org/t/p/w185/..%2f"), None);
        assert_eq!(at("nonsense"), None);
    }
}
