//! The watch reads a detail page makes, as Android's `WatchRepository` makes
//! them (`OkHttpWatchStateTransport.kt`, `WatchStateModels.kt`):
//! - a movie's or episode's progress, and each episode of a season it
//!   checks for resume: `GET /api/v1/media/{id}/progress`
//!   ([`decode_media_progress`]);
//! - a series' watch status with its next episode:
//!   `GET /api/v1/watch/series/{tmdb_id}` ([`SeriesWatch::decode`]);
//! - the next episode alone, Android's fallback when the status read failed:
//!   `GET /api/v1/watch/series/{tmdb_id}/next` ([`decode_next_episode`]).
//!
//! Each decoder takes the identity it asked for and checks the answer names
//! it, as Android does. The watch handlers answer refusals as plain text, so
//! [`ResponseError`] classifies them by status alone.
//!
//! Tolerance, applied to the JSON before the server's types read it:
//! - a null or absent `percentage` reads as unknown. The server writes null
//!   when it divides by a zero duration. Android's decoder fails on a null
//!   and reads an absent one as 0; this is one of the divergences from
//!   Android that `docs/client-contracts.md` lists.
//! - an unknown episode state reads as unwatched, and an unknown next-episode
//!   reason as [`NextEpisodeReason::Unknown`], as Android reads them (a string
//!   it maps, and a string it keeps).
use crate::{
    WINDOW_MAX,
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::types::media_progress::MediaProgressResponse,
    types::watch::{EpisodeStatus, NextEpisode, NextReason, SeriesWatchStatus},
};
use serde_json::Value;
use uuid::Uuid;

/// The most bytes a progress or next-episode response may have.
pub const WATCH_ITEM_MAX_BYTES: usize = 64 * 1024;

/// The most bytes a series watch status may have: room for tens of thousands
/// of episodes.
pub const SERIES_WATCH_MAX_BYTES: usize = 4 * 1024 * 1024;

/// One item's progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaProgress {
    /// Seconds watched; 0 for an item completed without stored progress.
    pub position_seconds: f32,
    /// The item's length in seconds; 0 for an item completed without stored
    /// progress.
    pub duration_seconds: f32,
    /// `position / duration * 100`, or 100 for an item completed without
    /// stored progress; None when the server could not compute it (a zero
    /// duration).
    pub percentage: Option<f32>,
    /// The account finished it.
    pub is_completed: bool,
}

/// Decode a response of `GET /api/v1/media/{id}/progress` for
/// `requested_media_id` from its HTTP status, its `Retry-After` header as
/// received (or None), and its body. `Ok(None)` is an item with neither
/// progress nor a completion.
///
/// `requested_media_id` is the logical movie or episode ID, never a playable
/// file's: the route also takes a file ID, but it answers with the item's
/// logical ID, which then matches no request.
///
/// It checks the answer names the requested item (a request ID that is not a
/// UUID matches no answer) and that position, duration and percentage are
/// not negative.
///
/// The endpoint's refusals: `NotFound` (no code) when the item does not exist
/// or the account may not read it; `Rejected` (400, no code) when the ID
/// names no movie or episode; `ServerFailure` when the server could not read
/// watch state.
pub fn decode_media_progress(
    requested_media_id: &str,
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<Option<MediaProgress>, ResponseError> {
    let Some(mut data) =
        response::decode_json(status, retry_after, body, WATCH_ITEM_MAX_BYTES)?
    else {
        return Ok(None);
    };
    // The server writes NaN, a zero-duration percentage, as null.
    let percentage_known = data.get("percentage").is_some_and(|p| !p.is_null());
    if let (false, Value::Object(map)) = (percentage_known, &mut data) {
        map.insert("percentage".into(), 0.into());
    }
    let progress: MediaProgressResponse =
        serde_json::from_value(data).map_err(|_| ResponseError::Malformed)?;
    let requested = Uuid::try_parse(requested_media_id).ok();
    if requested != Some(progress.media_id)
        || progress.position < 0.0
        || progress.duration < 0.0
        || progress.percentage < 0.0
    {
        return Err(ResponseError::Malformed);
    }
    Ok(Some(MediaProgress {
        position_seconds: progress.position,
        duration_seconds: progress.duration,
        percentage: percentage_known.then_some(progress.percentage),
        is_completed: progress.is_completed,
    }))
}

/// Why the server picked the next episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextEpisodeReason {
    /// The account stopped partway through it.
    ResumeInProgress,
    /// It is the first one the account has not watched.
    FirstUnwatched,
    /// A reason this client does not know.
    Unknown,
}

/// The episode to play next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextEpisodeHint {
    /// Season number.
    pub season_number: u16,
    /// Episode number within the season.
    pub episode_number: u16,
    /// Canonical lowercase UUID of a playable file of the episode, when the
    /// server has one.
    pub playable_media_id: Option<String>,
    /// Why the server picked it.
    pub reason: NextEpisodeReason,
}

/// An episode's watch state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesEpisodeState {
    /// Not started; also any state this client does not know.
    Unwatched,
    /// Started.
    InProgress,
    /// Watched.
    Completed,
}

/// One episode's watch state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeriesEpisodeWatch {
    /// Season number.
    pub season_number: u16,
    /// Episode number within the season.
    pub episode_number: u16,
    /// The state.
    pub state: SeriesEpisodeState,
    /// 0 to 1: 0 unwatched, 1 completed.
    pub progress: f32,
}

/// One season's watch counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesSeasonWatch {
    /// Season number.
    pub season_number: u16,
    /// Episodes in the season.
    pub total: u32,
    /// Episodes watched.
    pub watched: u32,
    /// Episodes started.
    pub in_progress: u32,
    /// Every episode is watched.
    pub is_completed: bool,
    /// Episodes the status lists for the season.
    pub episode_count: u32,
}

/// Everything about a series' watch status except its seasons and episodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesWatchSummary {
    /// The series' TMDB ID, the one asked for.
    pub tmdb_series_id: u64,
    /// Episodes in the series.
    pub total_episodes: u32,
    /// Episodes watched.
    pub watched: u32,
    /// Episodes started.
    pub in_progress: u32,
    /// The episode to play next, when there is one.
    pub next_episode: Option<NextEpisodeHint>,
    /// Seasons listed, read with [`SeriesWatch::seasons`].
    pub season_count: u32,
    /// Episodes listed, read with [`SeriesWatch::episodes`].
    pub episode_count: u32,
}

/// At most [`WINDOW_MAX`] seasons, in season order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesSeasonWindow {
    /// Position of the first season: the offset asked for, or `total` when
    /// that was past the end.
    pub offset: u32,
    /// Seasons listed.
    pub total: u32,
    /// The seasons.
    pub seasons: Vec<SeriesSeasonWatch>,
    /// Seasons remain after this window.
    pub has_more: bool,
}

/// At most [`WINDOW_MAX`] episodes, in season and episode order.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesEpisodeWindow {
    /// Position of the first episode: the offset asked for, or `total` when
    /// that was past the end.
    pub offset: u32,
    /// Episodes listed.
    pub total: u32,
    /// The episodes.
    pub episodes: Vec<SeriesEpisodeWatch>,
    /// Episodes remain after this window.
    pub has_more: bool,
}

/// A series' decoded watch status.
///
/// [`SeriesWatch::decode`] checks the status names the series asked for.
/// Seasons and episodes are keyed by the status's own maps, as Android keys
/// them. An embedded next episode that names another series is dropped, as
/// Android drops it (Android also reports an error; here it reads as no next
/// episode).
#[derive(Debug)]
pub struct SeriesWatch {
    summary: SeriesWatchSummary,
    seasons: Vec<SeriesSeasonWatch>,
    episodes: Vec<SeriesEpisodeWatch>,
}

impl SeriesWatch {
    /// Decode a response of `GET /api/v1/watch/series/{tmdb_id}` for
    /// `requested_tmdb_series_id` from its HTTP status, its `Retry-After`
    /// header as received (or None), and its body.
    ///
    /// The endpoint's refusals: `NotFound` (no code) when the account may not
    /// read the series; `ServerFailure` when the server could not read watch
    /// state.
    pub fn decode(
        requested_tmdb_series_id: u64,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        if requested_tmdb_series_id == 0 {
            return Err(ResponseError::Malformed);
        }
        Self::decode_target(
            requested_tmdb_series_id,
            None,
            status,
            retry_after,
            body,
        )
    }

    /// Read a provider-free series only if the reply identifies this library copy.
    pub fn decode_local(
        series: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let id = uuid::Uuid::parse_str(series)
            .map_err(|_| ResponseError::Malformed)?;
        if id.is_nil() {
            return Err(ResponseError::Malformed);
        }
        Self::decode_target(0, Some(id), status, retry_after, body)
    }

    fn decode_target(
        requested_tmdb_series_id: u64,
        requested_series: Option<uuid::Uuid>,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let mut data = response::decode_json(
            status,
            retry_after,
            body,
            SERIES_WATCH_MAX_BYTES,
        )?
        .ok_or(ResponseError::Malformed)?;
        if let Some(Value::Object(seasons)) = data.get_mut("seasons") {
            for season in seasons.values_mut() {
                if let Some(Value::Object(episodes)) =
                    season.get_mut("episodes")
                {
                    for episode in episodes.values_mut() {
                        known_episode_state(episode);
                    }
                }
            }
        }
        let next_reason = data.get_mut("next_episode").and_then(known_reason);
        let status: SeriesWatchStatus = serde_json::from_value(data)
            .map_err(|_| ResponseError::Malformed)?;
        if status.tmdb_series_id != requested_tmdb_series_id
            || status.series_id != requested_series
        {
            return Err(ResponseError::Malformed);
        }
        let mut seasons: Vec<SeriesSeasonWatch> = status
            .seasons
            .iter()
            .map(|(number, season)| SeriesSeasonWatch {
                season_number: *number,
                total: season.total,
                watched: season.watched,
                in_progress: season.in_progress,
                is_completed: season.is_completed,
                episode_count: season.episodes.len() as u32,
            })
            .collect();
        seasons.sort_unstable_by_key(|season| season.season_number);
        let mut episodes: Vec<SeriesEpisodeWatch> = status
            .seasons
            .iter()
            .flat_map(|(season_number, season)| {
                season.episodes.iter().map(|(episode_number, episode)| {
                    let (state, progress) = match episode {
                        EpisodeStatus::Unwatched => {
                            (SeriesEpisodeState::Unwatched, 0.0)
                        }
                        EpisodeStatus::InProgress { progress } => (
                            SeriesEpisodeState::InProgress,
                            progress.clamp(0.0, 1.0),
                        ),
                        EpisodeStatus::Completed => {
                            (SeriesEpisodeState::Completed, 1.0)
                        }
                    };
                    SeriesEpisodeWatch {
                        season_number: *season_number,
                        episode_number: *episode_number,
                        state,
                        progress,
                    }
                })
            })
            .collect();
        episodes.sort_unstable_by_key(|e| (e.season_number, e.episode_number));
        let next_episode = status
            .next_episode
            .filter(|next| next.key.tmdb_series_id == requested_tmdb_series_id)
            .map(|next| next_hint(next, next_reason));
        Ok(Self {
            summary: SeriesWatchSummary {
                tmdb_series_id: status.tmdb_series_id,
                total_episodes: status.total_episodes,
                watched: status.watched,
                in_progress: status.in_progress,
                next_episode,
                // Season and episode numbers are u16.
                season_count: seasons.len() as u32,
                episode_count: episodes.len() as u32,
            },
            seasons,
            episodes,
        })
    }

    /// Everything except the seasons and episodes.
    pub fn summary(&self) -> SeriesWatchSummary {
        self.summary.clone()
    }

    /// At most `min(limit, WINDOW_MAX)` seasons from `offset`.
    pub fn seasons(&self, offset: u32, limit: u32) -> SeriesSeasonWindow {
        let (start, end) = window(self.seasons.len(), offset, limit);
        SeriesSeasonWindow {
            offset: start as u32,
            total: self.seasons.len() as u32,
            seasons: self.seasons[start..end].to_vec(),
            has_more: end < self.seasons.len(),
        }
    }

    /// At most `min(limit, WINDOW_MAX)` episodes from `offset`.
    pub fn episodes(&self, offset: u32, limit: u32) -> SeriesEpisodeWindow {
        let (start, end) = window(self.episodes.len(), offset, limit);
        SeriesEpisodeWindow {
            offset: start as u32,
            total: self.episodes.len() as u32,
            episodes: self.episodes[start..end].to_vec(),
            has_more: end < self.episodes.len(),
        }
    }
}

/// Decode a response of `GET /api/v1/watch/series/{tmdb_id}/next` for
/// `requested_tmdb_series_id`. `Ok(None)` is a series with no next episode.
/// A next episode of another series is malformed, as Android refuses it.
pub fn decode_next_episode(
    requested_tmdb_series_id: u64,
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<Option<NextEpisodeHint>, ResponseError> {
    let Some(mut data) =
        response::decode_json(status, retry_after, body, WATCH_ITEM_MAX_BYTES)?
    else {
        return Ok(None);
    };
    let reason = known_reason(&mut data);
    let next: NextEpisode =
        serde_json::from_value(data).map_err(|_| ResponseError::Malformed)?;
    if next.key.tmdb_series_id != requested_tmdb_series_id {
        return Err(ResponseError::Malformed);
    }
    Ok(Some(next_hint(next, reason)))
}

fn window(total: usize, offset: u32, limit: u32) -> (usize, usize) {
    let start = (offset as usize).min(total);
    (
        start,
        start + (limit as usize).min(WINDOW_MAX).min(total - start),
    )
}

/// An episode status whose state this client does not know reads as
/// unwatched, as Android maps any other state string.
fn known_episode_state(episode: &mut Value) {
    let known = matches!(
        episode.get("state").and_then(Value::as_str),
        Some("unwatched" | "in_progress" | "completed")
    );
    if !known && episode.is_object() {
        *episode = serde_json::json!({"state": "unwatched"});
    }
}

/// A reason this client does not know is replaced by one it does before the
/// server's type reads it, and reported as unknown (Android keeps the
/// string). Returns false for an unknown reason.
fn known_reason(next: &mut Value) -> Option<bool> {
    let reason = next.get_mut("reason")?;
    let known = matches!(
        reason.as_str(),
        Some("resume_in_progress" | "first_unwatched")
    );
    if !known && reason.is_string() {
        *reason = "first_unwatched".into();
    }
    Some(known)
}

fn next_hint(next: NextEpisode, known: Option<bool>) -> NextEpisodeHint {
    NextEpisodeHint {
        season_number: next.key.season_number,
        episode_number: next.key.episode_number,
        playable_media_id: next.playable_media_id.map(|id| id.to_string()),
        reason: match (known, next.reason) {
            (Some(false), _) => NextEpisodeReason::Unknown,
            (_, NextReason::ResumeInProgress) => {
                NextEpisodeReason::ResumeInProgress
            }
            (_, NextReason::FirstUnwatched) => {
                NextEpisodeReason::FirstUnwatched
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire_contract::roots::watch::{
        MEDIA, SERIES, next, progress, started_series,
    };
    use ferrex_api_types::api::types::ApiResponse;
    use serde::Serialize;
    use serde_json::json;

    fn body<T: Serialize>(data: &T) -> Vec<u8> {
        serde_json::to_vec(&ApiResponse::success(data)).unwrap()
    }

    fn edited<T: Serialize>(
        data: &T,
        edit: impl FnOnce(&mut Value),
    ) -> Vec<u8> {
        let mut value =
            serde_json::to_value(ApiResponse::success(data)).unwrap();
        edit(&mut value["data"]);
        serde_json::to_vec(&value).unwrap()
    }

    fn media(body: &[u8]) -> Result<Option<MediaProgress>, ResponseError> {
        decode_media_progress(&MEDIA.to_string(), 200, None, body)
    }

    #[test]
    fn progress_reads_as_android_reads_it_and_takes_a_null_percentage() {
        assert_eq!(
            media(&body(&Some(progress(1800.0, 7200.0, false)))),
            Ok(Some(MediaProgress {
                position_seconds: 1800.0,
                duration_seconds: 7200.0,
                percentage: Some(25.0),
                is_completed: false,
            }))
        );
        // The server divides by a zero duration and writes null; Android's
        // decoder fails on it, this one reads the percentage as unknown.
        let unknown = body(&Some(progress(30.0, 0.0, false)));
        assert!(
            String::from_utf8_lossy(&unknown).contains(r#""percentage":null"#)
        );
        assert_eq!(media(&unknown).unwrap().unwrap().percentage, None);
        let absent = edited(&Some(progress(30.0, 60.0, false)), |d| {
            d.as_object_mut().unwrap().remove("percentage");
        });
        assert_eq!(media(&absent).unwrap().unwrap().percentage, None);
        // No progress and no completion.
        assert_eq!(media(&body(&None::<MediaProgressResponse>)), Ok(None));
        assert_eq!(media(br#"{"status":"success"}"#), Ok(None));
        // The request ID is compared as a UUID, so its spelling does not matter.
        let upper = MEDIA.to_string().to_uppercase();
        assert!(
            decode_media_progress(
                &upper,
                200,
                None,
                &body(&Some(progress(1.0, 2.0, false)))
            )
            .unwrap()
            .is_some()
        );
        for (name, body) in [
            (
                "another item",
                edited(&Some(progress(1.0, 2.0, false)), |d| {
                    d["media_id"] = Uuid::max().to_string().into()
                }),
            ),
            ("negative position", body(&Some(progress(-1.0, 2.0, false)))),
            (
                "negative duration",
                edited(&Some(progress(1.0, 2.0, false)), |d| {
                    d["duration"] = (-2.0).into()
                }),
            ),
            (
                "null position",
                edited(&Some(progress(1.0, 2.0, false)), |d| {
                    d["position"] = Value::Null
                }),
            ),
            (
                "text percentage",
                edited(&Some(progress(1.0, 2.0, false)), |d| {
                    d["percentage"] = "50".into()
                }),
            ),
        ] {
            assert_eq!(media(&body), Err(ResponseError::Malformed), "{name}");
        }
        assert_eq!(
            decode_media_progress(
                "not-a-uuid",
                200,
                None,
                &body(&Some(progress(1.0, 2.0, false)))
            ),
            Err(ResponseError::Malformed)
        );
        // The watch handlers refuse with plain text, classified by status.
        assert_eq!(
            decode_media_progress(
                &MEDIA.to_string(),
                404,
                None,
                b"Media not found"
            ),
            Err(ResponseError::NotFound { code: None })
        );
        assert_eq!(
            decode_media_progress(
                &MEDIA.to_string(),
                500,
                None,
                b"Failed to get watch state"
            ),
            Err(ResponseError::ServerFailure { status: 500 })
        );
    }

    #[test]
    fn catalog_local_video_status_requires_the_exact_library_copy() {
        let id = uuid::Uuid::from_u128(0x201);
        let mut local = started_series();
        local.series_id = Some(id);
        local.tmdb_series_id = 0;
        local.next_episode.as_mut().unwrap().key.tmdb_series_id = 0;
        let data = body(&local);
        let status =
            SeriesWatch::decode_local(&id.to_string(), 200, None, &data)
                .unwrap();
        assert_eq!(status.summary().episode_count, 5);
        assert!(status.summary().next_episode.is_some());
        assert!(
            SeriesWatch::decode_local(
                &uuid::Uuid::from_u128(0x202).to_string(),
                200,
                None,
                &data
            )
            .is_err()
        );
        assert!(SeriesWatch::decode(0, 200, None, &data).is_err());
        local.series_id = None;
        assert!(
            SeriesWatch::decode_local(
                &id.to_string(),
                200,
                None,
                &body(&local)
            )
            .is_err()
        );
    }

    #[test]
    fn series_status_reads_as_android_reads_it() {
        let series =
            SeriesWatch::decode(SERIES, 200, None, &body(&started_series()))
                .unwrap();
        let summary = series.summary();
        assert_eq!((summary.season_count, summary.episode_count), (2, 5));
        assert_eq!(
            summary.next_episode,
            Some(NextEpisodeHint {
                season_number: 1,
                episode_number: 3,
                playable_media_id: Some(
                    "00000000-0000-4000-8000-000000000403".into()
                ),
                reason: NextEpisodeReason::ResumeInProgress,
            })
        );
        let episodes = series.episodes(0, u32::MAX).episodes;
        let keys: Vec<_> = episodes
            .iter()
            .map(|e| (e.season_number, e.episode_number))
            .collect();
        assert_eq!(keys, [(1, 1), (1, 2), (1, 3), (1, 4), (2, 1)]);
        assert_eq!(episodes[2].state, SeriesEpisodeState::InProgress);
        assert_eq!(episodes[0].progress, 1.0);
        assert_eq!(series.seasons(1, 9).seasons[0].season_number, 2);
        // An unknown episode state reads as unwatched and an unknown reason as
        // unknown, as Android reads its strings; progress stays within 0..1.
        let newer = edited(&started_series(), |d| {
            d["seasons"]["1"]["episodes"]["1"] =
                json!({"state": "skipped", "at": 3});
            d["seasons"]["1"]["episodes"]["3"]["progress"] = 1.5.into();
            d["next_episode"]["reason"] = "added_later".into();
            d["added_later"] = 1.into();
        });
        let newer = SeriesWatch::decode(SERIES, 200, None, &newer).unwrap();
        let episodes = newer.episodes(0, 3).episodes;
        assert_eq!(
            (episodes[0].state, episodes[0].progress),
            (SeriesEpisodeState::Unwatched, 0.0)
        );
        assert_eq!(episodes[2].progress, 1.0);
        assert_eq!(
            newer.summary().next_episode.unwrap().reason,
            NextEpisodeReason::Unknown
        );
        // Another series is refused; its next episode alone is dropped.
        assert_eq!(
            SeriesWatch::decode(
                SERIES + 1,
                200,
                None,
                &body(&started_series())
            )
            .unwrap_err(),
            ResponseError::Malformed
        );
        let mut other_next = started_series();
        other_next.next_episode.as_mut().unwrap().key.tmdb_series_id =
            SERIES + 1;
        let dropped =
            SeriesWatch::decode(SERIES, 200, None, &body(&other_next)).unwrap();
        assert_eq!(dropped.summary().next_episode, None);
        assert_eq!(dropped.summary().episode_count, 5);
        for (name, edit) in [
            (
                "no seasons",
                (|d: &mut Value| d["seasons"] = Value::Null) as fn(&mut Value),
            ),
            ("season key", |d| {
                d["seasons"]["x"] = d["seasons"]["1"].clone()
            }),
            ("numeric reason", |d| d["next_episode"]["reason"] = 3.into()),
        ] {
            assert_eq!(
                SeriesWatch::decode(
                    SERIES,
                    200,
                    None,
                    &edited(&started_series(), edit)
                )
                .unwrap_err(),
                ResponseError::Malformed,
                "{name}"
            );
        }
        assert_eq!(
            SeriesWatch::decode(SERIES, 404, None, b"Media not found")
                .unwrap_err(),
            ResponseError::NotFound { code: None }
        );
    }

    #[test]
    fn episodes_cross_at_most_256_at_a_time() {
        let mut long = started_series();
        let season = long.seasons.get_mut(&1).unwrap();
        season.episodes =
            (1..=300).map(|n| (n, EpisodeStatus::Unwatched)).collect();
        season.total = 300;
        let series =
            SeriesWatch::decode(SERIES, 200, None, &body(&long)).unwrap();
        let shape = |offset, limit| {
            let window = series.episodes(offset, limit);
            (
                window.offset,
                window.total,
                window.episodes.len(),
                window.has_more,
            )
        };
        assert_eq!(shape(0, u32::MAX), (0, 301, 256, true));
        assert_eq!(shape(256, u32::MAX), (256, 301, 45, false));
        assert_eq!(shape(300, 1), (300, 301, 1, false));
        assert_eq!(shape(u32::MAX, 1), (301, 301, 0, false));
        let last = series.episodes(300, 1).episodes[0];
        assert_eq!((last.season_number, last.episode_number), (2, 1));
        let first_window = series.episodes(0, u32::MAX).episodes;
        assert_eq!(first_window[255].episode_number, 256);
        assert_eq!(series.seasons(0, u32::MAX).seasons[0].episode_count, 300);
    }

    #[test]
    fn the_next_episode_alone_names_the_series_asked_for() {
        let resume = body(&Some(next(1, 3, NextReason::ResumeInProgress)));
        assert_eq!(
            decode_next_episode(SERIES, 200, None, &resume)
                .unwrap()
                .unwrap()
                .reason,
            NextEpisodeReason::ResumeInProgress
        );
        assert_eq!(
            decode_next_episode(SERIES, 200, None, &body(&None::<NextEpisode>)),
            Ok(None)
        );
        assert_eq!(
            decode_next_episode(SERIES + 1, 200, None, &resume),
            Err(ResponseError::Malformed)
        );
        let newer =
            edited(&Some(next(2, 1, NextReason::FirstUnwatched)), |d| {
                d["reason"] = "added_later".into()
            });
        let hint = decode_next_episode(SERIES, 200, None, &newer)
            .unwrap()
            .unwrap();
        assert_eq!(
            (hint.season_number, hint.episode_number, hint.reason),
            (2, 1, NextEpisodeReason::Unknown)
        );
    }
}
