//! Account data moves only on a full, current login. Serialize the
//! intentionally larger import/export requests before decoding their bodies.
use super::*;
use tokio::sync::Semaphore;

static ACTIVE: Semaphore = Semaphore::const_new(1);

pub(super) async fn transfer(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<SessionScope>,
    request: Request,
) -> Result<Response, StatusCode> {
    if !catalog_features(state.config()).music {
        return Err(StatusCode::NOT_FOUND);
    }
    if session != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|v| {
            v.split(';').next().map(str::trim) != Some("application/json")
        })
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let _slot = ACTIVE
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        axum::body::to_bytes(request.into_body(), ARCHIVE_BYTES + 4096),
    )
    .await
    .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
    .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let input: ListeningTransfer =
        tokio::task::spawn_blocking(move || serde_json::from_slice(&bytes))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .map_err(|_| StatusCode::BAD_REQUEST)?;
    if input.expected != scope(&corpus) {
        return Err(StatusCode::CONFLICT);
    }
    if let ListeningAction::ListenBrainz { request } = input.action {
        drop(_slot);
        let result =
            super::listens::control(&state, &corpus, input.library, request)
                .await?;
        return success(&corpus, result, MAX_PAGE_BYTES);
    }
    let value = repository(&state)
        .listening_transfer(&corpus, input.library, input.action)
        .await
        .map_err(status)?;
    success(&corpus, value, ARCHIVE_BYTES + 4096)
}
