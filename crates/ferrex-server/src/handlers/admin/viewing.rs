//! What was watched on this server, as far as the reader may know.

use crate::infra::{app_state::AppState, errors::AppResult};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use chrono::{SecondsFormat, TimeDelta, Utc};
use ferrex_console::viewing::{self as wire, Day, History, PAGE, Statistics};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::viewings::{
        Counted, Viewing, Viewings, Wanted, What,
    },
    domain::users::user::User,
};
use serde::Deserialize;
use uuid::Uuid;

/// Which viewings somebody wants.
#[derive(Debug, Deserialize)]
pub struct Which {
    before: Option<Uuid>,
    person: Option<String>,
    title: Option<String>,
}

fn viewings(state: &AppState) -> Viewings {
    Viewings::new(state.postgres().pool().clone())
}

/// What was watched, the latest first.
pub async fn history(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(which): Query<Which>,
) -> AppResult<Json<ApiResponse<History>>> {
    let given = |text: Option<String>| text.filter(|t| !t.trim().is_empty());
    let wanted = Wanted {
        before: which.before,
        person: given(which.person),
        title: given(which.title),
    };
    // One more than fits tells whether there are more.
    let count = PAGE as i64 + 1;
    let found = viewings(&state).list(user.id, &wanted, count).await?;
    let more = found.len() > PAGE;
    let viewings = found.into_iter().take(PAGE).map(view).collect();
    Ok(Json(ApiResponse::success(History { viewings, more })))
}

fn view(one: Viewing) -> wire::Viewing {
    let said = |at: chrono::DateTime<Utc>| {
        at.to_rfc3339_opts(SecondsFormat::Secs, true)
    };
    let episode = one.season.zip(one.episode);
    let done = one.position.zip(one.duration);
    let done = done.filter(|(_, duration)| *duration > 0.0);
    wire::Viewing {
        id: one.id.to_string(),
        person: one.person,
        device: one.device,
        platform: one.platform,
        title: one.title,
        episode: episode
            .map(|(season, episode)| format!("S{season:02}E{episode:02}")),
        started_at: said(one.started_at),
        ended_at: said(one.ended_at),
        seconds: one.seconds,
        done: done.map(|(at, all)| (at / all).clamp(0.0, 1.0) as f32),
        plays: one.plays,
        converted: one.converted,
        why: one.why,
    }
}

/// Over which time to add up, and where the reader is.
#[derive(Debug, Deserialize)]
pub struct Span {
    #[serde(default = "month")]
    days: u32,
    #[serde(default)]
    ahead: i32,
}

fn month() -> u32 {
    30
}

/// What the viewings add up to.
pub async fn statistics(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(span): Query<Span>,
) -> AppResult<Json<ApiResponse<Statistics>>> {
    let days = span.days.clamp(1, 3_650);
    let ahead = span.ahead.clamp(-14 * 60, 14 * 60);
    let since = Utc::now() - TimeDelta::days(days.into());
    let (viewings, reader) = (viewings(&state), user.id);
    let most = |what, count| viewings.most(reader, since, what, count);
    let mut by_day: Vec<Day> = Vec::new();
    for (day, seconds, converted) in
        viewings.by_day(reader, since, ahead).await?
    {
        let day = day.to_string();
        if by_day.last().is_none_or(|last| last.day != day) {
            by_day.push(Day {
                day,
                original: 0.0,
                converted: 0.0,
            });
        }
        if let Some(last) = by_day.last_mut() {
            let place = if converted {
                &mut last.converted
            } else {
                &mut last.original
            };
            *place += seconds;
        }
    }
    let hours = viewings.by_hour(reader, since, ahead).await?;
    let hours = hours.into_iter().filter_map(|one| {
        Some(wire::Hour {
            weekday: one.weekday.try_into().ok()?,
            hour: one.hour.try_into().ok()?,
            seconds: one.seconds,
        })
    });
    let statistics = Statistics {
        days,
        by_day,
        by_hour: hours.collect(),
        people: counted(most(What::Person, 50).await?),
        titles: counted(most(What::Title, 20).await?),
        devices: counted(most(What::Device, 20).await?),
        reasons: counted(most(What::Reason, 12).await?),
    };
    Ok(Json(ApiResponse::success(statistics)))
}

fn counted(some: Vec<Counted>) -> Vec<wire::Counted> {
    let some = some.into_iter().map(|one| wire::Counted {
        name: one.name,
        seconds: one.seconds,
        times: one.times.try_into().unwrap_or(0),
    });
    some.collect()
}
