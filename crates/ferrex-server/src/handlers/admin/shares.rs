//! What this server shares with other servers, and invitations from them.

use super::review::Search;
use crate::infra::{
    app_state::AppState,
    direct_connect::configured_descriptor,
    errors::{AppError, AppResult},
    origins as sources,
    shares::{Invitation, code, half, own_key, seal, server_id},
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use ferrex_connect::{Bridge, ConnectionDescriptor};
use ferrex_console::shares::{
    Accepted, Asking, Collection, Content, Invited, Limits, Pause, Play, Share,
    Stage, Title, Use, WantedShare,
};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::{
        origins::{self, Kind, Wanted},
        shares,
    },
    domain::{
        server_changes::{Author, Change, Target},
        users::user::User,
    },
    error::MediaError,
    types::LibraryId,
};
use ferrex_sources::{
    SourceError,
    peer::{Join, Peer},
};
use serde_json::json;
use sqlx::PgConnection;
use tracing::info;
use uuid::Uuid;

type Answer<T = Vec<Share>> = AppResult<Json<ApiResponse<T>>>;

/// An invitation lies in somebody's mail until they get to it.
const INVITATION: TimeDelta = TimeDelta::days(7);
/// So much of what was watched is worth a look.
const PLAYS: i64 = 200;
/// So many titles are enough to find one.
const FOUND: i64 = 30;

fn answer<T>(what: T) -> Answer<T> {
    Ok(Json(ApiResponse::success(what)))
}

fn said(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn gone() -> AppError {
    AppError::not_found("There is no such share any more")
}

fn count(number: i32) -> u32 {
    u32::try_from(number).unwrap_or_default()
}

fn target(share: &shares::Share) -> Target {
    Target::connection(&share.id.to_string(), &share.name)
}

/// How another server gets to this one.
async fn way_here(state: &AppState) -> AppResult<ConnectionDescriptor> {
    if let Some(server) = state.shares().server() {
        return Ok(server);
    }
    let config = &state.config().direct;
    if !config.enabled {
        return Err(AppError::bad_request(
            "Other servers cannot get here yet. Turn on \u{201c}Reach the \
             server from anywhere\u{201d} under Network first",
        ));
    }
    let (id, key) = (server_id(state).await?, own_key(state).await?);
    configured_descriptor(config, id, key).map_err(|error| {
        info!(%error, "there is no address to share");
        AppError::bad_request(
            "This server does not know an address where others can reach it. \
             Enter one under Network, in \u{201c}Addresses for devices\u{201d}",
        )
    })
}

fn shown(state: &AppState, share: shares::Share) -> Share {
    let in_use = state.shares().in_use(share.id);
    Share {
        id: share.id,
        name: share.name,
        own_name: share.own_name,
        stage: match share.stage {
            shares::Stage::Invited => Stage::Invited,
            shares::Stage::Asked => Stage::Asked,
            shares::Stage::Active => Stage::Active,
            shares::Stage::Paused => Stage::Paused,
            shares::Stage::Ended => Stage::Ended,
        },
        caller_name: share.caller_name,
        code: share.code,
        invitation_ends: share.invitation_ends.map(said),
        asked_at: share.asked_at.map(said),
        agreed_at: share.agreed_at.map(said),
        ended_at: share.ended_at.map(said),
        ended_by_them: share.ended_by_them,
        limits: Limits {
            streams: count(share.limits.streams),
            viewers: share.limits.viewers.map(count),
            max_height: share.limits.max_height.map(count),
            ends_at: share.limits.ends_at.map(said),
        },
        streams_in_use: u32::try_from(in_use).unwrap_or(u32::MAX),
    }
}

/// Every share.
pub async fn read(State(state): State<AppState>) -> Answer {
    let all = shares::all(state.postgres().pool()).await?.into_iter();
    answer(all.map(|share| shown(&state, share)).collect())
}

/// What somebody wants, once it makes sense.
fn checked(
    wanted: &WantedShare,
) -> AppResult<(shares::Limits, shares::Content)> {
    let name = wanted.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::bad_request(
            "Give it a name of up to 80 letters",
        ));
    }
    let small = |number: u32| i32::try_from(number).ok().filter(|one| *one > 0);
    let limits = &wanted.limits;
    let ends_at = limits.ends_at.as_deref().map(|text| {
        let at = DateTime::parse_from_rfc3339(text);
        at.map(|at| at.with_timezone(&Utc))
    });
    let ends_at = ends_at.transpose().map_err(|_| {
        AppError::bad_request("The last day of the share is no date")
    })?;
    if ends_at.is_some_and(|at| at <= Utc::now()) {
        return Err(AppError::bad_request("The last day has passed already"));
    }
    let limits = shares::Limits {
        streams: small(limits.streams).ok_or_else(|| {
            AppError::bad_request("Allow at least one stream at once")
        })?,
        viewers: limits.viewers.and_then(small),
        max_height: limits.max_height.and_then(small),
        ends_at,
    };
    let content = &wanted.content;
    let content = shares::Content {
        libraries: content.libraries.iter().copied().map(LibraryId).collect(),
        collections: content.collections.clone(),
        films: content.films.clone(),
        series: content.series.clone(),
    };
    Ok((limits, content))
}

/// Makes a share with an invitation that works once. The answer has it for the
/// only time.
pub async fn invite(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Json(wanted): Json<WantedShare>,
) -> Answer<Invited> {
    let (limits, content) = checked(&wanted)?;
    let own_name = wanted.own_name.trim();
    if own_name.is_empty() || own_name.chars().count() > 80 {
        return Err(AppError::bad_request(
            "Say what the other owner should call this server",
        ));
    }
    let invitation = Invitation::new(way_here(&state).await?, own_name);
    let link = invitation.to_link()?;
    let hash = Invitation::hash(&invitation.secret);
    let until = Utc::now() + INVITATION;
    let mut transaction = state.postgres().pool().begin().await?;
    let id = shares::invite(
        &mut transaction,
        (&wanted.name, own_name),
        &hash,
        until,
        &limits,
        Some(user.id),
    )
    .await?;
    shares::fill(&mut transaction, id, &content).await?;
    let share = shares::find(&mut *transaction, id).await?;
    let share = share.ok_or_else(gone)?;
    let words = format!("Invited another server to the share {}", share.name);
    let change = Change::new("connection.invite_server", target(&share), words)
        .after(json!({ "limits": wanted.limits }))
        .naming(content.libraries);
    author.record(&mut *transaction, change).await?;
    transaction.commit().await?;
    info!(share = %id, "made an invitation for another server");
    let share = shown(&state, share);
    answer(Invited { share, link })
}

/// Makes a change to a share and records it, or does neither.
async fn in_one(
    state: &AppState,
    author: &Author,
    id: Uuid,
    change: impl FnOnce(&shares::Share) -> Change,
    make: impl AsyncFnOnce(&mut PgConnection) -> Result<bool, MediaError>,
) -> AppResult<()> {
    let mut transaction = state.postgres().pool().begin().await?;
    let share = shares::find(&mut *transaction, id).await?;
    let share = share.ok_or_else(gone)?;
    if make(&mut transaction).await? {
        author.record(&mut *transaction, change(&share)).await?;
        transaction.commit().await?;
        state.needs().soon();
    }
    Ok(())
}

/// Changes what a share allows and has in it. What runs and is no longer
/// allowed ends.
pub async fn change(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<WantedShare>,
) -> Answer {
    let (limits, content) = checked(&wanted)?;
    let words = |share: &shares::Share| {
        let words = format!("Changed the share {}", share.name);
        Change::new("connection.change_share", target(share), words)
            .after(json!({ "limits": wanted.limits }))
            .naming(content.libraries.clone())
    };
    in_one(&state, &author, id, words, async |connection| {
        let changed = shares::change(connection, id, &wanted.name, &limits);
        if !changed.await? {
            return Ok(false);
        }
        shares::fill(connection, id, &content).await?;
        Ok(true)
    })
    .await?;
    state.shares().cut(id);
    read(State(state)).await
}

/// Lets the other server in.
pub async fn agree(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> Answer {
    let share = shares::find(state.postgres().pool(), id).await?;
    let share = share.ok_or_else(gone)?;
    if share.stage == shares::Stage::Asked && share.code.is_none() {
        return Err(AppError::conflict(
            "There are no digits to compare yet. Ask the other owner to use \
             the invitation again",
        ));
    }
    let words = |share: &shares::Share| {
        let them = share.caller_name.as_deref().unwrap_or("Another server");
        let words = format!("Let {them} use the share {}", share.name);
        Change::new("connection.agree_share", target(share), words)
    };
    in_one(&state, &author, id, words, async |connection| {
        shares::agree(connection, id, Some(user.id)).await
    })
    .await?;
    read(State(state)).await
}

/// Stops a share for a while, or lets it go on.
pub async fn pause(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Json(Pause { paused }): Json<Pause>,
) -> Answer {
    let words = |share: &shares::Share| {
        let what = if paused { "Paused" } else { "Went on with" };
        let words = format!("{what} the share {}", share.name);
        Change::new("connection.pause_share", target(share), words)
            .after(json!({ "paused": paused }))
    };
    in_one(&state, &author, id, words, async |connection| {
        shares::pause(connection, id, paused).await
    })
    .await?;
    if paused {
        state.shares().cut(id);
    }
    read(State(state)).await
}

/// Ends a share for good, with everything that runs.
pub async fn end(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
) -> Answer {
    let words = |share: &shares::Share| {
        let words = format!("Ended the share {}", share.name);
        Change::new("connection.end_share", target(share), words)
    };
    in_one(&state, &author, id, words, async |connection| {
        Ok(shares::end(connection, id, false).await?.is_some())
    })
    .await?;
    state.shares().cut(id);
    read(State(state)).await
}

/// What is in a share, and what was watched.
pub async fn usage(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<Use> {
    let pool = state.postgres().pool().clone();
    shares::find(&pool, id).await?.ok_or_else(gone)?;
    let content = shares::content(&pool, id).await?;
    let ids = |all: &[(Uuid, bool)]| -> Vec<Uuid> {
        all.iter().map(|(id, _)| *id).collect()
    };
    let (films, series) = (ids(&content.films), ids(&content.series));
    let titles = shares::named(&pool, &films, &series).await?;
    let plays = shares::plays(&pool, id, PLAYS).await?.into_iter();
    answer(Use {
        titles: titles.into_iter().map(title).collect(),
        content: Content {
            libraries: content.libraries.into_iter().map(|one| one.0).collect(),
            collections: content.collections,
            films: content.films,
            series: content.series,
        },
        plays: plays
            .map(|play| Play {
                alias: play.alias,
                title: play.title,
                began_at: said(play.began_at),
                last_at: said(play.last_at),
                bytes: play.bytes,
            })
            .collect(),
    })
}

fn title(one: shares::Title) -> Title {
    Title {
        id: one.id,
        series: one.is_series,
        title: one.title,
        year: one.year,
        library: one.library,
    }
}

/// Titles that somebody could want to share by themselves.
pub async fn titles(
    State(state): State<AppState>,
    Query(Search { text }): Query<Search>,
) -> Answer<Vec<Title>> {
    let pool = state.postgres().pool().clone();
    let found = shares::titles(&pool, &text, FOUND).await?;
    answer(found.into_iter().map(title).collect())
}

/// Collections that somebody could want to share.
pub async fn collections(
    State(state): State<AppState>,
) -> Answer<Vec<Collection>> {
    let all = shares::collections(state.postgres().pool()).await?;
    let all = all.into_iter().map(|one| Collection {
        id: one.id,
        title: one.title,
        titles: one.titles,
    });
    answer(all.collect())
}

/// Lets somebody else watch in place of a viewer.
pub async fn forget_viewer(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path((id, alias)): Path<(Uuid, String)>,
) -> Answer<()> {
    let words = |share: &shares::Share| {
        let words = format!("Freed the place of a viewer of {}", share.name);
        Change::new("connection.free_viewer", target(share), words)
    };
    in_one(&state, &author, id, words, async |connection| {
        shares::forget_viewer(connection, id, &alias).await
    })
    .await?;
    answer(())
}

/// Uses an invitation of another server. Its owner has to agree before any
/// title comes from there.
pub async fn accept(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Json(wanted): Json<Accepted>,
) -> Answer<Asking> {
    let invitation = Invitation::from_link(&wanted.link).map_err(|error| {
        AppError::bad_request(ferrex_console::capital(&error.to_string()))
    })?;
    let own_name = wanted.own_name.trim();
    if own_name.is_empty() || own_name.chars().count() > 80 {
        return Err(AppError::bad_request(
            "Say what the other owner should call this server",
        ));
    }
    let server = &invitation.server;
    if server.server_id == server_id(&state).await? {
        return Err(AppError::bad_request(
            "This invitation is from this server itself",
        ));
    }
    let pool = state.postgres().pool().clone();
    // One can be here already, by its key, which nobody else can have. The
    // invitation says where it is now. Its titles keep all that was decided
    // about them, whether its share has ended or goes on.
    let all = origins::all(&pool).await?.into_iter();
    let (before, others): (Vec<_>, Vec<_>) = all.partition(|origin| {
        let known = ConnectionDescriptor::from_link(&origin.address);
        known.is_ok_and(|known| known.endpoint_key == server.endpoint_key)
    });
    let before = before.into_iter().next();
    let name = match (wanted.name.trim(), &before) {
        ("", Some(before)) => before.name.as_str(),
        ("", None) => invitation.name.trim(),
        (name, _) => name,
    };
    let name: String = name.chars().take(80).collect();
    // The invitation works once, so everything else has to be right first.
    if name.is_empty() {
        return Err(AppError::bad_request("Give the other server a name"));
    }
    let lower = name.to_lowercase();
    if others.iter().any(|one| one.name.to_lowercase() == lower) {
        return Err(AppError::conflict(
            "Another source has this name. Choose a different one",
        ));
    }
    let key = state.origins().calling_key().await?;
    let caller = key.public().to_string();
    let bridge = Bridge::start_as(server.clone(), key).await?;
    let own = half();
    let join = Join {
        invitation: invitation.secret.clone(),
        name: own_name.to_owned(),
        seal: seal(&own),
    };
    let joined = async {
        let peer = Peer::through(bridge.base_url())?;
        // Without a half, this server was let in earlier.
        let Some(theirs) = peer.join(&join).await?.half else {
            return Ok(None);
        };
        peer.confirm(&own).await?;
        let keys = [&*server.endpoint_key, &*caller];
        Ok::<_, SourceError>(Some(code(keys, [&*theirs, &*own])))
    };
    let joined = joined.await;
    bridge.close().await;
    let code = joined.map_err(|error| {
        let status = StatusCode::UNPROCESSABLE_ENTITY;
        let why = match error.code() {
            "source-offline" => {
                "The other server does not answer. Ask its owner whether it \
                 can be reached from outside"
            }
            "source-ended" => {
                "This invitation has been used, or its time is over. Ask for \
                 a new one"
            }
            code => sources::sentence(code),
        };
        AppError::new(status, why)
    })?;
    let address = server.to_link()?;
    let mut transaction = pool.begin().await?;
    let new = Wanted {
        name: &name,
        address: &address,
        home: false,
        login: None,
        stream_limit: before.as_ref().and_then(|one| one.stream_limit),
    };
    let id = match &before {
        Some(before) => {
            origins::change(&mut transaction, before.id, &new).await?;
            before.id
        }
        None => {
            let id = Uuid::now_v7();
            origins::add(&mut transaction, id, Kind::Peer, &new).await?;
            id
        }
    };
    origins::compare(&mut transaction, id, code.as_deref()).await?;
    let words = format!("Asked {name} for its share");
    let target = Target::connection(&id.to_string(), &name);
    let change = Change::new("connection.accept_share", target, words);
    author.record(&mut *transaction, change).await?;
    transaction.commit().await?;
    info!(origin = %id, "asked another server for its share");
    state
        .origins()
        .refresh(id, &state.context().shutdown_token());
    let code = code.unwrap_or_default();
    answer(Asking { origin: id, code })
}
