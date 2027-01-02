//! Login-scoped catalog transport. Dispatch and completion use the current
//! access lease. Hosts preserve uncertain commands for reconciliation.
mod command;
mod covers;
mod programme;
mod watch;
pub use covers::*;
pub use watch::WatchChange;
mod exchange;
mod orders;
pub use orders::RecoveredOrder;
mod subtitles;
pub use subtitles::CatalogTextFile;
pub mod story;
pub use ferrex_offline as offline;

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

pub use ferrex_client_core::{
    catalog::*, feature::FeatureGrant, references::ContentKind,
};

fn compatible(headers: &reqwest::header::HeaderMap) -> bool {
    let mut values = headers.get_all(VERSION_HEADER).iter();
    values.next().is_some_and(|v| v == VERSION) && values.next().is_none()
}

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
        let query = request
            .query
            .iter()
            .map(|pair| (pair.name.as_str(), pair.value.clone()))
            .collect::<Vec<_>>();
        let (status, headers, bytes) = self
            .client
            .native_response_with_refresh(
                &self.lineage,
                method,
                &request.path,
                &query,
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
        if status != reqwest::StatusCode::OK || !compatible(&headers) {
            return Err(HistoryError::new(
                HistoryFailure::Unsupported,
                delivery,
            ));
        }
        let answer = call
            .decode(&grant, now().unix_ms, status.as_u16(), None, &bytes)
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

/// One bounded response from the opened resource. The player never obtains
/// the account bearer, the remote URL or the lease.
pub struct CatalogSlice {
    pub bytes: Vec<u8>,
    pub length: u64,
    pub media_type: String,
}
impl std::fmt::Debug for CatalogSlice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogSlice")
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

impl CatalogConnection {
    /// Request only the versioned cover selected by the checked title.
    pub async fn cover(
        &self,
        session: &CatalogSession,
        title: &CatalogTitle,
    ) -> Result<Vec<u8>, HistoryError> {
        let grant = self.grant()?;
        let path = session
            .cover(title, &grant)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        self.read_image(path, grant).await
    }

    /// Request a versioned image attached to a checked catalog detail.
    pub async fn artwork(
        &self,
        session: &CatalogSession,
        title: &CatalogTitle,
        image: &CatalogImage,
    ) -> Result<Vec<u8>, HistoryError> {
        let grant = self.grant()?;
        let path = session
            .artwork(title, image, &grant)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        self.read_image(path, grant).await
    }

    async fn read_image(
        &self,
        path: String,
        grant: FeatureGrant,
    ) -> Result<Vec<u8>, HistoryError> {
        let invalid = || HistoryError::read(HistoryFailure::Protocol);
        let mut response = self
            .client
            .catalog_get(&self.lineage, &path)
            .await?
            .header(VERSION_HEADER, VERSION)
            .header("Accept", "image/jpeg")
            .timeout(std::time::Duration::from_secs(12))
            .send()
            .await
            .map_err(|_| HistoryError::read(HistoryFailure::Unavailable))?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(HistoryError::http(
                response.status().as_u16(),
                false,
                &[],
            ));
        }
        if !compatible(response.headers())
            || response
                .headers()
                .get("Content-Type")
                .is_none_or(|s| s != "image/jpeg")
        {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| HistoryError::read(HistoryFailure::Unavailable))?
        {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        if self.grant()? != grant || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Err(HistoryError::read(HistoryFailure::Protocol));
        }
        Ok(bytes)
    }

    /// Read a bounded interval. The 0..=0 read is also the periodic guard for
    /// a paused or fully buffered player. Never replay a credential to a redirect.
    pub async fn range(
        &self,
        plan: &OpenedCatalogItem,
        part: &str,
        first: u64,
        last: u64,
    ) -> Result<CatalogSlice, HistoryError> {
        self.read_range(plan, part, first, last, false).await
    }

    /// Warm the derived resource before starting the short playback probe.
    pub async fn warm_audio(
        &self,
        plan: &OpenedCatalogItem,
        part: &str,
    ) -> Result<(), HistoryError> {
        self.read_range(plan, part, 0, 0, true).await.map(|_| ())
    }

    async fn read_range(
        &self,
        plan: &OpenedCatalogItem,
        part: &str,
        first: u64,
        last: u64,
        warm: bool,
    ) -> Result<CatalogSlice, HistoryError> {
        use ferrex_core::api::types::catalog::LEASE_HEADER;
        let grant = self.grant()?;
        let invalid = || HistoryError::read(HistoryFailure::Protocol);
        let length = last
            .checked_sub(first)
            .filter(|n| *n < 1024 * 1024)
            .ok_or_else(invalid)?
            + 1;
        let resource = plan
            .resource(&grant, part, now().unix_ms)
            .map_err(|_| HistoryError::local(HistoryFailure::AccessDenied))?;
        let mut answer = self
            .client
            .catalog_get(&self.lineage, &resource.path)
            .await?
            .header(VERSION_HEADER, VERSION)
            .header(LEASE_HEADER, resource.lease_value)
            .header("Accept-Encoding", "identity")
            .header("Range", format!("bytes={first}-{last}"))
            .timeout(std::time::Duration::from_secs(if warm {
                50
            } else if length == 1 {
                5
            } else {
                20
            }))
            .send()
            .await
            .map_err(|_| HistoryError::read(HistoryFailure::Unavailable))?;
        if answer.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(HistoryError::http(
                answer.status().as_u16(),
                false,
                &[],
            ));
        }
        if !compatible(answer.headers()) {
            return Err(invalid());
        }
        let header = |name: &str| {
            answer
                .headers()
                .get(name)
                .and_then(|s| s.to_str().ok())
                .ok_or_else(invalid)
        };
        let media_type = header("Content-Type")?;
        let total = catalog_range(
            first,
            last,
            answer.status().as_u16(),
            VERSION,
            header("Content-Range")?,
            media_type,
            answer.content_length().ok_or_else(invalid)?,
        )
        .map_err(|_| invalid())?;
        let media_type = media_type.to_owned();
        let mut bytes = Vec::with_capacity(length as usize);
        while let Some(chunk) = answer.chunk().await.map_err(|_| invalid())? {
            if bytes.len() + chunk.len() > length as usize {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.len() != length as usize
            || self.grant()? != grant
            || now().unix_ms >= resource.expires_ms
        {
            return Err(invalid());
        }
        Ok(CatalogSlice {
            bytes,
            length: total,
            media_type,
        })
    }
}
