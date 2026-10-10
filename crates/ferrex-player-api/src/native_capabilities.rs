//! Verified, login-scoped native service negotiation. No UI binding or upload.
use crate::{
    ApiClient,
    api_client::NativeLineage,
    history::{Delivery, HistoryError, HistoryFailure, HistorySession},
};
use ferrex_core::{
    api::{routes::v1, types::native_capabilities::NativeCapabilities},
    domain::content_access::ContentAccessSnapshot,
};
use reqwest::Method;
use uuid::Uuid;

/// An origin, server and account verified using one captured login lineage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryScope {
    pub origin: String,
    pub server_id: Uuid,
    pub account_id: Uuid,
}

impl ApiClient {
    /// Capture synchronously, before the returned future can be queued. Labels
    /// are expectations, not authority: both server and account are read back.
    pub fn history_session(
        &self,
        account_id: Uuid,
        server_id: Uuid,
    ) -> impl std::future::Future<Output = Result<HistorySession, HistoryError>>
    + Send
    + 'static {
        let lineage = self.capture_native_lineage();
        let client = self.clone();
        async move {
            let lineage = lineage?;
            if account_id.is_nil() || server_id.is_nil() {
                return Err(HistoryError::local(
                    HistoryFailure::InvalidRequest,
                ));
            }
            let capabilities: NativeCapabilities = client
                .native_request(
                    &lineage,
                    Method::GET,
                    v1::native::CAPABILITIES,
                    &[],
                    None,
                    false,
                )
                .await
                .map_err(|mut e| {
                    if matches!(e.status, Some(404 | 405 | 501)) {
                        e.failure = HistoryFailure::Unsupported;
                    }
                    e
                })?;
            if capabilities.schema_version != 1 {
                return Err(HistoryError::read(HistoryFailure::Unsupported));
            }
            if capabilities.server_id != server_id {
                return Err(HistoryError::read(
                    HistoryFailure::IdentityChanged,
                ));
            }
            let Some(history) = capabilities.history.filter(|h| h.version == 1)
            else {
                return Err(HistoryError::read(HistoryFailure::Unsupported));
            };
            let identity: ContentAccessSnapshot = client
                .native_request(
                    &lineage,
                    Method::GET,
                    "/api/v1/users/me/content-access",
                    &[],
                    None,
                    false,
                )
                .await?;
            if identity.account_id != account_id
                || identity.server_id != server_id
                || !identity.is_current_at(chrono::Utc::now())
            {
                return Err(HistoryError::read(
                    HistoryFailure::IdentityChanged,
                ));
            }
            client.check_native_lineage(&lineage, Delivery::ReadOnly)?;
            Ok(HistorySession {
                scope: HistoryScope {
                    origin: client.base_url().to_owned(),
                    server_id,
                    account_id,
                },
                import_supported: history.import_version == 1,
                client,
                lineage,
            })
        }
    }
}

// Keep credentials and transport identity opaque to clients and persistence.
pub(crate) fn same_lineage(a: &NativeLineage, b: &NativeLineage) -> bool {
    a.same(b)
}
