//! Bounded presentation transport, independent of canonical full Media hydration.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    extract::State,
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::{ApiResponse, types::media_cards::*},
    database::repositories::indices::catalog,
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};

pub async fn resolve_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ResolveMediaCardsRequest>,
) -> Result<Response, AppError> {
    let started = std::time::Instant::now();
    let deadline = std::time::Duration::from_secs(MEDIA_CARDS_DEADLINE_SECONDS);
    tokio::time::timeout(deadline, async {
        catalog::validate_card_request(&request)?;
        let response = state
            .unit_of_work()
            .indices
            .resolve_media_cards_authorized(&corpus, request)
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
        let stamp = response.stamp.clone();
        let mut writer = CardEnvelopeWriter {
            bytes: Vec::new(),
            too_large: false,
        };
        let serialized =
            serde_json::to_writer(&mut writer, &ApiResponse::success(response));
        if writer.too_large {
            return Err(AppError::bad_request(
                "media_card_response_too_large; request fewer identities",
            ));
        }
        serialized
            .map_err(|_| AppError::internal("media_card_serialization"))?;
        if started.elapsed() >= deadline {
            return Err(AppError::conflict("media_card_timeout"));
        }
        // Recheck after encoding, immediately before disclosure. This verifies
        // current authority and catalog/watch sequences, not just grants.
        if !state
            .unit_of_work()
            .indices
            .media_card_stamp_is_current(&corpus, &stamp)
            .await?
        {
            return Err(AppError::conflict("media_card_index_changed"));
        }
        if started.elapsed() >= deadline {
            return Err(AppError::conflict("media_card_timeout"));
        }
        Ok((
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            writer.bytes,
        )
            .into_response())
    })
    .await
    .map_err(|_| AppError::conflict("media_card_timeout"))?
}

/// Bound serialization allocation as well as the encoded response size.
struct CardEnvelopeWriter {
    bytes: Vec<u8>,
    too_large: bool,
}
impl std::io::Write for CardEnvelopeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len()
            > MEDIA_CARDS_MAX_RESPONSE_BYTES.saturating_sub(self.bytes.len())
        {
            self.too_large = true;
            return Err(std::io::Error::other("media card envelope limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
