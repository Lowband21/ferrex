use super::journal::Command;
use crate::infra::services::api::ApiService;
use ferrex_core::api::types::{live_collections::*, semantic_discovery::*};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Outcome {
    Operation(DiscoveryOperation),
    Created(CreatedLiveCollectionReceipt),
}

/// Readback never submits inference or retries a mutation. A user-requested
/// replay uses the original journal command, including its original UUID.
pub async fn read(
    api: &Arc<dyn ApiService>,
    command: &Command,
) -> Result<Outcome, String> {
    match command {
        Command::Create(request) => api
            .read_live_collection_creation(request.request_id)
            .await
            .map(Outcome::Created),
        _ => api
            .read_discovery_operation(command.id())
            .await
            .map(Outcome::Operation),
    }
    .map_err(|error| error.to_string())
}

pub async fn submit(
    api: &Arc<dyn ApiService>,
    command: Command,
) -> Result<Outcome, String> {
    let id = command.id();
    match command {
        Command::Create(request) => {
            return api
                .create_live_collection_from_proposal(request)
                .await
                .map(Outcome::Created)
                .map_err(|error| error.to_string());
        }
        Command::Discover(request) => {
            api.start_discovery(request)
                .await
                .map_err(|error| error.to_string())?;
        }
        Command::Refine(request) => {
            api.refine_discovery(request)
                .await
                .map_err(|error| error.to_string())?;
        }
        Command::Compare(request) => {
            api.compare_discovery(request)
                .await
                .map_err(|error| error.to_string())?;
        }
    }
    api.read_discovery_operation(id)
        .await
        .map(Outcome::Operation)
        .map_err(|error| error.to_string())
}

pub fn validate_operation(
    operation: &DiscoveryOperation,
    authority: &DiscoveryAuthority,
) -> Result<(), String> {
    if operation.authority != *authority {
        return Err(
            "Library access changed. Reconnect before continuing.".into()
        );
    }
    if let Some(proposal) = &operation.record.proposal {
        if proposal.owner_id != authority.owner_id
            || proposal.server_id != authority.server_id
            || proposal.policy_revision != authority.policy_revision
            || proposal.corpus_revision != authority.corpus_revision
            || proposal.id != operation.record.proposal_id
            || proposal.run_id != operation.record.run_id
        {
            return Err(
                "These results no longer match the current library access."
                    .into(),
            );
        }
    }
    Ok(())
}

/// Fresh verification is required before restoration or a pending mutation.
pub async fn verify(
    api: &Arc<dyn ApiService>,
    authority: &DiscoveryAuthority,
) -> Result<(), String> {
    let snapshot = api
        .fetch_content_access_snapshot()
        .await
        .map_err(|_| "Reconnect to verify library access.".to_owned())?;
    if !snapshot.is_current_at(chrono::Utc::now())
        || snapshot.account_id != authority.owner_id
        || snapshot.server_id != authority.server_id
        || snapshot.policy_revision != authority.policy_revision
        || snapshot.corpus_revision != authority.corpus_revision
    {
        return Err(
            "Library access changed. Reconnect before continuing.".into()
        );
    }
    Ok(())
}
