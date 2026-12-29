//! The detail page's watch reads (ferrex-server
//! `handlers/users/watch_status_handlers.rs`): one item's progress, a series'
//! watch status and its next episode.
use super::{STATUS, id};
use crate::{
    watch::{SeriesWatch, decode_media_progress, decode_next_episode},
    wire_contract::{Enum, Fixture, Root, Tagging},
};
use ferrex_api_types::{
    api::types::media_progress::MediaProgressResponse,
    types::watch::{
        EpisodeKey, EpisodeStatus, NextEpisode, NextReason, SeasonKey,
        SeasonWatchStatus, SeriesWatchStatus,
    },
};
use std::collections::HashMap;
use uuid::Uuid;

/// The episode whose progress the fixtures answer.
pub(crate) const MEDIA: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0401);
/// The series the status and next-episode fixtures answer.
pub(crate) const SERIES: u64 = 95_396;

pub(super) fn roots() -> Vec<Root> {
    vec![
        Root {
            name: "media_progress",
            what: "GET /api/v1/media/{id}/progress, ApiResponse<Option<MediaProgressResponse>> (decode_media_progress)",
            fixtures: progress_fixtures,
            decode: |status, retry_after, body| {
                Ok(format!(
                    "{:#?}\n",
                    decode_media_progress(
                        &MEDIA.to_string(),
                        status,
                        retry_after,
                        body
                    )?
                ))
            },
            enums: Vec::new,
            refused: &[],
            checked: &[STATUS],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
        Root {
            name: "series_watch",
            what: "GET /api/v1/watch/series/{tmdb_id}, ApiResponse<SeriesWatchStatus> (SeriesWatch::decode)",
            fixtures: series_fixtures,
            decode: |status, retry_after, body| {
                let series =
                    SeriesWatch::decode(SERIES, status, retry_after, body)?;
                let mut out = format!("{:#?}\n", series.summary());
                out.push_str(&format!("{:#?}\n", series.seasons(0, u32::MAX)));
                let mut offset = 0;
                loop {
                    let window = series.episodes(offset, u32::MAX);
                    offset += window.episodes.len() as u32;
                    out.push_str(&format!("{window:#?}\n"));
                    if !window.has_more {
                        break Ok(out);
                    }
                }
            },
            enums: || {
                vec![
                    ("$.data.seasons{}.episodes{}", episode_states()),
                    ("$.data.next_episode.reason", next_reasons()),
                ]
            },
            refused: &[],
            checked: &[STATUS],
            opaque: &[],
            sets: &[],
            maps: &["$.data.seasons", "$.data.seasons{}.episodes"],
        },
        Root {
            name: "next_episode",
            what: "GET /api/v1/watch/series/{tmdb_id}/next, ApiResponse<Option<NextEpisode>> (decode_next_episode)",
            fixtures: next_fixtures,
            decode: |status, retry_after, body| {
                Ok(format!(
                    "{:#?}\n",
                    decode_next_episode(SERIES, status, retry_after, body)?
                ))
            },
            enums: || vec![("$.data.reason", next_reasons())],
            refused: &[],
            checked: &[STATUS],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
    ]
}

// Each registry lists every variant; its match fails to compile when the
// server's enum gains one.

fn episode_states() -> Enum {
    let all = [
        EpisodeStatus::Unwatched,
        EpisodeStatus::InProgress { progress: 0.5 },
        EpisodeStatus::Completed,
    ];
    for v in &all {
        match v {
            EpisodeStatus::Unwatched
            | EpisodeStatus::InProgress { .. }
            | EpisodeStatus::Completed => {}
        }
    }
    Enum::new("EpisodeStatus", Tagging::Internal("state"), all)
}

fn next_reasons() -> Enum {
    let all = [NextReason::ResumeInProgress, NextReason::FirstUnwatched];
    for v in &all {
        match v {
            NextReason::ResumeInProgress | NextReason::FirstUnwatched => {}
        }
    }
    Enum::new("NextReason", Tagging::Unit, all)
}

/// The progress handler's answers: in progress, completed without stored
/// progress (its fixed 0/0/100), and in progress with no known duration,
/// whose percentage the server divides by zero and writes as null.
pub(crate) fn progress(
    position: f32,
    duration: f32,
    completed: bool,
) -> MediaProgressResponse {
    let percentage = if completed && duration == 0.0 {
        100.0
    } else {
        position / duration * 100.0
    };
    MediaProgressResponse {
        media_id: MEDIA,
        position,
        duration,
        percentage,
        is_completed: completed,
    }
}

fn progress_fixtures() -> Vec<Fixture> {
    vec![
        Fixture::success("in_progress", Some(progress(1800.0, 7200.0, false))),
        Fixture::success(
            "completed_without_progress",
            Some(progress(0.0, 0.0, true)),
        ),
        Fixture::success("unknown_duration", Some(progress(30.0, 0.0, false))),
        Fixture::success("no_progress", None::<MediaProgressResponse>),
    ]
}

fn season(
    number: u16,
    total: u32,
    episodes: &[(u16, EpisodeStatus)],
) -> (u16, SeasonWatchStatus) {
    let watched =
        episodes.iter().filter(|(_, e)| e.is_completed()).count() as u32;
    let in_progress = episodes
        .iter()
        .filter(|(_, e)| matches!(e, EpisodeStatus::InProgress { .. }))
        .count() as u32;
    (
        number,
        SeasonWatchStatus {
            key: SeasonKey {
                tmdb_series_id: SERIES,
                season_number: number,
            },
            total,
            watched,
            in_progress,
            is_completed: watched == total,
            episodes: episodes.iter().copied().collect::<HashMap<_, _>>(),
        },
    )
}

pub(crate) fn next(
    season_number: u16,
    episode_number: u16,
    reason: NextReason,
) -> NextEpisode {
    NextEpisode {
        key: EpisodeKey {
            tmdb_series_id: SERIES,
            season_number,
            episode_number,
        },
        playable_media_id: Some(id(0x400 + u128::from(episode_number))),
        reason,
    }
}

/// A series partway through its first season.
pub(crate) fn started_series() -> SeriesWatchStatus {
    SeriesWatchStatus {
        series_id: None,
        tmdb_series_id: SERIES,
        total_episodes: 19,
        watched: 2,
        in_progress: 1,
        seasons: [
            season(
                1,
                9,
                &[
                    (1, EpisodeStatus::Completed),
                    (2, EpisodeStatus::Completed),
                    (3, EpisodeStatus::InProgress { progress: 0.4 }),
                    (4, EpisodeStatus::Unwatched),
                ],
            ),
            season(2, 10, &[(1, EpisodeStatus::Unwatched)]),
        ]
        .into_iter()
        .collect(),
        next_episode: Some(next(1, 3, NextReason::ResumeInProgress)),
    }
}

fn series_fixtures() -> Vec<Fixture> {
    let finished = SeriesWatchStatus {
        series_id: None,
        tmdb_series_id: SERIES,
        total_episodes: 2,
        watched: 2,
        in_progress: 0,
        seasons: [season(
            1,
            2,
            &[(1, EpisodeStatus::Completed), (2, EpisodeStatus::Completed)],
        )]
        .into_iter()
        .collect(),
        next_episode: None,
    };
    vec![
        Fixture::success("started", started_series()),
        Fixture::success("finished", finished),
    ]
}

fn next_fixtures() -> Vec<Fixture> {
    vec![
        Fixture::success(
            "resume",
            Some(next(1, 3, NextReason::ResumeInProgress)),
        ),
        Fixture::success("none", None::<NextEpisode>),
    ]
}
