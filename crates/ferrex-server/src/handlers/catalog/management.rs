//! The owner surface is separate from viewing, including for a PIN login.
//! Every result acknowledges the submitted scope. In particular creation
//! never issues a grant for the new library. The client has to verify again.
use super::*;
use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;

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
    let create = scan
        && state.config().media.root.is_some()
        && require(permissions, permissions::LIBRARIES_CREATE).is_ok();
    let owned = repository(state)
        .owned_libraries(corpus)
        .await
        .map_err(status)?;
    Ok(LibraryControls {
        create,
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
    let result = match request.action {
        LibraryAction::Folders { parent, after } => {
            require(&permissions, permissions::LIBRARIES_CREATE)?;
            require(&permissions, permissions::LIBRARIES_SCAN)?;
            let base = state
                .config()
                .media
                .root
                .as_deref()
                .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
            repo.source_folders(base, &parent, after.as_deref())
                .await
                .map_err(status)?
        }
        LibraryAction::Create { name, roots } => {
            let request = RegisterLibrary {
                name,
                roots,
                family: LibraryFamily::PersonalVideos,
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
            if source.family != LibraryFamily::PersonalVideos {
                return Err(StatusCode::NOT_FOUND);
            }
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
