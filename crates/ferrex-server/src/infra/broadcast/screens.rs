//! A screen is a short-lived bearer for this one HLS presentation only.
//! Retaining the parent-bound playback grant server-side lets each request
//! observe revocation without sending a Ferrex login to a video decoder.
use super::{
    Problem, Service,
    service::{permitted, unavailable},
    tuner::{Consumer, Subscription, Window},
    wire::{AirTime, OnAir, ROOT, Reception, Screen, Tune},
};
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    body::Body,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use ferrex_core::domain::{
    content_access::AuthorizedCorpus,
    users::{
        auth::domain::services::AuthenticationError,
        rbac::permissions::MEDIA_STREAM,
    },
};
use parking_lot::Mutex;
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

const IDLE: Duration = Duration::from_secs(100);

/// Once the decoder has received a media playlist it reloads that URL
/// as media. A slow or newly restored caption feed must not change that
/// URL into a multivariant playlist halfway through playback.
#[derive(Default)]
struct Presentation {
    master: OnceLock<bool>,
    compatible: Option<super::compatible::Copy>,
}
impl Presentation {
    fn new(compatible: bool) -> Arc<Self> {
        Arc::new(Self {
            master: OnceLock::new(),
            compatible: compatible.then(super::compatible::Copy::default),
        })
    }
    fn master(&self, has_video: bool, has_subtitles: bool) -> bool {
        has_video && *self.master.get_or_init(|| has_subtitles)
    }
}

struct Viewer {
    owner: Uuid,
    source: Uuid,
    published: Option<Uuid>,
    key: Uuid,
    grant: String,
    target: Tune,
    presentation: Arc<Presentation>,
    window: Window,
    tap: Option<Subscription>,
    renewed: Instant,
}

#[derive(Default)]
pub(super) struct Screens(Mutex<HashMap<Uuid, Viewer>>);

impl Screens {
    pub fn expire(&self) {
        self.0.lock().retain(|_, s| s.renewed.elapsed() < IDLE);
    }
    /// A player can finish watching the growing feed after publication.
    /// Follow any subsequent library grant changes, without making each
    /// decoder request wait for the scheduler. Trash retires the ticket.
    pub fn follow(&self, ledger: &super::schedule::Ledger) {
        self.0.lock().retain(|_, viewer| {
            let Tune::Recording { recording } = viewer.target else {
                return true;
            };
            let Some(job) = ledger.jobs.get(&recording) else {
                return false;
            };
            viewer.published = job.detail.media.map(|media| media.library);
            job.owner == viewer.owner
                && job.detail.status != super::wire::Status::Deleted
        });
    }
    pub fn using(&self, recording: Uuid) -> bool {
        self.0
            .lock()
            .values()
            .any(|s| s.target == Tune::Recording { recording })
    }
    pub fn clear(&self) {
        self.0.lock().clear();
    }
}

impl Service {
    /// An idle player may never observe a denied request before someone
    /// restores the grant. Retire its ticket and release the tuner now.
    /// A growing local recording follows its library grants independently.
    pub(crate) fn restrict_live(&self, origin: Uuid, viewers: &[Uuid]) {
        self.screens.0.lock().retain(|_, screen| {
            screen.tap.is_none()
                || self.source(screen.source).and_then(|s| s.origin())
                    != Some(origin)
                || viewers.contains(&screen.owner)
        });
    }

    pub(crate) async fn open(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        target: Tune,
        grant: String,
        compatible: bool,
    ) -> AppResult<Screen> {
        let owner = corpus.account_id();
        let Tune::Channel { channel } = target else {
            return Err(AppError::bad_request(
                "Open growing media with its recording owner",
            ));
        };
        let lineups = self.lineups.read().clone();
        let (source, station, local) =
            self.channel(&lineups, corpus, channel).await?;
        let capacity = self
            .capacity(source, local)
            .await
            .map_err(|p| AppError::conflict(p.to_string()))?;
        let mut screens = self.screens.0.lock();
        let previous = screens
            .values()
            .find(|s| s.owner == owner)
            .and_then(|s| s.tap.as_ref());
        let tap = self
            .hub
            .switch(
                &self.engine,
                source,
                station,
                capacity,
                Consumer { id, owner },
                super::tuner::Use::Viewer(previous),
            )
            .map_err(|p| AppError::conflict(p.to_string()))?;
        screens.retain(|_, s| s.owner != owner);
        Ok(self.install(
            &mut screens,
            id,
            Viewer {
                published: None,
                presentation: Presentation::new(
                    compatible && source.mode == super::CaptureMode::Copy,
                ),
                owner,
                source: source.id,
                window: tap.window.clone(),
                tap: Some(tap),
                target,
                key: Uuid::new_v4(),
                renewed: Instant::now(),
                grant,
            },
        ))
    }

    pub(crate) async fn open_recording(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        recording: Uuid,
        grant: String,
        compatible: bool,
    ) -> AppResult<Screen> {
        let owner = corpus.account_id();
        let state = self.schedule.lock().await;
        let job = state
            .ledger
            .jobs
            .get(&recording)
            .filter(|j| {
                j.owner == owner
                    && matches!(
                        j.detail.status,
                        super::wire::Status::Recording
                            | super::wire::Status::Finalizing
                    )
                    && self
                        .source(j.source)
                        .is_some_and(|s| permitted(s, corpus))
            })
            .ok_or_else(unavailable)?;
        let window =
            self.growing
                .read()
                .get(&recording)
                .cloned()
                .ok_or_else(|| {
                    AppError::conflict(
                        "Refresh Recordings to see if playback is ready.",
                    )
                })?;
        let mut screens = self.screens.0.lock();
        screens.retain(|_, s| s.owner != owner);
        Ok(self.install(
            &mut screens,
            id,
            Viewer {
                published: None,
                owner,
                source: job.source,
                presentation: Presentation::new(compatible),
                window,
                tap: None,
                target: Tune::Recording { recording },
                key: Uuid::new_v4(),
                renewed: Instant::now(),
                grant,
            },
        ))
    }

    fn install(
        &self,
        entries: &mut HashMap<Uuid, Viewer>,
        id: Uuid,
        viewer: Viewer,
    ) -> Screen {
        let screen = Screen {
            id,
            manifest: format!(
                "{ROOT}/screens/{id}/index.m3u8?key={}",
                viewer.key
            ),
            window_seconds: u32::from(self.config.storage.buffer_minutes) * 60,
            start_at_beginning: matches!(viewer.target, Tune::Recording { .. }),
        };
        entries.insert(id, viewer);
        screen
    }

    pub(crate) fn observe_position(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        position_ms: Option<u64>,
    ) {
        let Some(at) = position_ms else { return };
        let mut screens = self.screens.0.lock();
        if let Ok(viewer) = self.admitted(&mut screens, id, corpus)
            && let Tune::Recording { recording } = viewer.target
        {
            self.positions.observe(
                recording,
                at,
                viewer.window.read().duration_ms,
            );
        }
    }

    pub(crate) fn close(&self, actor: Uuid, id: Uuid) {
        self.screens
            .0
            .lock()
            .retain(|key, s| *key != id || s.owner != actor);
    }

    /// A revoked viewer must open a new screen even if access is later
    /// restored. A request from another account cannot retire this viewer.
    fn admitted<'a>(
        &self,
        entries: &'a mut HashMap<Uuid, Viewer>,
        id: Uuid,
        corpus: &AuthorizedCorpus,
    ) -> AppResult<&'a mut Viewer> {
        let Entry::Occupied(entry) = entries.entry(id) else {
            return Err(unavailable());
        };
        let viewer = entry.get();
        if viewer.owner != corpus.account_id() {
            return Err(unavailable());
        }
        if viewer.renewed.elapsed() >= IDLE
            || viewer.published.is_some_and(|library| {
                !corpus.permits_library(ferrex_core::types::LibraryId(library))
            })
            || !self
                .source(viewer.source)
                .is_some_and(|s| permitted(s, corpus))
        {
            entry.remove();
            return Err(unavailable());
        }
        Ok(entry.into_mut())
    }

    pub(crate) fn check_screen(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> AppResult<()> {
        self.admitted(&mut self.screens.0.lock(), id, corpus)
            .map(|_| ())
    }

    pub(crate) async fn renew(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        grant: String,
    ) -> AppResult<Reception> {
        let live_source = self
            .screens
            .0
            .lock()
            .get(&id)
            .filter(|v| v.owner == corpus.account_id() && v.tap.is_some())
            .map(|v| v.source);
        let capacity = if let Some(source) = live_source
            .and_then(|id| self.source(id))
            .filter(|s| s.origin().is_some())
        {
            if !self.may_tune(source, corpus.account_id()).await {
                self.close(corpus.account_id(), id);
                return Err(unavailable());
            }
            match self.capacity(source, 0).await {
                Ok(limit) => Some(limit),
                Err(Problem::Login) => {
                    self.close(corpus.account_id(), id);
                    return Err(unavailable());
                }
                _ => None,
            }
        } else {
            None
        };
        // Observe an imminent reservation without disclosing the station,
        // title or account. Renewal never queues behind a recording commit.
        let schedule = self.schedule.try_lock().ok();
        let mut screens = self.screens.0.lock();
        let viewer = self.admitted(&mut screens, id, corpus)?;
        viewer.grant = grant;
        viewer.renewed = Instant::now();
        let warning = if let Some(schedule) = &schedule
            && viewer.tap.as_ref().is_some_and(|tap| !tap.recording())
            && let Some(source) = self.source(viewer.source)
            && let Some(directory) = self.lineups.read().get(&viewer.source)
            && self.hub.used(viewer.source)
                >= capacity.unwrap_or(directory.streams)
        {
            let now = chrono::Utc::now().timestamp();
            schedule
                .ledger
                .jobs
                .values()
                .any(|job| {
                    job.source == viewer.source
                        && job.detail.status == super::wire::Status::Upcoming
                        && job.detail.start <= now + 90
                        && job.detail.end > now
                        && (!source.share
                            || !self.hub.tuned(job.detail.channel))
                })
                .then(|| {
                    "A recording starts soon and may need this tuner."
                        .to_owned()
                })
        } else {
            None
        };
        let mut report = {
            let w = viewer.window.read();
            Reception {
                start_ms: w.start_ms,
                duration_ms: w.duration_ms,
                first_ms: w.parts.front().map(|p| p.at),
                ended: w.ended,
                problem: w.problem.map(|p| p.to_string()).or(warning),
                air: None,
            }
        };
        let Tune::Channel { channel } = viewer.target else {
            return Ok(report);
        };
        let source = viewer.source;
        drop(screens);
        let own_recording = schedule.as_ref().map(|s| {
            s.ledger.jobs.values().any(|j| {
                j.owner == corpus.account_id()
                    && j.detail.channel == channel
                    && j.detail.status == super::wire::Status::Recording
            })
        });
        drop(schedule);
        // A station selected from a week of search results still needs its
        // actual on-air title. Renew just the visible labels with the screen.
        let dir = self.lineups.read().get(&source).cloned();
        if let Some(station) = dir
            .as_ref()
            .and_then(|d| d.channels.iter().find(|c| c.station.id == channel))
        {
            let now = chrono::Utc::now().timestamp();
            let from = report
                .first_ms
                .map_or(now, |at| at.div_euclid(1000))
                .min(now);
            // Keep recent titles and the next listing. A long buffer of very
            // short bulletins must not turn heartbeats into full guide reads.
            let programmes = &station.station.programmes;
            let boundary = programmes.partition_point(|p| p.start <= now);
            let listings = programmes[boundary.saturating_sub(32)
                ..(boundary + 2).min(programmes.len())]
                .iter()
                .filter(|p| p.end > from)
                .map(AirTime::from)
                .collect();
            report.air = Some(OnAir {
                channel,
                station: station.station.name.clone(),
                number: station.station.number.clone(),
                now,
                own_recording,
                listings,
                can_record: !report.ended
                    && self
                        .source(source)
                        .is_some_and(|s| s.can_record(corpus.account_id())),
            });
        }
        Ok(report)
    }

    async fn delivery(
        &self,
        state: &AppState,
        id: Uuid,
        key: Uuid,
    ) -> AppResult<(Window, bool, Arc<Presentation>)> {
        let (owner, source, grant, live) = {
            let screens = self.screens.0.lock();
            let viewer = screens
                .get(&id)
                .filter(|s| s.key == key && s.renewed.elapsed() < IDLE)
                .ok_or_else(unavailable)?;
            (
                viewer.owner,
                viewer.source,
                viewer.grant.clone(),
                viewer.tap.is_some(),
            )
        };
        let auth = state
            .auth_service()
            .validate_session_token(&grant)
            .await
            .map_err(|e| {
                // A renewal can race an older segment request. Only the
                // session that actually expired can surrender its tuner.
                if matches!(e, AuthenticationError::SessionExpired)
                    && let Entry::Occupied(entry) =
                        self.screens.0.lock().entry(id)
                    && entry.get().grant == grant
                {
                    entry.remove();
                }
                unavailable()
            })?;
        if auth.playback_media_id != Some(id) || auth.user_id != owner {
            return Err(unavailable());
        }
        // A shared account can lose its Live TV capability between player
        // renewals. Check before releasing any more of its live buffer.
        if live
            && let Some(origin) = self.source(source).and_then(|s| s.origin())
            && (!self.engine.accounts.may_watch(origin, owner).await
                || matches!(
                    self.engine.accounts.capacity(origin).await,
                    Err(Problem::Login)
                ))
        {
            self.close(owner, id);
            return Err(unavailable());
        }
        let corpus = self
            .work
            .content_access
            .resolve_corpus(owner)
            .await
            .map_err(|_| unavailable())?;
        let permissions = self
            .work
            .rbac
            .get_user_permissions(owner)
            .await
            .map_err(|_| unavailable())?;
        if !permissions.allows(MEDIA_STREAM) {
            self.close(owner, id);
            return Err(unavailable());
        }
        // Tickets authorize a particular screen on the original volume.
        // A replacement mount must not supply its captions or video.
        let disk = &self.engine.disk;
        let available = if live {
            disk.buffers_available()
        } else {
            disk.captures_available()
        };
        if !available {
            return Err(AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                Problem::Storage.to_string(),
            ));
        }
        let mut screens = self.screens.0.lock();
        let viewer = self.admitted(&mut screens, id, &corpus)?;
        if viewer.key != key {
            return Err(unavailable());
        }
        Ok((
            viewer.window.clone(),
            matches!(viewer.target, Tune::Recording { .. }),
            viewer.presentation.clone(),
        ))
    }

    pub(crate) async fn deliver(
        &self,
        state: &AppState,
        id: Uuid,
        key: Uuid,
        name: &str,
        cursor: Option<u64>,
    ) -> AppResult<Response> {
        let (window, from_start, presentation) =
            self.delivery(state, id, key).await?;
        let subtitle = match name {
            "text0.m3u8" => Some(0),
            "text1.m3u8" => Some(1),
            _ => None,
        };
        let mut response = if matches!(name, "index.m3u8" | "stream.m3u8")
            || subtitle.is_some()
        {
            let started = Instant::now();
            // A decoder should never receive an empty, successful playlist.
            while window.read().parts.is_empty()
                && started.elapsed() < Duration::from_secs(18)
            {
                if window.read().problem.is_some() || window.read().ended {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(125)).await;
            }
            if started.elapsed() > Duration::from_secs(2) {
                self.delivery(state, id, key).await?;
            }
            let body = {
                let w = window.read();
                if name == "index.m3u8"
                    && presentation
                        .master(!w.parts.is_empty(), !w.languages.is_empty())
                {
                    Ok(w.master(key, cursor))
                } else if let Some(i) = subtitle {
                    if i >= w.languages.len() {
                        return Err(unavailable());
                    }
                    w.rendition(key, from_start, cursor, Some(i))
                } else {
                    w.playlist(key, from_start, cursor)
                }
            }
            .map_err(|p| {
                AppError::new(
                    if p == Problem::Busy {
                        StatusCode::CONFLICT
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    },
                    p.to_string(),
                )
            })?;
            (
                [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
                body,
            )
                .into_response()
        } else if let Some(stem) = name.strip_suffix(".vtt") {
            let (serial, index) =
                stem.split_once('.').ok_or_else(unavailable)?;
            let serial = serial.parse().map_err(|_| unavailable())?;
            let index = index.parse::<usize>().map_err(|_| unavailable())?;
            let (part, language) = {
                let w = window.read();
                let part = w.part(serial).cloned().ok_or_else(unavailable)?;
                let language =
                    w.languages.get(index).cloned().ok_or_else(unavailable)?;
                (part, language)
            };
            (
                [(header::CONTENT_TYPE, "text/vtt; charset=utf-8")],
                super::captions::webvtt(&part, &language).await,
            )
                .into_response()
        } else {
            let serial = name
                .strip_suffix(".ts")
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(unavailable)?;
            let part =
                window.read().part(serial).cloned().ok_or_else(|| {
                    AppError::new(
                        StatusCode::GONE,
                        "Outside the current live window",
                    )
                })?;
            let copy = if let Some(view) = &presentation.compatible {
                let result =
                    view.part(self.inspector.marker_tools(), &part).await;
                // Conversion can outlive a grant or a replaced screen.
                self.delivery(state, id, key).await?;
                result.map_err(|problem| {
                    AppError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        problem.to_string(),
                    )
                })?
            } else {
                None
            };
            let (body, bytes) = if let Some(data) = copy {
                let size = data.len();
                (Body::from(data), size as u64)
            } else {
                let file = tokio::fs::File::open(&part.path)
                    .await
                    .map_err(|_| unavailable())?;
                (Body::from_stream(ReaderStream::new(file)), part.bytes)
            };
            (
                [
                    (header::CONTENT_TYPE, "video/mp2t".to_owned()),
                    (header::CONTENT_LENGTH, bytes.to_string()),
                ],
                body,
            )
                .into_response()
        };
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("private, no-store"),
        );
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::Presentation;

    #[test]
    fn a_late_caption_track_keeps_the_open_screen_on_its_original_playlist() {
        let original = Presentation::default();
        assert!(!original.master(true, false));
        assert!(!original.master(true, true));
        let second = Presentation::default();
        // An unsuccessful request during startup must not pin the type.
        assert!(!second.master(false, false));
        assert!(second.master(true, true));
        assert!(second.master(true, false));
    }
}
