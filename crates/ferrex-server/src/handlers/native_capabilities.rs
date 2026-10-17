use axum::{Extension, Json};
use ferrex_core::{
    api::{ApiResponse, types::native_capabilities::*},
    domain::content_access::AuthorizedCorpus,
};
pub async fn get(
    Extension(c): Extension<AuthorizedCorpus>,
) -> Json<ApiResponse<NativeCapabilities>> {
    Json(ApiResponse::success(NativeCapabilities {
        artwork: Some(NativeServiceVersion {
            version: ferrex_core::api::types::artwork::ARTWORK_VERSION,
        }),
        schema_version: 1,
        server_id: c.server_id(),
        home: Some(HomeServiceCapabilities {
            version: 1,
            row_sources: Some(ferrex_core::domain::home::source_support(true)),
        }),
        history: Some(HistoryCapability {
            version: 1,
            import_version: 1,
        }),
        discovery_progress: None,
    }))
}
