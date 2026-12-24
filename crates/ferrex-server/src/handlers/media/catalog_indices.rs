//! Protected lightweight Browse indices and bounded typed-reference hydration.
use crate::infra::{app_state::AppState, errors::AppError};
use axum::{
    Extension, Json,
    extract::State,
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::{
        ApiResponse,
        types::{catalog_indices::*, media_references::*},
    },
    database::repositories::indices::catalog,
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};
use std::collections::HashSet;

fn authority(corpus: &AuthorizedCorpus) -> MediaReferenceAuthority {
    MediaReferenceAuthority {
        account_id: corpus.account_id(),
        server_id: corpus.server_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
    }
}
async fn current(
    state: &AppState,
    corpus: &AuthorizedCorpus,
) -> Result<(), AppError> {
    let fresh = state
        .unit_of_work()
        .content_access
        .resolve_corpus(corpus.account_id())
        .await?;
    if authority(&fresh) != authority(corpus)
        || fresh.library_ids() != corpus.library_ids()
    {
        return Err(AppError::conflict("catalog_authority_changed"));
    }
    Ok(())
}
pub async fn capabilities_handler()
-> Json<ApiResponse<CatalogIndicesCapabilities>> {
    Json(ApiResponse::success(catalog::capabilities()))
}
pub async fn all_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    headers: axum::http::HeaderMap,
    Json(request): Json<AllLibraryIndicesRequest>,
) -> Result<Response, AppError> {
    let first_cards = headers
        .get(FIRST_CARDS_V1)
        .and_then(|v| v.to_str().ok())
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or_default();
    tokio::time::timeout(std::time::Duration::from_secs(6), async {
        let bytes = state
            .unit_of_work()
            .indices
            .prepare_browse_page_authorized(&corpus, request, first_cards)
            .await
            .map_err(|error| match &error {
                MediaError::Database(sqlx::Error::Database(db))
                    if matches!(
                        db.code().as_deref(),
                        Some("40001" | "40P01" | "57014")
                    ) =>
                {
                    AppError::conflict("catalog_index_changed_or_timeout")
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
    .map_err(|_| AppError::conflict("catalog_index_timeout"))?
}

pub async fn resolve_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ResolveMediaReferencesRequest>,
) -> Result<Response, AppError> {
    if request.schema_version != MEDIA_REFERENCES_VERSION {
        return Err(AppError::conflict("media_references_upgrade_required"));
    }
    if request.request_id.is_nil()
        || request.media_ids.is_empty()
        || request.media_ids.len() > MEDIA_REFERENCES_LIMIT
        || request.media_ids.iter().any(|id| id.as_uuid().is_nil())
        || request.media_ids.iter().collect::<HashSet<_>>().len()
            != request.media_ids.len()
    {
        return Err(AppError::bad_request("invalid_media_reference_request"));
    }
    let started = std::time::Instant::now();
    let authority = authority(&corpus);
    if request.expected.as_ref().is_some_and(|v| *v != authority) {
        return Err(AppError::conflict("catalog_authority_changed"));
    }
    let items =
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut items = Vec::with_capacity(request.media_ids.len());
            for media_id in request.media_ids {
                let found = state
                    .unit_of_work()
                    .media_refs
                    .get_media_reference_authorized(&corpus, &media_id)
                    .await?;
                items.push(ResolvedMediaReference {
                    media_id,
                    library_id: found.as_ref().map(|(id, _)| *id),
                    reference: found.map(|(_, media)| media),
                });
            }
            Ok::<_, MediaError>(items)
        })
        .await
        .map_err(|_| AppError::conflict("media_reference_timeout"))??;
    current(&state, &corpus).await?;
    let response = ApiResponse::success(ResolveMediaReferencesResponse {
        schema_version: 1,
        request_id: request.request_id,
        authority,
        items,
    });
    let bytes = serde_json::to_vec(&response)
        .map_err(|_| AppError::internal("media_reference_serialization"))?;
    if bytes.len() > MEDIA_REFERENCES_MAX_RESPONSE_BYTES {
        return Err(AppError::bad_request(
            "media_reference_response_too_large; request fewer identities",
        ));
    }
    if started.elapsed() >= std::time::Duration::from_secs(5) {
        return Err(AppError::conflict("media_reference_timeout"));
    }
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_client_core::catalog_index::CatalogIndexCapabilities;

    /// The native clients read this answer with ferrex-client-core, which
    /// drops a sort or filter mode it does not know. Nothing this server
    /// prepares may be dropped, both reads must be offered, and client-core's
    /// corpus answer for this server (`catalog_index_capabilities/current.json`,
    /// which its drift test pins and the iOS test bundle embeds) must be this
    /// handler's answer. The test gate leaves ferrex-server out, so this runs
    /// by hand: `cargo test -p ferrex-server --lib client_core`.
    #[tokio::test]
    async fn client_core_offers_every_sort_and_filter_this_server_prepares() {
        let Json(answer) = capabilities_handler().await;
        let prepared = answer.data.as_ref().expect("capabilities");
        let body = serde_json::to_vec(&answer).expect("capabilities serialise");
        let offered = CatalogIndexCapabilities::decode(200, None, &body)
            .expect("client-core reads the capabilities");
        assert!(offered.library_reads && offered.all_library_reads);
        assert_eq!(offered.sorts.len(), prepared.supported_sorts.len());
        assert_eq!(
            offered.filter_modes.len(),
            prepared.supported_filter_modes.len()
        );
        assert_eq!(offered.max_members as usize, prepared.max_members);
        let fixture = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ferrex-client-core/fixtures/catalog_index_capabilities/current.json"
        ))
        .expect("client-core's corpus answer");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&fixture)
                .expect("the corpus answer is JSON"),
            serde_json::to_value(&answer).expect("capabilities serialise"),
        );
    }
}
