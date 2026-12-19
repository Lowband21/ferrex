//! Login-scoped catalog transport. Dispatch and completion use the current
//! access lease. Hosts preserve uncertain commands for reconciliation.
use crate::{
    ApiClient,
    api_client::NativeLineage,
    content_access::now,
    history::{Delivery, HistoryError, HistoryFailure},
};
use ferrex_client_core::feature::FeatureMethod;
use ferrex_core::api::{
    routes::v1::catalog as route,
    types::catalog::{VERSION, VERSION_HEADER},
};
use reqwest::Method;
use uuid::Uuid;

pub use ferrex_client_core::{catalog::*, feature::FeatureGrant};

#[derive(Clone)]
pub struct CatalogConnection {
    client: ApiClient,
    lineage: NativeLineage,
    account: Uuid,
}
impl std::fmt::Debug for CatalogConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogConnection").finish_non_exhaustive()
    }
}
impl ApiClient {
    pub fn catalog_connection(
        &self,
        account: Uuid,
    ) -> Result<CatalogConnection, HistoryError> {
        let connection = CatalogConnection {
            client: self.clone(),
            lineage: self.capture_personal_lineage()?,
            account,
        };
        connection.grant()?;
        Ok(connection)
    }
}
impl CatalogConnection {
    pub fn grant(&self) -> Result<FeatureGrant, HistoryError> {
        let receipt = self
            .client
            .native_content_access(&self.lineage, self.account)?;
        let grant = FeatureGrant {
            account_id: receipt.account_id.to_string(),
            server_id: receipt.server_id.to_string(),
            policy_revision: receipt.policy_revision,
            corpus_revision: receipt.corpus_revision,
            permitted_libraries: receipt
                .permitted_library_ids
                .iter()
                .map(|v| v.0.to_string())
                .collect(),
        };
        grant
            .validate()
            .map_err(|_| HistoryError::local(HistoryFailure::Protocol))?;
        Ok(grant)
    }
    pub async fn directory(&self) -> Result<CatalogSession, HistoryError> {
        let request = CatalogCall::directory(&self.grant()?)
            .map_err(|_| HistoryError::local(HistoryFailure::Protocol))?;
        match self.exchange(&request).await?.data {
            CatalogData::Directory(session) => Ok(session),
            _ => Err(HistoryError::read(HistoryFailure::Protocol)),
        }
    }
    pub async fn exchange(
        &self,
        call: &CatalogCall,
    ) -> Result<CatalogAnswer, HistoryError> {
        let request = call.request(&self.grant()?).map_err(|_| {
            HistoryError::local(HistoryFailure::IdentityChanged)
        })?;
        let method = match request.method {
            FeatureMethod::Get => Method::GET,
            FeatureMethod::Post => Method::POST,
            _ => {
                return Err(HistoryError::local(
                    HistoryFailure::InvalidRequest,
                ));
            }
        };
        let delivery = if request.read_only {
            Delivery::ReadOnly
        } else {
            Delivery::Uncertain
        };
        let bytes = self
            .client
            .native_request_bytes_with_refresh(
                &self.lineage,
                method,
                &request.path,
                &[],
                request.body.as_deref(),
                !request.read_only,
                request.maximum_bytes as usize,
                "application/json",
                &[(VERSION_HEADER, VERSION.to_owned())],
                false,
            )
            .await
            .map_err(|mut e| {
                if e.status == Some(426)
                    || (e.status == Some(404)
                        && request.path == route::LIBRARIES)
                {
                    e.failure = HistoryFailure::Unsupported;
                    if !request.read_only {
                        e.delivery = Delivery::Rejected;
                    }
                }
                e
            })?;
        let grant = self
            .grant()
            .map_err(|e| HistoryError::new(e.failure, delivery))?;
        let answer = call
            .decode(&grant, now().unix_ms, 200, None, &bytes)
            .map_err(|e| {
                let reason = if matches!(
                    e,
                    ferrex_client_core::ResponseError::Conflict { .. }
                ) {
                    HistoryFailure::IdentityChanged
                } else {
                    HistoryFailure::Protocol
                };
                HistoryError::new(reason, delivery)
            })?;
        if self
            .grant()
            .map_err(|e| HistoryError::new(e.failure, delivery))?
            != grant
        {
            return Err(HistoryError::new(
                HistoryFailure::IdentityChanged,
                delivery,
            ));
        }
        Ok(answer)
    }
}
