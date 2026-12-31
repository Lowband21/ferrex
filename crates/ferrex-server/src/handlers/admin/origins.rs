//! Providers that titles can play from, for administrators.
//!
//! A login goes in and never comes out again. Changes to an account’s
//! audience also retire its withdrawn live screens.

use super::review::Search;
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
    origins::{self as sources, refresh::Running, vault::Words},
    review,
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::origins::{
    Account, Asked, Audience, Decision, Kind, Offer, Only, Origin, Preview,
    Refresh, Rule, Section, Switch, Titles, Trouble, WantedOrigin,
};
use ferrex_console::review::Candidate;
use ferrex_core::{
    api::types::ApiResponse,
    database::repositories::origins::{
        self, Wanted, offers,
        refreshes::{self, Counts, Ended},
        rules, taken, viewers,
    },
    domain::{
        scan::actors::provider::evidence::{Said, Subject},
        server_changes::{Author, Change, Target},
    },
    error::MediaError,
    types::LibraryId,
};
use ferrex_sources::{
    Secret, SourceError, name::language, offer::SectionOf, xtream::Login,
};
use serde_json::json;
use sqlx::PgConnection;
use tracing::info;
use url::Url;
use uuid::Uuid;

type Answer<T = Vec<Origin>> = AppResult<Json<ApiResponse<T>>>;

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
pub async fn read(State(state): State<AppState>) -> Answer {
    let pool = state.postgres().pool().clone();
    let mut all = Vec::new();
    for origin in origins::all(&pool).await? {
        let last = refreshes::newest(&pool, origin.id, 1).await?.pop();
        let running = state.origins().refreshing(origin.id);
        let titles = offers::totals(&pool, origin.id).await?;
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
            },
            refresh: running.map(going_on).or_else(|| last.map(over)),
            code,
        });
    }
    answer(all)
}

fn going_on(running: Running) -> Refresh {
    shown(running.began_at, running.counts())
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

    /// Signs in once. Says as well whether the provider is in this house.
    async fn sign_in(
        &self,
    ) -> AppResult<(ferrex_sources::offer::Account, bool)> {
        let panel = ferrex_sources::xtream::Panel::new(self.login.clone());
        let panel = panel.await.map_err(|error| refused(error.code()))?;
        let account = panel.account().await;
        let account = account.map_err(|error| refused(error.code()))?;
        Ok((account, panel.is_home()))
    }
}

fn unkept(error: anyhow::Error) -> AppError {
    let public = "The server cannot keep sign-ins. Its log says why.";
    AppError::internal_logged(public, error)
}

/// Finds out whether a sign-in works, and saves nothing.
pub async fn try_out(Json(wanted): Json<WantedOrigin>) -> Answer<Account> {
    let (account, _) = Checked::new(&wanted, None)?.sign_in().await?;
    answer(Account {
        allowed_streams: account.streams,
        access_ends: account.ends.map(said),
    })
}

/// Connects a provider, if its sign-in works.
pub async fn connect(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Json(wanted): Json<WantedOrigin>,
) -> Answer {
    let checked = Checked::new(&wanted, None)?;
    let (account, home) = checked.sign_in().await?;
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
    // Its catalogue is the next thing that somebody wants to see.
    state.origins().changed();
    read(State(state)).await
}

/// Changes one. Without a new password the old one stays, but it only goes
/// to the address that it was entered for.
pub async fn change(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<WantedOrigin>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let before = origins::find(&pool, id).await?.ok_or_else(gone)?;
    if before.kind == origins::Kind::Peer {
        rename(&state, &author, &before, &wanted).await?;
        return read(State(state)).await;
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
        let (now, is_home) = checked.sign_in().await?;
        (account, home) = (Some(now), is_home);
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
    read(State(state)).await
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
    read(State(state)).await
}

/// Lets titles play from one, or not.
pub async fn switch(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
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
    read(State(state)).await
}

/// Says who may watch from one.
pub async fn keep_to(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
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
    read(State(state)).await
}

/// Looks through a catalogue now.
pub async fn refresh(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    if !origin.enabled {
        return Err(refused("source-off"));
    }
    let stop = state.context().shutdown_token();
    state.origins().refresh(id, &stop);
    read(State(state)).await
}

/// Stops that.
pub async fn stop_refresh(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer {
    state.origins().stop_refresh(id);
    read(State(state)).await
}

/// The parts of a catalogue.
pub async fn sections(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<Vec<Section>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let all = offers::sections(&pool, id).await?.into_iter();
    answer(
        all.map(|(section, titles)| Section {
            key: section.key,
            series: section.of == SectionOf::Series,
            name: section.name,
            titles,
        })
        .collect(),
    )
}

/// A page of a catalogue.
pub async fn page(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(asked): Query<Asked>,
) -> Answer<Vec<Offer>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let asked = offers::Asked {
        series: asked.series,
        words: asked.words.as_deref(),
        section: asked.section.as_deref(),
        only: asked.only.map(|only| match only {
            Only::Taken => offers::Only::Taken,
            Only::Doubtful => offers::Only::Doubtful,
            Only::Decided => offers::Only::Decided,
        }),
        after: asked.after,
    };
    let all = offers::page(&pool, id, &asked).await?.into_iter();
    answer(
        all.map(|one| Offer {
            id: one.id,
            name: one.name,
            title: one.title,
            year: one.year,
            language: one.language,
            height: one.height,
            hdr: one.hdr,
            adult: one.adult,
            sections: one.sections,
            tmdb_id: one.tmdb_id,
            is_doubtful: one.is_doubtful,
            take: one.take,
            is_taken: one.is_taken,
        })
        .collect(),
    )
}

/// Decides about one title, whatever the rules say.
pub async fn decide(
    State(state): State<AppState>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
    Json(Decision { take, tmdb }): Json<Decision>,
) -> Answer<()> {
    let pool = state.postgres().pool().clone();
    let mut both = pool.begin().await?;
    let mut is_there = rules::decide(&mut both, id, offer, take).await?;
    if let Some(tmdb) = tmdb {
        is_there &= taken::choose(&mut both, id, offer, tmdb).await?;
    }
    if !is_there {
        return Err(gone());
    }
    both.commit().await?;
    state.origins().changed();
    answer(())
}

/// Titles that somebody could have in mind for one.
pub async fn titles(
    State(state): State<AppState>,
    Path((id, offer)): Path<(Uuid, Uuid)>,
    Query(Search { text }): Query<Search>,
) -> Answer<Vec<Candidate>> {
    let pool = state.postgres().pool().clone();
    let offered = taken::offered(&pool, &[offer]).await?.pop();
    let is_of_it =
        |one: &taken::Offered| one.origin == id && one.place.is_none();
    let offered = offered.filter(is_of_it).ok_or_else(gone)?;
    let subject = match offered.is_series {
        true => Subject::Series,
        false => Subject::Film,
    };
    let said = Said::of_names(&offered.names());
    let found = review::titles(&state, subject, &text, &said).await;
    answer(found.map_err(|error| {
        AppError::internal_logged("TMDB does not answer", error)
    })?)
}

/// What is taken from an origin by itself.
pub async fn read_rules(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Answer<Vec<Rule>> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let all = rules::all(&pool, id).await?.into_iter();
    answer(
        all.map(|rule| Rule {
            series: rule.series,
            library: rule.library.0,
            sections: rule.sections,
            languages: rule.languages,
            min_height: rule.min_height,
            adult: rule.adult,
            unsure: rule.unsure,
        })
        .collect(),
    )
}

fn known(rules: Vec<Rule>) -> Vec<rules::Rule> {
    let lower = |all: Vec<String>| -> Vec<String> {
        let all = all.iter().map(|one| one.trim().to_lowercase());
        all.map(|one| language(&one).to_owned()).collect()
    };
    let rules = rules.into_iter().map(|rule| rules::Rule {
        series: rule.series,
        library: LibraryId(rule.library),
        sections: rule.sections,
        languages: rule.languages.map(lower),
        min_height: rule.min_height.filter(|height| *height > 0),
        adult: rule.adult,
        unsure: rule.unsure,
    });
    rules.collect()
}

/// Replaces the rules of an origin.
pub async fn put_rules(
    State(state): State<AppState>,
    Extension(author): Extension<Author>,
    Path(id): Path<Uuid>,
    Json(rules): Json<Vec<Rule>>,
) -> Answer<Vec<Rule>> {
    let pool = state.postgres().pool().clone();
    let origin = origins::find(&pool, id).await?.ok_or_else(gone)?;
    let libraries = rules.iter().map(|rule| LibraryId(rule.library));
    let libraries: Vec<LibraryId> = libraries.collect();
    let words = match rules.len() {
        0 => format!("Takes nothing by itself from {} any more", origin.name),
        _ => format!("Changed what is taken from {}", origin.name),
    };
    let target = Target::connection(&id.to_string(), &origin.name);
    let change = Change::new("connection.source_rules", target, words)
        .after(json!({ "rules": rules }))
        .naming(libraries);
    let rules = known(rules);
    in_one(&state, &author, Some(change), async |connection| {
        rules::replace(connection, id, &rules).await?;
        Ok(true)
    })
    .await?;
    state.origins().changed();
    read_rules(State(state), Path(id)).await
}

/// What rules would do with the catalogue as it is. Nothing is saved.
pub async fn preview(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(rules): Json<Vec<Rule>>,
) -> Answer<Preview> {
    let pool = state.postgres().pool().clone();
    origins::find(&pool, id).await?.ok_or_else(gone)?;
    let mut transaction = pool.begin().await?;
    rules::replace(&mut transaction, id, &known(rules)).await?;
    let found = rules::preview(&mut transaction, id).await?;
    transaction.rollback().await?;
    answer(Preview {
        taken: found.taken,
        here: found.here,
        doubtful: found.doubtful,
        untold: found.untold,
    })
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
