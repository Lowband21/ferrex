//! Commands on the current title share a signed-in lineage and a library
//! scope. Treat an invalid reply after dispatch as an uncertain write.
use super::*;
use ferrex_core::api::types::{
    ApiResponse,
    catalog::{
        CatalogReply, ItemId, ItemRef, LibraryId, MAX_PAGE_BYTES, Scope,
    },
};

impl CatalogConnection {
    pub(super) fn command_target(
        &self,
        grant: &FeatureGrant,
        title: &CatalogTitle,
    ) -> Result<(ItemRef, Scope), HistoryError> {
        let local = || HistoryError::local(HistoryFailure::InvalidRequest);
        if self.grant()? != *grant
            || !grant.permitted_libraries.contains(&title.target.library)
        {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let target = ItemRef {
            library: LibraryId(
                title.target.library.parse().map_err(|_| local())?,
            ),
            item: ItemId(title.target.item.parse().map_err(|_| local())?),
        };
        let expected = Scope {
            account_id: self.account,
            server_id: grant.server_id.parse().map_err(|_| local())?,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        };
        Ok((target, expected))
    }

    pub(super) async fn title_command<T: serde::de::DeserializeOwned>(
        &self,
        grant: &FeatureGrant,
        path: &str,
        expected: &Scope,
        body: &impl serde::Serialize,
        write: bool,
    ) -> Result<T, HistoryError> {
        let delivery = if write {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let bad = || HistoryError::new(HistoryFailure::Protocol, delivery);
        let body = serde_json::to_vec(body)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        if self.grant()? != *grant {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let (status, headers, bytes) = self
            .client
            .native_response_with_refresh(
                &self.lineage,
                Method::POST,
                path,
                &[],
                Some(&body),
                write,
                MAX_PAGE_BYTES,
                "application/json",
                &[(VERSION_HEADER, VERSION.to_owned())],
                false,
            )
            .await?;
        if status != reqwest::StatusCode::OK || !compatible(&headers) {
            return Err(bad());
        }
        let reply: ApiResponse<CatalogReply<T>> =
            serde_json::from_slice(&bytes).map_err(|_| bad())?;
        let reply = reply.data.ok_or_else(bad)?;
        if reply.version != VERSION
            || reply.scope != *expected
            || self
                .grant()
                .map_err(|e| HistoryError::new(e.failure, delivery))?
                != *grant
        {
            return Err(HistoryError::new(
                HistoryFailure::IdentityChanged,
                delivery,
            ));
        }
        Ok(reply.value)
    }
}
