//! The ordinary console calls the same resolver and inventory as the
//! native library picker. The console uses absolute server paths.
use super::*;
use crate::handlers::catalog::{management::source, repository, tools};
use ferrex_core::{
    api::types::catalog::{LibraryFamily, RegisterLibrary},
    database::{
        repositories::{
            catalog::{CatalogSchedule, LibrarySetup},
            library::PostgresLibraryRepository,
        },
        repository_ports::library::LibraryRepository,
    },
};

pub(super) fn family(kind: Kind) -> Option<LibraryFamily> {
    match kind {
        Kind::Music => Some(LibraryFamily::Music),
        Kind::Anime => Some(LibraryFamily::MixedVideo),
        Kind::Films | Kind::Series => None,
    }
}

pub(super) async fn lookup(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    id: Uuid,
) -> AppResult<Option<LibrarySetup>> {
    if !corpus.permits_library(LibraryId(id))
        || demo_mode::is_demo_mode(state)
        || !crate::infra::config::catalog_features(state.config()).any()
    {
        return Ok(None);
    }
    Ok(repository(state)
        .library_settings(corpus.account_id())
        .await?
        .into_iter()
        .find(|one| one.id.0 == id))
}

fn schedule(wanted: &Wanted) -> CatalogSchedule {
    CatalogSchedule {
        enabled: wanted.on,
        regular: wanted.regular,
        minutes: wanted.every_minutes,
    }
}

fn unavailable(code: StatusCode) -> AppError {
    AppError::new(
        code,
        "Choose a folder inside the configured source for this library",
    )
}

pub(super) async fn add(
    state: &AppState,
    author: &Author,
    corpus: &AuthorizedCorpus,
    family: LibraryFamily,
    wanted: &Wanted,
    scan: bool,
) -> AppResult<()> {
    let source = source(state, family).map_err(unavailable)?;
    let (base, roots) =
        source.relative(&wanted.folders).map_err(unavailable)?;
    let request = RegisterLibrary {
        name: wanted.name.clone(),
        roots,
        family,
        watch_for_changes: wanted.watches,
    };
    let library = repository(state)
        .by(author.clone())
        .register_with_schedule(
            corpus,
            base,
            &request,
            schedule(wanted),
            wanted.lookup,
            wanted.music_lookup.unwrap_or(false),
        )
        .await?;
    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(corpus.account_id())
        .await?;
    let setup = lookup(state, &current, library.id.0)
        .await?
        .ok_or_else(|| AppError::not_found("Refresh the library list"))?;
    restore(state, &setup).await;
    if setup.schedule.enabled && (scan || setup.schedule.regular) {
        order(state, author, &setup, Order::Start, false).await?;
    }
    Ok(())
}

pub(super) async fn change(
    state: &AppState,
    author: &Author,
    corpus: &AuthorizedCorpus,
    id: Uuid,
    family: LibraryFamily,
    wanted: &Wanted,
) -> AppResult<()> {
    let mut was = lookup(state, corpus, id)
        .await?
        .filter(|one| one.family == family)
        .ok_or_else(|| AppError::not_found("There is no such library"))?;
    let effective = crate::handlers::admin::review::lookup_choice(
        state,
        id,
        was.anime_lookup,
    );
    if let Some(seen) = &wanted.seen {
        if seen.lookup.is_some_and(|seen| seen != effective)
            || seen.music_lookup.is_some_and(|on| on != was.music_lookup)
        {
            return Err(AppError::conflict(
                "The metadata settings changed. Refresh the library before saving.",
            ));
        }
        was.name.clone_from(&seen.name);
        was.paths.clone_from(&seen.folders);
        was.watch = seen.watches;
        was.schedule = CatalogSchedule {
            enabled: seen.on,
            regular: seen.regular,
            minutes: seen.every_minutes,
        };
    }
    let source = source(state, family).map_err(unavailable)?;
    let (base, roots) =
        source.relative(&wanted.folders).map_err(unavailable)?;
    let mut now = LibrarySetup {
        music_lookup: wanted.music_lookup.unwrap_or(was.music_lookup),
        anime_lookup: wanted
            .lookup
            .filter(|v| *v != effective)
            .or(was.anime_lookup),
        name: wanted.name.trim().into(),
        paths: Vec::new(),
        watch: wanted.watches,
        schedule: schedule(wanted),
        ..was.clone()
    };
    for (root, requested) in roots.into_iter().zip(&wanted.folders) {
        if was.paths.contains(requested) {
            now.paths.push(requested.clone());
            continue;
        }
        let joined = base.join(root);
        if tokio::fs::canonicalize(&joined).await.ok().as_ref() != Some(&joined)
            || !tokio::fs::metadata(&joined).await.is_ok_and(|m| m.is_dir())
        {
            return Err(unavailable(StatusCode::UNPROCESSABLE_ENTITY));
        }
        now.paths.push(requested.clone());
    }
    repository(state)
        .by(author.clone())
        .update_settings(corpus, &was, &now)
        .await?;
    state
        .scan_control()
        .orchestrator()
        .unregister_library_watch(now.id)
        .await;
    restore(state, &now).await;
    Ok(())
}

async fn restore(state: &AppState, setup: &LibrarySetup) {
    if setup.schedule.enabled
        && setup.watch
        && state
            .scan_control()
            .orchestrator()
            .watch_catalog(setup.source(), tools(state))
            .await
            .is_err()
    {
        tracing::warn!(library_id=%setup.id, "Library watch pending restart");
    }
}

pub(super) async fn remove(
    state: &AppState,
    author: &Author,
    setup: LibrarySetup,
) -> AppResult<()> {
    PostgresLibraryRepository::new(state.postgres().pool().clone())
        .by(author.clone())
        .delete_library(setup.id)
        .await?;
    state
        .scan_control()
        .orchestrator()
        .unregister_library_watch(setup.id)
        .await;
    state.scan_control().forget_library(setup.id).await;
    Ok(())
}

pub(super) async fn order(
    state: &AppState,
    author: &Author,
    setup: &LibrarySetup,
    order: Order,
    refresh: bool,
) -> AppResult<()> {
    if !setup.schedule.enabled {
        return Err(AppError::conflict(
            "Turn on the library before scanning it",
        ));
    }
    let orchestrator = state.scan_control().orchestrator();
    if refresh {
        repository(state).refresh_evidence(setup.id).await?;
    }
    orchestrator
        .catalog_order(setup.source(), tools(state), order, true)
        .await?;
    let command = match order {
        Order::Start => ScanCommand::Start,
        Order::Pause => ScanCommand::Pause,
        Order::Resume => ScanCommand::Resume,
        Order::Stop => ScanCommand::Stop,
    };
    record_scan(state, author, setup.id, command, None)
        .await
        .map_err(unrecorded)?;
    Ok(())
}
