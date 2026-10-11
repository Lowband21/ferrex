//! Bounded presentation transport, independent of canonical full Media hydration.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    extract::State,
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::types::media_cards::*, database::repositories::indices::catalog,
    domain::content_access::AuthorizedCorpus, error::MediaError,
};

pub async fn resolve_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ResolveMediaCardsRequest>,
) -> Result<Response, AppError> {
    let deadline = std::time::Duration::from_secs(MEDIA_CARDS_DEADLINE_SECONDS);
    tokio::time::timeout(deadline, async {
        catalog::validate_card_request(&request)?;
        let bytes = state
            .unit_of_work()
            .indices
            .prepare_media_cards_authorized(&corpus, request)
            .await
            .map_err(|error| match &error {
                MediaError::Database(sqlx::Error::Database(db))
                    if matches!(
                        db.code().as_deref(),
                        Some("40001" | "40P01" | "57014")
                    ) =>
                {
                    AppError::conflict("media_card_index_changed_or_timeout")
                }
                _ => AppError::from(error),
            })?;
        Ok((
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            bytes,
        )
            .into_response())
    })
    .await
    .map_err(|_| AppError::conflict("media_card_timeout"))?
}
