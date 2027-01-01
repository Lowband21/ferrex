//! Providers that titles can play from, for administrators.
//!
//! A login goes in and never comes out again. Changes to an account’s
//! audience also retire its withdrawn live screens. What a source lists is in
//! [`catalogue`].

pub mod catalogue;

use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
    origins::{
        self as sources,
        refresh::{Running, next_look},
        vault::Words,
    },
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::origins::{
    Account, Audience, Kind, Origin, Refresh, Switch, Titles, Trouble,
    WantedOrigin, Watching,
};
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::origins::{
        self, Wanted, catalogue as stored, overview,
        refreshes::{self, Counts, Ended},
        rules, viewers,
    },
    domain::{
        server_changes::{Author, Change, Target},
        users::user::User,
    },
    error::MediaError,
};
use ferrex_sources::{
    Provider, Secret, SourceError,
    offer::{Section, SectionOf},
    xtream::{EVERYTHING, Login, Panel, Xtream},
};
use futures::StreamExt;
use serde_json::json;
use sqlx::PgConnection;
use std::time::Duration;
use tracing::info;
use url::Url;
use uuid::Uuid;

type Answer<T = Vec<Origin>> = AppResult<Json<ApiResponse<T>>>;

/// Somebody waits while the titles of a provider are counted. They hear no
/// number if that takes longer.
const COUNTING: Duration = Duration::from_secs(10);

fn answer<T>(what: T) -> Answer<T> {
    Ok(Json(ApiResponse::success(what)))
}

fn said(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn gone() -> AppError {
    AppError::not_found("There is no such source any more")
}

/// A sentence that every app shows as it is.
fn refused(code: &str) -> AppError {
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    AppError::new(status, sources::sentence(code))
}

/// Every origin with how it is.
pub async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Answer {
    every(&state, &user).await
}

/// The same after a change. `reader` hears nothing about libraries that they
/// may not see.
async fn every(state: &AppState, reader: &User) -> Answer {
    let pool = state.postgres().pool().clone();
    let mut all = Vec::new();
    for origin in origins::all(&pool).await? {
        let last = refreshes::newest(&pool, origin.id, 1).await?.pop();
        let running = state.origins().refreshing(origin.id);
        let rules = rules::all(&pool, origin.id).await?;
        let titles = stored::totals(&pool, origin.id, &rules).await?;
        let next = last.as_ref().filter(|_| origin.enabled);
        let next = next.map(|last| next_look(&origin, last));
        let refresh = match (running, last) {
            (Some(running), _) => Some(going_on(running)),
            (None, Some(last)) => {
                let began = last.began_at;
                let came = overview::came_since(&pool, origin.id, began);
                let came_in = Some(came.await?);
                Some(Refresh {
                    came_in,
                    ..over(last)
                })
            }
            (None, None) => None,
        };
        let now = state.origins().watching(origin.id);
        let now = match now.is_empty() {
            true => Vec::new(),
            false => overview::watching(&pool, reader.id, &now).await?,
        };
        let number = |limit: Option<i32>| {
            limit.and_then(|limit| u32::try_from(limit).ok())
        };
        let in_use = state.origins().in_use(origin.id);
        // What the owner of a friend's server compares before they agree.
        let trouble = origin.trouble.as_ref().map(|(code, _)| code.as_str());
        let waits = trouble == Some(SourceError::Waiting.code());
        let code = origin.code.clone().filter(|_| waits);
        all.push(Origin {
            id: origin.id,
            kind: match origin.kind {
                origins::Kind::Peer => Kind::Peer,
                origins::Kind::Xtream => Kind::Xtream,
            },
            name: origin.name,
            address: origin.address,
            enabled: origin.enabled,
            live: origin.live,
            allowed_streams: number(origin.allowed_streams),
            stream_limit: number(origin.stream_limit),
            streams_in_use: u32::try_from(in_use).unwrap_or(u32::MAX),
            viewers: viewers::of(&pool, origin.id).await?,
            access_ends: origin.access_ends.map(said),
            answered_at: origin.answered_at.map(said),
            trouble: origin.trouble.map(|(code, since)| Trouble {
                why: sources::sentence(&code).into(),
                since: said(since),
                code,
            }),
            titles: Titles {
                films: titles.films,
                series: titles.series,
                films_taken: titles.films_taken,
                episodes_taken: titles.episodes_taken,
                series_taken: titles.series_taken,
                films_unclear: titles.films_unclear,
                series_unclear: titles.series_unclear,
            },
            next_look: next
                .filter(|_| {
                    refresh.as_ref().is_some_and(|it| it.ended_at.is_some())
                })
                .map(said),
            refresh,
            code,
            rules: u32::try_from(rules.len()).unwrap_or(u32::MAX),
            now: now.into_iter().map(watching).collect(),
        });
    }
    answer(all)
}

fn watching(one: overview::Watching) -> Watching {
    Watching {
        user: one.user,
        name: one.name,
        title: one.title,
        episode: numbered(one.season, one.episode),
        height: one.height.and_then(|height| u32::try_from(height).ok()),
    }
}

/// `S01E03`, for an episode.
pub(super) fn numbered(
    season: Option<i16>,
    episode: Option<i16>,
) -> Option<String> {
    let both = season.zip(episode);
    both.map(|(season, episode)| format!("S{season:02}E{episode:02}"))
}

fn going_on(running: Running) -> Refresh {
    Refresh {
        expected: running.expected(),
        ..shown(running.began_at, running.counts())
    }
}

fn over(refresh: refreshes::Refresh) -> Refresh {
    let why = match &refresh.result {
        Some(Ended::Failed(code)) => Some(sources::sentence(code).into()),
        _ => None,
    };
    // Without a task that works on it, the server stopped in the middle.
    let ended = refresh.ended_at.unwrap_or(refresh.began_at);
    Refresh {
        ended_at: Some(said(ended)),
        why,
        is_complete: refresh.result == Some(Ended::Completed),
        ..shown(refresh.began_at, refresh.counts)
    }
}

fn shown(began_at: DateTime<Utc>, counts: Counts) -> Refresh {
    Refresh {
        began_at: said(began_at),
        ended_at: None,
        why: None,
        is_complete: false,
        listed: counts.listed,
        added: counts.added,
        withdrawn: counts.withdrawn,
        held_back: counts.held_back,
        unreadable: counts.unreadable,
        came_in: None,
        expected: None,
    }
}

/// What somebody wants, once it makes sense.
struct Checked {
    name: String,
    login: Login,
    stream_limit: Option<i32>,
}

/// What it is called, and how many streams of it this server uses.
fn named(wanted: &WantedOrigin) -> AppResult<(&str, Option<i32>)> {
    let name = wanted.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::bad_request(
            "Give it a name of up to 80 letters",
        ));
    }
    let limit = wanted.stream_limit.filter(|limit| *limit > 0);
    Ok((name, limit.and_then(|limit| i32::try_from(limit).ok())))
}

impl Checked {
    fn new(wanted: &WantedOrigin, known: Option<&Words>) -> AppResult<Self> {
        if wanted.kind != Kind::Xtream {
            return Err(AppError::bad_request(
                "A friend's server is connected with an invitation",
            ));
        }
        let (name, stream_limit) = named(wanted)?;
        let word = |given: &str, known: Option<&Secret>| {
            let given = given.trim();
            let known = known.filter(|_| given.is_empty());
            known.map_or(given.to_owned(), |known| known.reveal().to_owned())
        };
        let user = word(&wanted.user, known.map(|one| &one.user));
        let password = word(&wanted.password, known.map(|one| &one.password));
        let login = Login::new(&wanted.address, &user, &password);
        let login = login.map_err(|why| {
            AppError::bad_request(ferrex_console::capital(&why.to_string()))
        })?;
        Ok(Self {
            name: name.to_owned(),
            login,
            stream_limit,
        })
    }

    fn words(&self) -> Words {
        let [user, password] = self.login.words().map(Clone::clone);
        Words { user, password }
    }

    fn wanted<'a>(
        &'a self,
        sealed: Option<&'a [u8]>,
        home: bool,
    ) -> Wanted<'a> {
        Wanted {
            name: &self.name,
            address: self.login.address().as_str(),
            home,
            login: sealed,
            stream_limit: self.stream_limit,
        }
    }

    /// Signs in once.
    async fn sign_in(
        &self,
    ) -> AppResult<(ferrex_sources::offer::Account, Panel)> {
        let panel = Panel::new(self.login.clone()).await;
        let panel = panel.map_err(|error| refused(error.code()))?;
        let account = panel.account().await;
        let account = account.map_err(|error| refused(error.code()))?;
        Ok((account, panel))
    }
}

/// How many titles of a kind a provider lists, unless it takes too long.
async fn count(provider: &Xtream, of: SectionOf) -> Option<i64> {
    let everything = Section {
        key: EVERYTHING.into(),
        of,
        name: String::new(),
    };
    let counted = async {
        let mut list = provider.list(&everything);
        let mut titles = 0;
        while let Some(some) = list.next().await {
            titles += some.ok()?.offers.len();
        }
        i64::try_from(titles).ok()
    };
    tokio::time::timeout(COUNTING, counted).await.ok()?
}

fn unkept(error: anyhow::Error) -> AppError {
    let public = "The server cannot keep sign-ins. Its log says why.";
    AppError::internal_logged(public, error)
}

/// Finds out whether a sign-in works and what there is, and saves nothing.
pub async fn try_out(Json(wanted): Json<WantedOrigin>) -> Answer<Account> {
    let (account, panel) = Checked::new(&wanted, None)?.sign_in().await?;
    let provider = Xtream::new(panel);
    let (films, series) = tokio::join!(
        count(&provider, SectionOf::Films),
        count(&provider, SectionOf::Series),
    );
    answer(Account {
        allowed_streams: account.streams,
        access_ends: account.ends.map(said),
        films,
        series,
    })
}

/// Connects a provider, if its sign-in works.
pub async fn connect(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Json(wanted): Json<WantedOrigin>,
) -> Answer {
    let checked = Checked::new(&wanted, None)?;
    let (account, panel) = checked.sign_in().await?;
    let home = panel.is_home();
    let id = Uuid::now_v7();
    let sealed = state.origins().vault().seal(id, &checked.words());
    let sealed = sealed.map_err(unkept)?;
    let words = format!("Connected {}, a source of titles", checked.name);
    let change = Change::new(
        "connection.connect_source",
        Target::connection(&id.to_string(), &checked.name),
        words,
    )
    .after(json!({
        "address": checked.login.address().as_str(),
        "streams": checked.stream_limit,
    }));
    in_one(&state, &author, Some(change), async |connection| {
        let kind = origins::Kind::Xtream;
        let wanted = checked.wanted(Some(&sealed), home);
        origins::add(connection, id, kind, &wanted).await?;
        Ok(true)
    })
    .await?;
    state.origins().note(id, Ok(&account)).await?;
    info!(origin = %id, name = checked.name, "connected a source");
    if let Some(titles) = wanted.titles {
        state.origins().expect(id, titles);
    }
    // Its catalogue is the next thing that somebody wants to see.
    state.origins().changed();
    every(&state, &user).await
}

/// Changes one. Without a new password the old one stays, but it only goes
/// to the address that it was entered for.
pub async fn change(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<WantedOrigin>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let before = origins::find(&pool, id).await?.ok_or_else(gone)?;
    if before.kind == origins::Kind::Peer {
        rename(&state, &author, &before, &wanted).await?;
        return every(&state, &user).await;
    }
    let known = match origins::login(&pool, id).await? {
        Some(sealed) => {
            state.origins().vault().open(id, &sealed).map_err(unkept)?
        }
        None => None,
    };
    let checked = Checked::new(&wanted, known.as_ref())?;
    let place = |address: &Url| address.origin().ascii_serialization();
    let was = Url::parse(&before.address).map(|was| place(&was));
    let moved = was.ok() != Some(place(checked.login.address()));
    if moved && wanted.password.trim().is_empty() {
        return Err(AppError::bad_request(
            "Enter the password again, because the address is another one",
        ));
    }
    let is_new = known.as_ref() != Some(&checked.words());
    let address = checked.login.address().as_str();
    let (mut account, mut home) = (None, before.home);
    if is_new || address != before.address {
        let (now, panel) = checked.sign_in().await?;
        (account, home) = (Some(now), panel.is_home());
    }
    let sealed = is_new
        .then(|| state.origins().vault().seal(id, &checked.words()))
        .transpose()
        .map_err(unkept)?;
    let told = |name: &str, address: &str, streams: Option<i32>, login| {
        json!({
            "name": name, "address": address, "streams": streams,
            "sign_in": login,
        })
    };
    let change = Change::edit(
        "connection.change_source",
        Target::connection(&id.to_string(), &checked.name),
        told(
            &before.name,
            &before.address,
            before.stream_limit,
            "as before",
        ),
        told(
            &checked.name,
            address,
            checked.stream_limit,
            if is_new { "a new one" } else { "as before" },
        ),
        |what| format!("Changed the {what} of {}", checked.name),
    );
    in_one(&state, &author, change, async |connection| {
        let wanted = checked.wanted(sealed.as_deref(), home);
        origins::change(connection, id, &wanted).await
    })
    .await?;
    if let Some(account) = account {
        state.origins().note(id, Ok(&account)).await?;
    }
    every(&state, &user).await
}

/// Changes what a friend's server is called here, and how many streams of it
/// this server uses. Where it is comes from its invitation.
async fn rename(
    state: &AppState,
    author: &Author,
    before: &origins::Origin,
    wanted: &WantedOrigin,
) -> AppResult<()> {
    let (name, stream_limit) = named(wanted)?;
    let told = |name: &str, streams: Option<i32>| json!({ "name": name, "streams": streams });
    let change = Change::edit(
        "connection.change_source",
        Target::connection(&before.id.to_string(), name),
        told(&before.name, before.stream_limit),
        told(name, stream_limit),
        |what| format!("Changed the {what} of {name}"),
    );
    in_one(state, author, change, async |connection| {
        let wanted = Wanted {
            name,
            address: &before.address,
            home: before.home,
            login: None,
            stream_limit,
        };
        origins::change(connection, before.id, &wanted).await
    })
    .await
}

/// Release any withdrawn live screens too. Otherwise a paused player
/// can occupy a tuner until it next asks for video.
async fn end_streams(state: &AppState, id: Uuid, viewers: Option<&[Uuid]>) {
    state.origins().forget(id);
    if let Some(viewers) = viewers
        && let Some(live) = state.broadcast.get().await
    {
        live.restrict_live(id, viewers);
    }
}

/// Takes one out, with the titles that only it has. What people watched
/// stays.
pub async fn disconnect(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    if origin.kind == origins::Kind::Peer {
        state.origins().say_goodbye(id).await;
    }
    let words = format!("Disconnected {}, a source of titles", origin.name);
    let target = Target::connection(&id.to_string(), &origin.name);
    let change = Change::new("connection.disconnect_source", target, words)
        .before(json!({ "address": origin.address }));
    in_one(&state, &author, Some(change), async |connection| {
        Ok(origins::remove(connection, id).await?.is_some())
    })
    .await?;
    state.origins().stop_refresh(id);
    end_streams(&state, id, Some(&[])).await;
    state.origins().changed();
    info!(origin = %id, name = origin.name, "disconnected a source");
    every(&state, &user).await
}

/// Lets titles play from one, or not.
pub async fn switch(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(Switch { enabled }): Json<Switch>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    if origin.enabled != enabled {
        let what = if enabled { "on" } else { "off" };
        let words = format!("Switched {} {what}", origin.name);
        let target = Target::connection(&id.to_string(), &origin.name);
        let change = Change::new("connection.switch_source", target, words)
            .before(json!({ "enabled": origin.enabled }))
            .after(json!({ "enabled": enabled }));
        in_one(&state, &author, Some(change), async |connection| {
            origins::enable(connection, id, enabled).await
        })
        .await?;
        if !enabled {
            state.origins().stop_refresh(id);
            end_streams(&state, id, Some(&[])).await;
        }
        state.origins().changed();
    }
    every(&state, &user).await
}

/// Says who may watch from one.
pub async fn keep_to(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    Json(Audience { viewers: wanted }): Json<Audience>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    let before = viewers::of(&pool, id).await?;
    let count = |who: &Option<Vec<Uuid>>| match who.as_ref().map(Vec::len) {
        None => "everybody".to_owned(),
        Some(0) => "nobody".into(),
        Some(1) => "one account".into(),
        Some(some) => format!("{some} accounts"),
    };
    if before != wanted {
        let words =
            format!("Let {} watch from {}", count(&wanted), origin.name);
        let target = Target::connection(&id.to_string(), &origin.name);
        let change = Change::new("connection.source_audience", target, words)
            .before(json!({ "viewers": before }))
            .after(json!({ "viewers": wanted }));
        in_one(&state, &author, Some(change), async |connection| {
            viewers::keep_to(connection, id, wanted.as_deref()).await
        })
        .await?;
        end_streams(&state, id, wanted.as_deref()).await;
    }
    every(&state, &user).await
}

/// Looks through a catalogue now.
pub async fn refresh(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    if !origin.enabled {
        return Err(refused("source-off"));
    }
    let stop = state.context().shutdown_token();
    state.origins().refresh(id, &stop);
    every(&state, &user).await
}

/// Stops that.
pub async fn stop_refresh(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
) -> Answer {
    state.origins().stop_refresh(id);
    every(&state, &user).await
}

/// Makes a change and records it, or does neither. `make` says whether there
/// still was something to change.
async fn in_one(
    state: &AppState,
    author: &Author,
    change: Option<Change>,
    make: impl AsyncFnOnce(&mut PgConnection) -> Result<bool, MediaError>,
) -> AppResult<()> {
    let mut transaction = state.postgres().pool().begin().await?;
    if !make(&mut transaction).await? {
        return Err(gone());
    }
    if let Some(change) = change {
        author.record(&mut *transaction, change).await?;
    }
    transaction.commit().await?;
    state.needs().soon();
    Ok(())
}
