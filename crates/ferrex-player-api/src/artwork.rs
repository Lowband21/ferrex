//! Artwork commands cannot alter collection membership or channel programming.
use crate::{
    ApiClient,
    api_client::NativeLineage,
    history::{Delivery, HistoryError, HistoryFailure},
};
pub use ferrex_core::api::types::artwork::*;
use ferrex_core::api::{
    routes::v1, types::native_capabilities::NativeCapabilities,
};
use reqwest::Method;
use uuid::Uuid;

#[derive(Clone)]
pub struct ArtworkSession {
    client: ApiClient,
    lineage: NativeLineage,
    source_metadata_version: Option<u32>,
}
impl std::fmt::Debug for ArtworkSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArtworkSession")
    }
}
impl ApiClient {
    pub fn artwork_session(
        &self,
    ) -> impl std::future::Future<Output = Result<ArtworkSession, HistoryError>>
    + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            let lineage = lineage?;
            let caps: NativeCapabilities = client
                .native_request(
                    &lineage,
                    Method::GET,
                    v1::native::CAPABILITIES,
                    &[],
                    None,
                    false,
                )
                .await?;
            if caps.schema_version != 1
                || !caps
                    .artwork
                    .as_ref()
                    .is_some_and(|a| a.version == ARTWORK_VERSION)
            {
                return Err(HistoryError::read(HistoryFailure::Unsupported));
            }
            Ok(ArtworkSession {
                client,
                lineage,
                source_metadata_version: caps
                    .artwork
                    .and_then(|a| a.source_metadata_version),
            })
        }
    }
}
impl ArtworkSession {
    pub fn source_metadata_version(&self) -> Option<u32> {
        self.source_metadata_version
    }
    pub fn current(&self) -> bool {
        self.client
            .check_native_lineage(&self.lineage, Delivery::ReadOnly)
            .is_ok()
    }
    pub async fn read(
        &self,
        kind: ArtworkEntity,
        id: Uuid,
    ) -> Result<ArtworkPresentation, HistoryError> {
        self.client
            .native_request(
                &self.lineage,
                Method::GET,
                &entity_path(kind, id),
                &[],
                None,
                false,
            )
            .await
    }
    pub async fn save(
        &self,
        kind: ArtworkEntity,
        id: Uuid,
        request: &UpdateArtworkRequest,
    ) -> Result<ArtworkPresentation, HistoryError> {
        let body = serde_json::to_vec(request)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        self.client
            .native_request(
                &self.lineage,
                Method::PUT,
                &entity_path(kind, id),
                &[],
                Some(&body),
                true,
            )
            .await
    }
    pub async fn upload(
        &self,
        id: Uuid,
        bytes: &[u8],
    ) -> Result<ArtworkUpload, HistoryError> {
        if bytes.is_empty() || bytes.len() > ARTWORK_MAX_UPLOAD_BYTES {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        self.client
            .native_request_body(
                &self.lineage,
                Method::POST,
                &format!("/api/v1/artwork/uploads/{id}"),
                &[],
                Some(bytes),
                true,
                65536,
                "application/octet-stream",
            )
            .await
    }
    pub async fn cancel(&self, id: Uuid) -> Result<(), HistoryError> {
        // ApiResponse<()> encodes data:null; decode as Value to retain the existing envelope rules.
        self.client
            .native_request::<serde_json::Value>(
                &self.lineage,
                Method::DELETE,
                &format!("/api/v1/artwork/uploads/{id}"),
                &[],
                None,
                true,
            )
            .await
            .map(|_| ())
    }
}
fn entity_path(kind: ArtworkEntity, id: Uuid) -> String {
    format!(
        "/api/v1/artwork/{}/{id}",
        match kind {
            ArtworkEntity::Channel => "channel",
            ArtworkEntity::Collection => "collection",
        }
    )
}
