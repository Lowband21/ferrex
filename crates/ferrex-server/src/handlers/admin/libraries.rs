//! Looking after libraries: their folders, their scans and what is in them.

use crate::{
    handlers::{
        media::handle_library::{
            add_library, change_library, delete_library_with_runtime_cleanup,
            reset_library_with_runtime_cleanup,
        },
        scan::record::{ScanCommand, record_scan},
    },
    infra::{
        app_state::AppState,
        author::unrecorded,
        demo_mode,
        errors::{AppError, AppResult},
        folders::{self, Closed, LibraryFolders},
        libraries,
        scan::scan_manager::ScanControlError,
    },
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::Utc;
use ferrex_console::libraries::{Kind, Libraries, New, Order, Place, Wanted};
use ferrex_core::{
    api::types::{ApiResponse, ScanRunMode, ScanStartDisposition},
    database::repositories::origins,
    domain::{
        content_access::AuthorizedCorpus, server_changes::Author,
        users::user::User,
    },
    infra::media::catalog_file::resolve_configured_root,
    types::{Library, LibraryId, LibraryType, ids::MovieReferenceBatchSize},
};
use serde::Deserialize;
use std::path::PathBuf;

mod local;
use tracing::info;
use uuid::Uuid;

type Answer = AppResult<Json<ApiResponse<Libraries>>>;

/// Retries of a file that cannot be read. Nobody ever changed the default.
const RETRIES: u32 = 3;
/// Longer names do not fit into the database.
const LONGEST_NAME: usize = 255;

/// Every library that this account may see.
pub async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Answer {
    let all = libraries::read(&state, user.id).await.map_err(|error| {
        AppError::internal_logged("The libraries cannot be read", error)
    })?;
    Ok(Json(ApiResponse::success(all)))
}

/// Adds a library, and scans it unless that can wait.
pub async fn add(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(New {
        library: wanted,
        scan,
    }): Json<New>,
) -> Answer {
    if demo_mode::is_demo_mode(&state) {
        return Err(AppError::conflict("The demo has its own libraries"));
    }
    if wanted.music_lookup.is_some() && wanted.kind != Kind::Music {
        return Err(AppError::bad_request(
            "MusicBrainz scan settings require a Music library.",
        ));
    }
    if wanted.lookup.is_some() && wanted.kind != Kind::Anime {
        return Err(AppError::bad_request(
            "TMDB scan settings require an Anime library.",
        ));
    }
    if let Some(family) = local::family(wanted.kind) {
        local::add(&state, &author, &corpus, family, &wanted, scan).await?;
        state.needs().soon();
        return read(State(state), Extension(user)).await;
    }
    if wanted.anime.is_some()
        && !crate::infra::config::catalog_features(state.config()).anime
    {
        return Err(AppError::not_found("Anime matching is unavailable"));
    }
    let paths = checked(&state, &corpus, &wanted, None).await?;
    let now = Utc::now();
    let library = Library {
        id: LibraryId::new(),
        name: wanted.name.trim().to_owned(),
        library_type: match wanted.kind {
            Kind::Films => LibraryType::Movies,
            Kind::Series => LibraryType::Series,
            Kind::Music | Kind::Anime => {
                return Err(AppError::bad_request("Unknown library type"));
            }
        },
        paths,
        scan_interval_minutes: wanted.every_minutes,
        last_scan: None,
        enabled: wanted.on,
        auto_scan: wanted.regular,
        watch_for_changes: wanted.watches,
        analyze_on_scan: false,
        max_retry_attempts: RETRIES,
        movie_ref_batch_size: MovieReferenceBatchSize::default(),
        created_at: now,
        updated_at: now,
        media: None,
    };
    info!(
        name = library.name,
        by = user.display_name,
        "adding a library"
    );
    add_library(&state, &author, library, scan, wanted.anime).await?;
    state.needs().soon();
    read(State(state), Extension(user)).await
}

/// Changes a library. What is in it stays what it was at first.
pub async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<Wanted>,
) -> Answer {
    if wanted.music_lookup.is_some() && wanted.kind != Kind::Music {
        return Err(AppError::bad_request(
            "MusicBrainz scan settings require a Music library.",
        ));
    }
    if wanted.lookup.is_some() && wanted.kind != Kind::Anime {
        return Err(AppError::bad_request(
            "TMDB scan settings require an Anime library.",
        ));
    }
    if let Some(family) = local::family(wanted.kind) {
        local::change(&state, &author, &corpus, id, family, &wanted).await?;
        state.needs().soon();
        return read(State(state), Extension(user)).await;
    }
    let mut was = known(&state, &corpus, id).await?;
    if let Some(seen) = &wanted.seen {
        // It is only changed if it is still like that.
        was.name.clone_from(&seen.name);
        was.paths = seen.folders.iter().map(PathBuf::from).collect();
        was.scan_interval_minutes = seen.every_minutes;
        was.enabled = seen.on;
        was.auto_scan = seen.regular;
        was.watch_for_changes = seen.watches;
    }
    let paths = checked(&state, &corpus, &wanted, Some(&was)).await?;
    let library = Library {
        name: wanted.name.trim().to_owned(),
        paths,
        scan_interval_minutes: wanted.every_minutes,
        enabled: wanted.on,
        auto_scan: wanted.regular,
        watch_for_changes: wanted.watches,
        ..was.clone()
    };
    info!(
        name = library.name,
        by = user.display_name,
        "changing a library"
    );
    let anime = if let Some(next) = wanted.anime {
        if !crate::infra::config::catalog_features(state.config()).anime
            || crate::infra::demo_mode::is_demo_mode(&state)
        {
            return Err(AppError::not_found("Anime matching is unavailable"));
        }
        let seen = wanted.seen.as_ref().and_then(|was| was.anime).ok_or_else(
            || AppError::conflict("Read the library again before saving"),
        )?;
        Some((seen, next))
    } else {
        None
    };
    change_library(&state, &author, &was, library, anime).await?;
    state.needs().soon();
    read(State(state), Extension(user)).await
}

/// Forgets a library. Its files stay where they are.
pub async fn remove(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> Answer {
    if let Some(setup) = local::lookup(&state, &corpus, id).await? {
        local::remove(&state, &author, setup).await?;
        state.needs().soon();
        return read(State(state), Extension(user)).await;
    }
    let library = known(&state, &corpus, id).await?;
    info!(
        name = library.name,
        by = user.display_name,
        "deleting a library"
    );
    delete_library_with_runtime_cleanup(&state, &author, library.id)
        .await
        .map_err(|error| {
            AppError::internal_logged("The library cannot be deleted", error)
        })?;
    state.needs().soon();
    read(State(state), Extension(user)).await
}

/// Forgets what is in a library and scans it from the start.
pub async fn reset(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> Answer {
    if let Some(setup) = local::lookup(&state, &corpus, id).await? {
        local::order(&state, &author, &setup, Order::Start, true).await?;
        return read(State(state), Extension(user)).await;
    }
    let library = known(&state, &corpus, id).await?;
    let by = user.display_name.as_str();
    info!(name = library.name, by, "scanning a library from the start");
    let once = Uuid::now_v7();
    reset_library_with_runtime_cleanup(&state, &author, library.id, once)
        .await
        .map_err(|error| {
            AppError::internal_logged("The library cannot be emptied", error)
        })?;
    read(State(state), Extension(user)).await
}

/// Starts, pauses, continues or stops the scan of a library.
pub async fn scan(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(wanted): Json<Order>,
) -> Answer {
    if let Some(setup) = local::lookup(&state, &corpus, id).await? {
        local::order(&state, &author, &setup, wanted, false).await?;
        return read(State(state), Extension(user)).await;
    }
    let library = known(&state, &corpus, id).await?;
    let by = user.display_name.as_str();
    info!(name = library.name, by, order = ?wanted, "scanning on request");
    order(&state, &author, library.id, wanted).await?;
    read(State(state), Extension(user)).await
}

async fn order(
    state: &AppState,
    author: &Author,
    library: LibraryId,
    order: Order,
) -> AppResult<()> {
    let scans = state.scan_control();
    if order == Order::Start {
        let mode = ScanRunMode::Manual;
        let started = scans.start_library_scan(library, None, mode).await;
        let scan = started.map_err(refused)?;
        if scan.disposition == ScanStartDisposition::Created {
            let start = ScanCommand::Start;
            record_scan(state, author, library, start, Some(&scan))
                .await
                .map_err(unrecorded)?;
        }
        return Ok(());
    }
    let all = scans.active_scans().await;
    let running = all.iter().find(|scan| scan.library_id == library);
    let running = running
        .ok_or_else(|| AppError::conflict("The scan is over already"))?;
    let id = &running.scan_id;
    let (command, done) = match order {
        Order::Start => return Ok(()),
        Order::Pause => {
            (ScanCommand::Pause, scans.pause_scan(library, id).await)
        }
        Order::Resume => {
            (ScanCommand::Resume, scans.resume_scan(library, id).await)
        }
        Order::Stop => {
            (ScanCommand::Stop, scans.cancel_scan(library, id).await)
        }
    };
    let scan = done.map_err(refused)?;
    if scan.status != running.status {
        record_scan(state, author, library, command, Some(&scan))
            .await
            .map_err(unrecorded)?;
    }
    Ok(())
}

fn refused(error: ScanControlError) -> AppError {
    let words = match &error {
        ScanControlError::LibraryNotFound => "There is no such library",
        ScanControlError::LibraryDisabled => {
            "This library is switched off. Switch it on first"
        }
        ScanControlError::ScanNotFound
        | ScanControlError::ScanNotRunning
        | ScanControlError::ScanTerminal => "The scan is over already",
        _ => {
            let words = "The scan does not do that. The log says why";
            return AppError::internal_logged(words, error);
        }
    };
    AppError::new(error.status_code(), words)
}

/// Which folder to look into.
#[derive(Debug, Deserialize)]
pub struct Where {
    #[serde(rename = "in")]
    folder: Option<PathBuf>,
    kind: Option<Kind>,
}

/// The folders in a folder of the server, to choose one for a library.
pub async fn folders(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Query(Where { folder, kind }): Query<Where>,
) -> AppResult<Json<ApiResponse<Place>>> {
    // Whoever named a folder for media meant that all of it is in there.
    let root = if kind == Some(Kind::Music) {
        if demo_mode::is_demo_mode(&state)
            || !crate::infra::config::catalog_features(state.config()).music
        {
            return Err(AppError::not_found("Music is unavailable"));
        }
        state
            .config()
            .settings
            .get(&ferrex_settings::catalog::folders::MUSIC)
            .or_else(|| state.config().media.root.clone())
            .ok_or_else(|| {
                AppError::not_found("No Music folder is configured")
            })?
            .into()
    } else {
        state.config().media.root.clone()
    };
    let usual = PathBuf::from("/media");
    let folder = folder.or_else(|| root.clone()).unwrap_or_else(|| {
        if usual.is_dir() {
            usual
        } else {
            PathBuf::from("/")
        }
    });
    let root = root.unwrap_or_else(|| PathBuf::from("/"));
    let name = folder.display().to_string();
    let others = LibraryFolders::load(state.postgres().pool(), &corpus).await?;
    // Nothing tells such a folder from one that is not there.
    let place = if folder != root && others.hide(&folder).await {
        Err(Closed::Said(folders::MISSING))
    } else {
        folders::inside(root.clone(), folder.clone()).await
    };
    let mut place = place.map_err(|closed| match closed {
        Closed::Outside => AppError::forbidden(format!(
            "Only folders in {} can be looked at",
            root.display()
        )),
        Closed::Said(why) => AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("The folder {name} {why}"),
        ),
    })?;
    let mut shown = Vec::with_capacity(place.folders.len());
    for name in place.folders {
        if !others.hide(&folder.join(&name)).await {
            shown.push(name);
        }
    }
    place.folders = shown;
    Ok(Json(ApiResponse::success(place)))
}

async fn known(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    id: Uuid,
) -> AppResult<Library> {
    let id = LibraryId(id);
    let hidden = !corpus.permits_library(id)
        || demo_mode::is_demo_mode(state) && !demo_mode::is_demo_library(&id);
    let library = state.unit_of_work().libraries.get_library(id).await?;
    let library = library
        .filter(|_| !hidden)
        .ok_or_else(|| AppError::not_found("There is no such library"))?;
    if state
        .broadcast
        .get()
        .await
        .is_some_and(|live| live.manages(id.0))
    {
        return Err(AppError::conflict(
            "This library is managed under Live TV",
        ));
    }
    Ok(library)
}

/// Whether a library can be like that. Returns where its folders really are.
async fn checked(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    wanted: &Wanted,
    was: Option<&Library>,
) -> AppResult<Vec<PathBuf>> {
    let refuse =
        |words: String| AppError::new(StatusCode::UNPROCESSABLE_ENTITY, words);
    let name = wanted.name.trim();
    if name.is_empty() || name.chars().count() > LONGEST_NAME {
        return Err(refuse("Give it a name that is not too long".into()));
    }
    if wanted.folders.is_empty() {
        // Titles can also come from elsewhere. Whoever takes the last folder
        // out of a library would lose all that is in it.
        let does_without = match was {
            Some(was) => was.paths.is_empty(),
            None => !origins::all(state.postgres().pool()).await?.is_empty(),
        };
        if !does_without {
            return Err(refuse("Choose at least one folder".into()));
        }
    }
    if wanted.every_minutes == 0 {
        return Err(refuse("Choose at least one minute between scans".into()));
    }
    let all = state.unit_of_work().libraries.list_libraries().await?;
    let other = move |one: &&Library| was.is_none_or(|was| was.id != one.id);
    let others = || all.iter().filter(other);
    let taken = |one: &&Library| one.name.to_lowercase() == name.to_lowercase();
    if let Some(other) = others().find(taken) {
        let seen = corpus.permits_library(other.id);
        let name = if seen { &other.name } else { name };
        let words = format!("There is a library called {name} already");
        return Err(AppError::conflict(words));
    }
    let hidden = LibraryFolders::load(state.postgres().pool(), corpus).await?;
    let in_another = |folder: &str| {
        let words = format!("Files in {folder} belong to another library");
        AppError::conflict(words)
    };
    let had = was.map(|was| was.paths.as_slice()).unwrap_or_default();
    let asked: Vec<_> = wanted.folders.iter().map(PathBuf::from).collect();
    let is_exchange = had.iter().any(|path| !asked.contains(path));
    let (mut paths, mut new) = (Vec::new(), Vec::new());
    for (folder, path) in wanted.folders.iter().zip(asked) {
        // What it has already may be away for a moment.
        if had.contains(&path) {
            paths.push(path);
            continue;
        }
        if !path.is_absolute() {
            let words = "A folder of the server begins with /";
            return Err(refuse(words.into()));
        }
        // Whether such a folder is there is not told.
        if hidden.hide(&path).await {
            return Err(in_another(folder));
        }
        match state.folders().ask(&path).await.wrong {
            // Nobody could tell which titles have come along.
            Some(folders::EMPTY) if is_exchange => {
                return Err(refuse(format!(
                    "The folder {folder} is empty. Is its disk connected?"
                )));
            }
            // It can still be filled.
            Some(folders::EMPTY) | None => {}
            Some(why) => {
                return Err(refuse(format!("The folder {folder} {why}")));
            }
        }
        let path = resolve_configured_root(&path).await.map_err(|error| {
            refuse(format!("The folder {folder} cannot be used: {error}"))
        })?;
        if state
            .broadcast
            .get()
            .await
            .is_some_and(|live| live.overlaps(&path))
        {
            return Err(AppError::conflict(
                "Choose a folder outside the recording storage",
            ));
        }
        if !paths.contains(&path) {
            paths.push(path.clone());
            new.push(path);
        }
    }
    // A file can only be in one library.
    if let Some((other, theirs, mine)) = folders::shared(others(), &new).await {
        if !corpus.permits_library(other.id) {
            return Err(in_another(&mine.display().to_string()));
        }
        let place = theirs.display();
        let words = format!("{} has the folder {place} already", other.name);
        return Err(AppError::conflict(words));
    }
    Ok(paths)
}
