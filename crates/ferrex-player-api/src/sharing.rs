//! The sharing picker and its writes stay on the login that opened them.
use crate::{
    ApiClient,
    api_client::NativeLineage,
    history::{Delivery, HistoryError, HistoryFailure},
};
use ferrex_core::api::routes::v1::sharing;
pub use ferrex_core::api::types::sharing::*;
use reqwest::Method;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharingTarget {
    Collection(Uuid),
    Channel(Uuid),
    Playlist(Uuid, Uuid, u64),
}
impl SharingTarget {
    fn path(self) -> String {
        match self {
            Self::Collection(id) => {
                sharing::COLLECTION.replace("{collection_id}", &id.to_string())
            }
            Self::Playlist(library, id, _) => sharing::PLAYLIST
                .replace("{library}", &library.to_string())
                .replace("{id}", &id.to_string()),
            Self::Channel(id) => {
                sharing::CHANNEL.replace("{id}", &id.to_string())
            }
        }
    }
}

#[derive(Clone)]
pub struct SharingSession {
    client: ApiClient,
    lineage: NativeLineage,
}
impl std::fmt::Debug for SharingSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharingSession")
    }
}

impl ApiClient {
    pub fn sharing_session(&self) -> Result<SharingSession, HistoryError> {
        Ok(SharingSession {
            client: self.clone(),
            lineage: self.capture_native_lineage()?,
        })
    }
}

impl SharingSession {
    pub fn current(&self) -> bool {
        self.client
            .check_native_lineage(&self.lineage, Delivery::ReadOnly)
            .is_ok()
    }
    pub async fn read(
        &self,
        target: SharingTarget,
    ) -> Result<SharingSettings, HistoryError> {
        self.client
            .native_request(
                &self.lineage,
                Method::GET,
                &target.path(),
                &[],
                None,
                false,
            )
            .await
    }
    pub async fn users(&self) -> Result<Vec<SharingUser>, HistoryError> {
        self.client
            .native_request(
                &self.lineage,
                Method::GET,
                sharing::USERS,
                &[],
                None,
                false,
            )
            .await
    }
    pub async fn save(
        &self,
        target: SharingTarget,
        request: &SetVisibilityRequest,
    ) -> Result<SharingSettings, HistoryError> {
        let body = serde_json::to_vec(request)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        self.client
            .native_request(
                &self.lineage,
                Method::PUT,
                &target.path(),
                &[],
                Some(&body),
                true,
            )
            .await
    }
}
