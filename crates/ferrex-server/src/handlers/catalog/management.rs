//! The owner surface is separate from viewing, including for a PIN login.
//! Every result acknowledges the submitted scope. In particular creation
//! never issues a grant for the new library. The client has to verify again.
use super::*;
use std::path::{Path, PathBuf};

/// Paths from clients always stay relative. A dedicated music mount is
/// selectable as one folder. Its siblings never enter the folder browser.
pub(crate) struct Source {
    base: PathBuf,
    only: Option<String>,
}

impl Source {
    pub(crate) fn relative(
        &self,
        paths: &[String],
    ) -> Result<(&Path, Vec<String>), StatusCode> {
        let mut roots = Vec::with_capacity(paths.len());
        for path in paths {
            let relative = Path::new(path)
                .strip_prefix(&self.base)
                .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
            if !ferrex_core::infra::media::catalog_file::safe_relative(relative)
            {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            roots.push(relative.to_string_lossy().into_owned());
        }
        Ok((self.validate(&roots)?, roots))
    }

    pub(super) fn validate(
        &self,
        roots: &[String],
    ) -> Result<&Path, StatusCode> {
        if let Some(only) = &self.only
            && roots.iter().any(|r| !Path::new(r).starts_with(only))
        {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        Ok(&self.base)
    }

    async fn folders(
        &self,
        repo: &PostgresCatalogRepository,
        parent: &str,
        after: Option<&str>,
    ) -> Result<LibraryResult, StatusCode> {
        if let Some(only) = &self.only {
            if parent.is_empty() {
                return repo
                    .source_mount(&self.base, only, after)
                    .await
                    .map_err(status);
            }
            if !Path::new(parent).starts_with(only) {
                return Err(StatusCode::NOT_FOUND);
            }
        }
        repo.source_folders(&self.base, parent, after)
            .await
            .map_err(status)
    }
}

pub(crate) fn source(
    state: &AppState,
    family: LibraryFamily,
) -> Result<Source, StatusCode> {
    let config = state.config();
    if !catalog_features(config).permits(family)
        || family.video_library().is_some()
    {
        return Err(StatusCode::NOT_FOUND);
    }
    if family == LibraryFamily::Music
        && let Some(mount) = config
            .settings
            .get(&ferrex_settings::catalog::folders::MUSIC)
    {
        let name = mount
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|_| mount.is_absolute())
            .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        return Ok(Source {
            base: mount
                .parent()
                .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?
                .to_owned(),
            only: Some(name.to_owned()),
        });
    }
    Ok(Source {
        base: config
            .media
            .root
            .clone()
            .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?,
        only: None,
    })
}

pub(super) async fn controls(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    permissions: &UserPermissions,
    session: SessionScope,
) -> Result<LibraryControls, StatusCode> {
    if session != SessionScope::Full {
        return Ok(LibraryControls::default());
    }
    let scan = require(permissions, permissions::LIBRARIES_SCAN).is_ok();
    let can_add =
        scan && require(permissions, permissions::LIBRARIES_CREATE).is_ok();
    let create =
        can_add && source(state, LibraryFamily::PersonalVideos).is_ok();
    let presets = [LibraryFamily::Music, LibraryFamily::MixedVideo]
        .into_iter()
        .filter(|f| can_add && source(state, *f).is_ok())
        .collect();
    let owned = if state.config().media.catalog_rehearsal {
        repository(state)
            .owned_libraries(corpus)
            .await
            .map_err(status)?
    } else {
        Vec::new()
    };
    let offline_days = offline::days(state, session, permissions);
    Ok(LibraryControls {
        video_watch: catalog_features(state.config()).anime,
        recording_shelves: catalog_features(state.config()).music,
        artwork_filter: catalog_features(state.config()).music
            || catalog_features(state.config()).anime,
        edit_music_covers: catalog_features(state.config()).music
            && require(permissions, permissions::LIBRARIES_UPDATE).is_ok(),
        anime_profiles: Vec::new(),
        offline_days,
        profile_downloads: offline_days > 0
            && catalog_features(state.config()).anime,
        resume_queue: catalog_features(state.config()).music
            || catalog_features(state.config()).anime,
        create,
        presets,
        scan,
        owned,
    })
}

pub(super) async fn manage(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(session): Extension<SessionScope>,
    Extension(author): Extension<Author>,
    Json(request): Json<ManageRequest>,
) -> Result<Response, StatusCode> {
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    if request.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    let repo = repository(&state).by(author.clone());
    let private = LibraryFamily::PersonalVideos;
    let action = match request.action {
        LibraryAction::Folders { parent, after } => LibraryAction::Sources {
            family: private,
            parent,
            after,
        },
        LibraryAction::Create { name, roots } => LibraryAction::Add {
            family: private,
            name,
            roots,
        },
        action => action,
    };
    let result = match action {
        LibraryAction::Sources {
            family,
            parent,
            after,
        } => {
            require(&permissions, permissions::LIBRARIES_CREATE)?;
            require(&permissions, permissions::LIBRARIES_SCAN)?;
            source(&state, family)?
                .folders(&repo, &parent, after.as_deref())
                .await?
        }
        LibraryAction::Add {
            family,
            name,
            roots,
        } => {
            let request = RegisterLibrary {
                name,
                roots,
                family,
                watch_for_changes: true,
            };
            let (_, library) =
                create_library(&state, &corpus, &permissions, author, &request)
                    .await?;
            LibraryResult::Created { library }
        }
        LibraryAction::Scan { library } => {
            require(&permissions, permissions::LIBRARIES_SCAN)?;
            let source =
                repo.scan_source(&corpus, library).await.map_err(status)?;
            let report = state
                .scan_control()
                .orchestrator()
                .scan_catalog(&source, tools(&state))
                .await
                .map_err(status)?;
            record_scan(&state, &author, library, ScanCommand::Start, None)
                .await
                .map_err(status)?;
            LibraryResult::Scanned { library, report }
        }
        LibraryAction::Create { .. } | LibraryAction::Folders { .. } => {
            return Err(StatusCode::BAD_REQUEST);
        }
        LibraryAction::People {
            library,
            username,
            after,
        } => {
            let directory =
                require(&permissions, permissions::USERS_READ).is_ok();
            repo.recipients(
                &corpus,
                library,
                username.trim(),
                after.as_deref(),
                directory,
            )
            .await
            .map_err(status)?
        }
        LibraryAction::Share {
            library,
            account_id,
            revision,
            shared,
        } => {
            if !state.config().media.catalog_rehearsal {
                return Err(StatusCode::NOT_FOUND);
            }
            let command = SetMembership {
                library,
                account_id,
                shared,
            };
            repo.set_reviewed_membership(&corpus, &command, Some(revision))
                .await
                .map_err(status)?;
            LibraryResult::Shared(command)
        }
    };
    success(&corpus, result, MAX_PAGE_BYTES)
}
