//! What other servers ask this one for.
//!
//! These routes only answer over the direct connection, where the key of the
//! other side is known before the first byte of a request. Nothing in a header
//! or an address can stand in for it.

use crate::{
    handlers::stream::stream_handlers::{FileDelivery, stream_content_type},
    infra::{
        app_state::AppState,
        direct_connect::DirectPeer,
        shares::{Invitation, Watcher, code, half, own_key, seal},
    },
};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::Utc;
use ferrex_core::{
    database::repositories::shares::{self, Halves, Share, Shared, Stage},
    domain::server_changes::{Author, Change, Target},
    error::MediaError,
};
use ferrex_sources::{
    SourceError,
    offer::Offer,
    peer::{
        self, CONFIRM, Confirm, EPISODES, FILE, JOIN, Join, Joined, LEAVE,
        Page, REASON, SHARE, TITLES, VIEWER,
    },
    slots::Slot,
};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{sync::OwnedSemaphorePermit, time::sleep};
use tracing::{error, info};
use uuid::Uuid;

/// No question of another server is longer, and nobody has looked yet who
/// sends it.
const LONGEST: usize = 8 * 1024;

/// The routes for other servers.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(JOIN, post(join))
        .route(CONFIRM, post(confirm))
        .route(SHARE, get(share))
        .route(TITLES, get(titles))
        .route(EPISODES, get(episodes))
        .route(FILE, get(file))
        .route(LEAVE, post(leave))
        .layer(DefaultBodyLimit::max(LONGEST))
}

/// Why another server gets nothing.
#[derive(Debug)]
struct Refused(StatusCode, &'static str);

impl Refused {
    fn because(error: &SourceError) -> Self {
        let status = match error {
            SourceError::Busy | SourceError::SlowDown(_) => {
                StatusCode::TOO_MANY_REQUESTS
            }
            SourceError::Gone => StatusCode::NOT_FOUND,
            _ => StatusCode::FORBIDDEN,
        };
        Self(status, error.code())
    }
}

impl From<MediaError> for Refused {
    fn from(error: MediaError) -> Self {
        error!(%error, "cannot answer another server");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let reason = [(REASON, HeaderValue::from_static(self.1))];
        (self.0, reason).into_response()
    }
}

/// The key of the server that asks.
struct Caller(String);

impl FromRequestParts<AppState> for Caller {
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut Parts,
        _: &AppState,
    ) -> Result<Self, StatusCode> {
        // For everybody else these routes are not there.
        let peer = parts.extensions.get::<DirectPeer>();
        peer.map(|peer| Self(peer.endpoint_key.clone()))
            .ok_or(StatusCode::NOT_FOUND)
    }
}

/// The share of the server that asks, whatever its state.
async fn share_of(state: &AppState, caller: &Caller) -> Result<Share, Refused> {
    let pool = state.postgres().pool().clone();
    let share = shares::of_caller(&pool, &caller.0).await?;
    share.ok_or(Refused::because(&SourceError::Ended))
}

/// The same, if it can be used now.
async fn active(state: &AppState, caller: &Caller) -> Result<Share, Refused> {
    let share = share_of(state, caller).await?;
    match share.stage {
        Stage::Active => Ok(share),
        Stage::Invited | Stage::Asked | Stage::Paused => {
            Err(Refused::because(&SourceError::Waiting))
        }
        Stage::Ended => Err(Refused::because(&SourceError::Ended)),
    }
}

fn stage(stage: Stage) -> peer::State {
    match stage {
        Stage::Invited | Stage::Asked | Stage::Paused => peer::State::Asked,
        Stage::Active => peer::State::Active,
        Stage::Ended => peer::State::Ended,
    }
}

async fn join(
    State(state): State<AppState>,
    caller: Caller,
    Json(join): Json<Join>,
) -> Result<Json<Joined>, Refused> {
    if !state.shares().may_try(&caller.0) {
        return Err(Refused::because(&SourceError::SlowDown(None)));
    }
    let pool = state.postgres().pool().clone();
    let hash = Invitation::hash(&join.invitation);
    let half = half();
    let halves = Halves {
        seal: &join.seal,
        own: &half,
    };
    let asked = shares::ask(&pool, &hash, &caller.0, &join.name, halves).await;
    let share = match asked {
        Ok(Some(share)) => share,
        // One share is enough. Whoever has not heard the answer to the first
        // attempt gets another one, with other digits.
        Ok(None) | Err(MediaError::Conflict(_)) => {
            let share = share_of(&state, &caller).await?;
            if share.stage == Stage::Asked
                && !shares::ask_again(&pool, share.id, halves).await?
            {
                return Err(Refused::because(&SourceError::Ended));
            }
            share
        }
        Err(error) => return Err(error.into()),
    };
    info!(share = %share.id, "another server has used an invitation");
    Ok(Json(Joined {
        half: (share.stage == Stage::Asked).then_some(half),
        state: stage(share.stage),
        name: share.own_name,
    }))
}

/// Now both servers know the digits that their owners compare.
async fn confirm(
    State(state): State<AppState>,
    caller: Caller,
    Json(theirs): Json<Confirm>,
) -> Result<Json<serde_json::Value>, Refused> {
    let share = share_of(&state, &caller).await?;
    let pool = state.postgres().pool().clone();
    let ended = || Refused::because(&SourceError::Ended);
    let halves = shares::halves(&pool, share.id).await?;
    let (bound, own) = halves.ok_or_else(ended)?;
    if seal(&theirs.half) != bound {
        return Err(ended());
    }
    let key = own_key(&state).await.map_err(|error| {
        error!(%error, "this server does not know its own key");
        Refused(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    })?;
    let code = code([&*key, &*caller.0], [&*own, &*theirs.half]);
    if !shares::compare(&pool, share.id, &bound, &code).await? {
        return Err(ended());
    }
    state.needs().soon();
    Ok(Json(json!({})))
}

async fn share(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<peer::Share>, Refused> {
    let share = share_of(&state, &caller).await?;
    let pool = state.postgres().pool().clone();
    let sections = match share.stage {
        Stage::Active => shares::sections(&pool, share.id).await?,
        _ => Vec::new(),
    };
    let count = |limit: i32| u32::try_from(limit).ok();
    Ok(Json(peer::Share {
        state: stage(share.stage),
        name: share.own_name,
        streams: count(share.limits.streams),
        viewers: share.limits.viewers.and_then(count),
        ends: share.limits.ends_at,
        sections,
    }))
}

#[derive(Debug, Deserialize)]
struct Asked {
    of: String,
    #[serde(default)]
    after: Option<Uuid>,
}

fn page(offers: &[Offer], next: Option<String>) -> Json<Page> {
    let titles = offers
        .iter()
        .filter_map(|one| serde_json::to_value(one).ok());
    Json(Page {
        titles: titles.collect(),
        next,
    })
}

/// Nobody asks for so much at once that others notice.
async fn turn(
    state: &AppState,
    share: &Share,
) -> Result<OwnedSemaphorePermit, Refused> {
    let turn = state.shares().running(share).turn().await;
    turn.ok_or(Refused::because(&SourceError::SlowDown(None)))
}

async fn titles(
    State(state): State<AppState>,
    caller: Caller,
    Query(asked): Query<Asked>,
) -> Result<Json<Page>, Refused> {
    let share = active(&state, &caller).await?;
    let _turn = turn(&state, &share).await?;
    let share = share.id;
    let pool = state.postgres().pool().clone();
    let offers = match asked.of.as_str() {
        "films" => shares::films(&pool, share, asked.after).await?,
        "series" => shares::series(&pool, share, asked.after).await?,
        _ => Vec::new(),
    };
    let is_full = offers.len() as i64 == shares::PAGE;
    let next = offers.last().filter(|_| is_full);
    let next = next.map(|last| last.key.clone());
    Ok(page(&offers, next))
}

async fn episodes(
    State(state): State<AppState>,
    caller: Caller,
    Path(series): Path<Uuid>,
) -> Result<Json<Page>, Refused> {
    let share = active(&state, &caller).await?;
    let _turn = turn(&state, &share).await?;
    let pool = state.postgres().pool().clone();
    let offers = shares::episodes(&pool, share.id, series).await?;
    Ok(page(&offers, None))
}

/// The other side no longer wants the share.
async fn leave(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<serde_json::Value>, Refused> {
    let share = share_of(&state, &caller).await?;
    let postgres = state.postgres();
    let mut transaction =
        postgres.pool().begin().await.map_err(MediaError::from)?;
    if let Some(name) = shares::end(&mut transaction, share.id, true).await? {
        // They can call themselves what they like, also like somebody here.
        let them = share.caller_name.unwrap_or_else(|| name.clone());
        let author = Author {
            name: Some(format!("{them} (another server)")),
            ..Author::default()
        };
        let words = format!("Left the share {name}");
        let target = Target::connection(&share.id.to_string(), &name);
        let change = Change::new("connection.leave_share", target, words);
        author.record(&mut *transaction, change).await?;
        transaction.commit().await.map_err(MediaError::from)?;
    }
    state.shares().cut(share.id);
    Ok(Json(json!({})))
}

async fn file(
    State(state): State<AppState>,
    caller: Caller,
    Path(key): Path<Uuid>,
    mut headers: HeaderMap,
) -> Result<Response, Refused> {
    let pool = state.postgres().pool().clone();
    let gone = || Refused::because(&SourceError::Gone);
    let running = state.shares().running(&share_of(&state, &caller).await?);
    // Whoever ends or changes the share from here on ends this stream as well.
    // So only what is true after this counts.
    let stop = running.stop();
    let share = active(&state, &caller).await?;
    let ends = share.limits.ends_at;
    let shared = shares::file(&pool, share.id, key).await?.ok_or_else(gone)?;
    let alias = headers.remove(VIEWER);
    let alias = alias.and_then(|name| name.to_str().ok().map(str::to_owned));
    match &alias {
        Some(alias) => {
            let plain =
                |one: u8| one.is_ascii_alphanumeric() || b"-_".contains(&one);
            let fits =
                (8..=64).contains(&alias.len()) && alias.bytes().all(plain);
            if !fits {
                return Err(Refused::because(&SourceError::Busy));
            }
        }
        // Whoever names nobody learns how large the file is. More than that
        // would get past the owner, who wants to know what is watched.
        None => {
            let first = HeaderValue::from_static("bytes=0-0");
            headers.insert(header::RANGE, first);
            // With this one, a range does not have to count.
            headers.remove(header::IF_RANGE);
        }
    }
    let watcher = (alias.clone().unwrap_or_default(), shared.file);
    let slot = running.slots.take(watcher).await;
    let slot = slot.map_err(|error| Refused::because(&error))?;
    if let Some(alias) = &alias
        && !shares::admit(&pool, share.id, alias).await?
    {
        return Err(Refused::because(&SourceError::Busy));
    }
    let opened = tokio::fs::File::open(&shared.path).await;
    let opened = opened.map_err(|error| {
        info!(file = %shared.file, %error, "a shared file cannot be opened");
        gone()
    })?;
    let content_type = stream_content_type(&shared.path);
    let sending = Sending {
        state: state.clone(),
        share: share.id,
        alias,
        shared,
        slot: Some(slot),
        bytes: 0,
    };
    let over = async move {
        let last_day = async {
            match ends.map(|ends| (ends - Utc::now()).to_std()) {
                Some(rest) => sleep(rest.unwrap_or_default()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = stop.cancelled_owned() => {}
            () = last_day => {}
        }
    };
    let guard = |body: Body| {
        let parts = body.into_data_stream().take_until(Box::pin(over));
        Body::from_stream(Counted {
            parts: parts.boxed(),
            sending,
        })
    };
    let delivery = FileDelivery {
        media_id: key,
        file: opened,
        content_type,
        expected_size: 0,
    };
    let answer = delivery.respond(&state, &headers, guard).await;
    Ok(answer.unwrap_or_else(IntoResponse::into_response))
}

/// Keeps the place of a stream, and writes down what was sent once it ends.
struct Sending {
    state: AppState,
    share: Uuid,
    alias: Option<String>,
    shared: Shared,
    slot: Option<Slot<Watcher>>,
    bytes: u64,
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.slot.take();
        let Some(alias) = self.alias.take().filter(|_| self.bytes > 0) else {
            return;
        };
        let pool = self.state.postgres().pool().clone();
        let (share, bytes) = (self.share, self.bytes);
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let sent = shares::sent(&pool, share, &alias, &shared, bytes);
            if let Err(error) = sent.await {
                error!(%error, "cannot write down what a share has sent");
            }
        });
    }
}

struct Counted {
    parts: Pin<
        Box<dyn Stream<Item = Result<axum::body::Bytes, axum::Error>> + Send>,
    >,
    sending: Sending,
}

impl Stream for Counted {
    type Item = Result<axum::body::Bytes, axum::Error>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        let next = self.parts.as_mut().poll_next(context);
        if let Poll::Ready(Some(Ok(bytes))) = &next {
            self.sending.bytes += bytes.len() as u64;
        }
        next
    }
}
