use axum::{Extension, Json};
use ferrex_core::{
    api::{ApiResponse, types::native_capabilities::*},
    domain::content_access::AuthorizedCorpus,
};
pub async fn get(
    Extension(c): Extension<AuthorizedCorpus>,
) -> Json<ApiResponse<NativeCapabilities>> {
    Json(ApiResponse::success(NativeCapabilities {
        schema_version: 1,
        server_id: c.server_id(),
        home: Some(NativeServiceVersion { version: 1 }),
        history: Some(HistoryCapability {
            version: 1,
            import_version: 1,
        }),
        discovery_progress: None,
    }))
}
