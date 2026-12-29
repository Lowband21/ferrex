//! Explicit, full-session import/export separate from the live playback
//! request sizes. The desktop holds the file, all devices use the result.
use super::*;
use ferrex_core::api::types::{
    ApiResponse,
    catalog::{
        ARCHIVE_BYTES, CatalogReply, LibraryId, ListeningAction,
        ListeningResult, ListeningTransfer, Scope,
    },
};

impl CatalogConnection {
    pub async fn listening_transfer(
        &self,
        library: &str,
        action: ListeningAction,
    ) -> Result<ListeningResult, HistoryError> {
        let local = || HistoryError::local(HistoryFailure::InvalidRequest);
        let grant = self.grant()?;
        if !grant.permitted_libraries.iter().any(|v| v == library) {
            return Err(local());
        }
        let expected = Scope {
            account_id: self.account,
            server_id: grant.server_id.parse().map_err(|_| local())?,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        };
        let mutation = matches!(
            action,
            ListeningAction::Import { .. } | ListeningAction::Undo { .. }
        );
        let delivery = if mutation {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let body = serde_json::to_vec(&ListeningTransfer {
            library: LibraryId(library.parse().map_err(|_| local())?),
            expected: expected.clone(),
            action,
        })
        .map_err(|_| local())?;
        if body.len() > ARCHIVE_BYTES + 4096 || self.grant()? != grant {
            return Err(local());
        }
        let (status, headers, bytes) = self
            .client
            .native_response_with_refresh(
                &self.lineage,
                Method::POST,
                route::LISTENING_TRANSFER,
                &[],
                Some(&body),
                mutation,
                ARCHIVE_BYTES + 4096,
                "application/json",
                &[(VERSION_HEADER, VERSION.to_owned())],
                false,
            )
            .await?;
        let invalid = || HistoryError::new(HistoryFailure::Protocol, delivery);
        if status != reqwest::StatusCode::OK || !compatible(&headers) {
            return Err(invalid());
        }
        let reply: ApiResponse<CatalogReply<ListeningResult>> =
            serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let checked = reply.data.ok_or_else(invalid)?;
        if checked.version != VERSION
            || checked.scope != expected
            || self.grant()? != grant
        {
            return Err(HistoryError::new(
                HistoryFailure::IdentityChanged,
                delivery,
            ));
        }
        Ok(checked.value)
    }
}
