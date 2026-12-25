//! Other programs that work with the server.

use crate::infra::{
    app_state::AppState,
    author::unrecorded,
    config::store::Author,
    connections::{
        self,
        keys::{Given, Use, administrators},
        programs::{self, Reader},
    },
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    body::to_bytes,
    extract::{FromRequestParts, Path, Request, State},
    http::{StatusCode, header::HOST, request::Parts},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::connections::{
    Connected, Connections, Key, Parted, Sight, Target, Trial, Used, Visit,
    WantedKey, WantedProgram, WantedTarget,
};
use ferrex_core::{
    api::types::ApiResponse,
    domain::{
        content_access::AuthorizedCorpus,
        server_changes::{self, Change, Target as About},
        users::user::User,
    },
};
use serde_json::json;
use std::convert::Infallible;
use tracing::info;

type Answer<T = Connections> = AppResult<Json<ApiResponse<T>>>;

/// What a program tells is shorter than this, even if it renamed all episodes
/// of a long series at once.
const LONGEST: usize = 16 << 20;

/// Everything that is connected. Nothing secret is part of it, and libraries
/// that the reader may not see are not named.
pub async fn read(
    State(state): State<AppState>,
    Extension(reader): Extension<AuthorizedCorpus>,
) -> Answer {
    let all = everything(&state, &reader).await?;
    Ok(Json(ApiResponse::success(all)))
}

async fn everything(
    state: &AppState,
    reader: &AuthorizedCorpus,
) -> AppResult<Connections> {
    let all = state.connections();
    let postgres = state.postgres();
    let administrators = administrators(postgres.pool()).await?;
    let mut keys: Vec<Key> = all
        .now()
        .keys
        .iter()
        .map(|(id, key)| Key {
            id: id.clone(),
            name: key.name.clone(),
            may: key.may,
            made_at: key.made_at.map(said),
            made_by: key.made_by.as_ref().map(|by| by.name.clone()),
            used: all.last_use(id).map(used),
            problem: key.problem(&administrators),
        })
        .collect();
    keys.sort_by_key(|key| key.name.to_lowercase());
    let reader = Reader::of(state, reader).await?;
    Ok(Connections {
        file: all.path().display().to_string(),
        keys,
        targets: targets(all),
        programs: all.programs(&reader).await,
    })
}

fn targets(all: &connections::Connections) -> Vec<Target> {
    let now = all.now();
    let mut targets: Vec<Target> = now
        .targets
        .iter()
        .map(|(id, target)| {
            let (delivery, waiting) = all.delivery(id);
            Target {
                id: id.clone(),
                name: target.name.clone(),
                by: target.by,
                address: target.shown_address(),
                user: target.user.clone(),
                has_password: !target.password.is_empty(),
                from: target.from.clone(),
                to: target.to.clone(),
                wants: target.wants.iter().copied().collect(),
                arrived_at: delivery.arrived_at.map(said),
                waiting,
                problem: delivery.trouble.map(|trouble| trouble.why),
            }
        })
        .collect();
    targets.sort_by_key(|target| target.name.to_lowercase());
    targets
}

fn used(how: Use) -> Used {
    Used {
        at: said(how.at),
        from: how.from.map(|from| from.to_string()),
        by: how.by,
    }
}

fn said(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Makes a key for another program. The answer has it for the only time, so
/// there is no key without this answer.
pub async fn make_key(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Json(wanted): Json<WantedKey>,
) -> AppResult<Response> {
    let by = Author {
        id: Some(user.id),
        name: user.display_name.clone(),
    };
    let all = state.connections();
    let made = all.make_key(&wanted, by)?;
    let name = wanted.name.trim();
    let words = format!("Made the key {name}");
    let key = About::key(&made.id, name);
    let change = Change::new("connection.make_key", key, words)
        .after(json!({ "opens": wanted.may.title() }));
    let recorded = author.record(state.postgres().pool(), change).await;
    if recorded.is_err() {
        // Nobody has seen it, and nobody could see it later.
        all.revoke_key(&made.id)?;
        return Err(AppError::internal(
            "There is no new key, because it could not be recorded. The \
             server's log says why",
        ));
    }
    info!(id = made.id, may = ?wanted.may, by = user.display_name, "made a key");
    Ok((StatusCode::CREATED, Json(ApiResponse::success(made))).into_response())
}

/// Revokes a key.
pub async fn revoke_key(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    reader: Extension<AuthorizedCorpus>,
    Path(id): Path<String>,
) -> Answer {
    let key = state.connections().revoke_key(&id)?;
    info!(id, name = key.name, by = user.display_name, "revoked a key");
    let words = format!("Revoked the key {}", key.name);
    let key = About::key(&id, &key.name);
    let change = Change::new("connection.revoke_key", key, words);
    record(&state, &author, change).await?;
    read(State(state), reader).await
}

/// Adds a place that messages go to.
pub async fn add_target(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    reader: Extension<AuthorizedCorpus>,
    Json(wanted): Json<WantedTarget>,
) -> Answer {
    let (name, by) = (wanted.name.trim().to_owned(), wanted.by);
    let id = state.connections().add_target(wanted)?;
    info!(
        id,
        name,
        ?by,
        who = user.display_name,
        "messages go somewhere new"
    );
    let words = format!("Added {name}, a place for messages");
    let place = About::connection(&id, &name);
    let change = Change::new("connection.create", place, words)
        .after(json!({ "through": by.title() }));
    record(&state, &author, change).await?;
    read(State(state), reader).await
}

/// Changes one.
pub async fn change_target(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    reader: Extension<AuthorizedCorpus>,
    Path(id): Path<String>,
    Json(wanted): Json<WantedTarget>,
) -> Answer {
    let name = wanted.name.trim().to_owned();
    state.connections().change_target(&id, wanted)?;
    info!(id, who = user.display_name, "changed where messages go");
    let words = format!("Changed {name}, a place for messages");
    let place = About::connection(&id, &name);
    let change = Change::new("connection.update", place, words);
    record(&state, &author, change).await?;
    read(State(state), reader).await
}

/// Removes one.
pub async fn remove_target(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    reader: Extension<AuthorizedCorpus>,
    Path(id): Path<String>,
) -> Answer {
    let target = state.connections().remove_target(&id)?;
    let name = target.name;
    info!(
        id,
        name,
        who = user.display_name,
        "no messages go there any more"
    );
    let words = format!("Deleted {name}, a place for messages");
    let place = About::connection(&id, &name);
    let change = Change::new("connection.delete", place, words);
    record(&state, &author, change).await?;
    read(State(state), reader).await
}

/// Sends a message, and says exactly why if it does not arrive.
pub async fn try_target(
    State(state): State<AppState>,
    reader: Extension<AuthorizedCorpus>,
    Json(trial): Json<Trial>,
) -> Answer {
    let Trial { id, target } = trial;
    state
        .connections()
        .try_target(id.as_deref(), target)
        .await?;
    read(State(state), reader).await
}

/// Where whoever asks has found this server. A program that is about to be
/// connected probably finds it there as well.
pub struct FoundAt(Option<String>);

impl FromRequestParts<AppState> for FoundAt {
    type Rejection = Infallible;

    async fn from_request_parts(
        asked: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Infallible> {
        Ok(Self(found_at(state, asked)))
    }
}

fn found_at(state: &AppState, asked: &Parts) -> Option<String> {
    let headers = &asked.headers;
    let host = headers.get(HOST).and_then(|host| host.to_str().ok());
    let host = host.or_else(|| Some(asked.uri.authority()?.as_str()))?;
    // For another machine, this name is that machine itself.
    let url = url::Url::parse(&format!("http://{host}")).ok()?;
    if programs::means_itself(&url) {
        return None;
    }
    let proxy = state.config().security.trust_proxy_headers;
    let secure = headers.get("x-forwarded-proto").filter(|_| proxy);
    let scheme = match secure {
        Some(scheme) if scheme == "https" => "https",
        Some(_) => "http",
        None => programs::scheme(state),
    };
    Some(format!("{scheme}://{host}"))
}

/// Looks at a program without connecting it.
pub async fn visit(
    State(state): State<AppState>,
    Extension(reader): Extension<AuthorizedCorpus>,
    FoundAt(here): FoundAt,
    Json(visit): Json<Visit>,
) -> Answer<Sight> {
    let Visit { id, program } = visit;
    let reader = Reader::of(&state, &reader).await?;
    let id = id.as_deref();
    let sight = programs::look_at(&state, id, &program, here, &reader).await?;
    Ok(Json(ApiResponse::success(sight)))
}

/// Does something to its end, also if whoever asked goes away. Half a
/// connection would be worse than none.
async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = AppResult<T>> + Send + 'static,
) -> AppResult<T> {
    let done = tokio::spawn(work).await;
    done.map_err(|_| AppError::internal("Ferrex broke down over it"))?
}

/// Puts on record what somebody did to the connection of a program.
async fn record_program(
    state: &AppState,
    author: &server_changes::Author,
    action: &'static str,
    words: &str,
    id: &str,
    name: &str,
) -> AppResult<()> {
    let words = format!("{words} {name}");
    let change = Change::new(action, About::connection(id, name), words);
    record(state, author, change).await
}

/// Puts on record that somebody made or changed such a connection. Returns
/// its id, and what somebody has to enter in the program. The answer has that
/// for the only time, so there is no such connection without this answer.
async fn record_connected(
    state: &AppState,
    author: &server_changes::Author,
    (action, words): (&'static str, &str),
    mut done: programs::Connected,
) -> AppResult<(String, Option<String>)> {
    let (id, enter) = (done.id.clone(), done.enter.take());
    let name = {
        let now = state.connections().now();
        let program = now.programs.get(&id);
        program.map_or_else(|| id.clone(), |program| program.name.clone())
    };
    let recorded = record_program(state, author, action, words, &id, &name);
    let recorded = recorded.await;
    if enter.is_some() && recorded.is_err() {
        done.undo(state.connections())?;
        return Err(AppError::internal(
            "Nothing has changed, because it could not be recorded. The \
             server's log says why",
        ));
    }
    recorded?;
    Ok((id, enter))
}

/// Connects a program that brings films or series.
pub async fn connect(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    reader: Extension<AuthorizedCorpus>,
    FoundAt(here): FoundAt,
    Json(wanted): Json<WantedProgram>,
) -> Answer<Connected> {
    let (all, sees) = (state.clone(), Reader::of(&state, &reader).await?);
    let done = to_the_end(async move {
        let done = programs::connect(&all, None, &wanted, here, &sees).await?;
        let did = ("connection.create", "Connected");
        record_connected(&all, &author, did, done).await
    });
    let (id, enter) = done.await?;
    info!(id, who = user.display_name, "connected a program");
    connected(&state, &reader, enter).await
}

/// Changes such a connection.
pub async fn change_program(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    reader: Extension<AuthorizedCorpus>,
    Path(id): Path<String>,
    FoundAt(here): FoundAt,
    Json(wanted): Json<WantedProgram>,
) -> Answer<Connected> {
    let (all, sees) = (state.clone(), Reader::of(&state, &reader).await?);
    let done = to_the_end(async move {
        let id = Some(&*id);
        let done = programs::connect(&all, id, &wanted, here, &sees).await?;
        let did = ("connection.update", "Changed the connection to");
        record_connected(&all, &author, did, done).await
    });
    let (id, enter) = done.await?;
    info!(
        id,
        who = user.display_name,
        "changed the connection of a program"
    );
    connected(&state, &reader, enter).await
}

async fn connected(
    state: &AppState,
    reader: &AuthorizedCorpus,
    enter: Option<String>,
) -> Answer<Connected> {
    let connections = everything(state, reader).await?;
    let done = Connected { connections, enter };
    Ok(Json(ApiResponse::success(done)))
}

/// Finds out whether such a connection works, and puts right what it can.
pub async fn try_program(
    State(state): State<AppState>,
    reader: Extension<AuthorizedCorpus>,
    Path(id): Path<String>,
) -> Answer {
    programs::try_out(&state, &id).await?;
    read(State(state), reader).await
}

/// Ends such a connection.
pub async fn disconnect(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<server_changes::Author>,
    Extension(reader): Extension<AuthorizedCorpus>,
    Path(id): Path<String>,
) -> Answer<Parted> {
    let (all, one) = (state.clone(), id.clone());
    let ended = to_the_end(async move {
        let ended = programs::disconnect(&all, &one).await?;
        let (name, did) = (&ended.0.name, "connection.delete");
        record_program(&all, &author, did, "Disconnected", &one, name).await?;
        Ok(ended)
    });
    let (program, left) = ended.await?;
    let (name, who) = (program.name, user.display_name);
    info!(
        id,
        name,
        who,
        left = left.is_some(),
        "disconnected a program"
    );
    let connections = everything(&state, &reader).await?;
    Ok(Json(ApiResponse::success(Parted { connections, left })))
}

/// A connected program tells what it did, whatever that looks like. It is the
/// only one who gets here, with a key that opens nothing else.
pub async fn hear(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> AppResult<StatusCode> {
    let given = request.extensions().get::<Given>();
    let all = state.connections();
    if !given.is_some_and(|Given(key)| all.is_program(&id, key)) {
        let why = "This key belongs to no program that is connected here";
        return Err(AppError::unauthorized(why));
    }
    let (about, body) = request.into_parts();
    let told = to_bytes(body, LONGEST).await;
    let told = told.map_err(|_| AppError::bad_request("This is too long"))?;
    programs::hear(&state, &id, about.uri.query(), told);
    Ok(StatusCode::NO_CONTENT)
}

/// Puts on record what is done already. These changes are made in a file and
/// in other programs, so no transaction can hold them back.
async fn record(
    state: &AppState,
    author: &server_changes::Author,
    change: Change,
) -> AppResult<()> {
    let recorded = author.record(state.postgres().pool(), change).await;
    recorded.map_err(unrecorded)
}
