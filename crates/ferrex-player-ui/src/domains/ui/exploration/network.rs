use super::journal::{Command, Pending, RejectionWitness};
use crate::infra::services::api::ApiService;
use ferrex_core::api::types::{live_collections::*, semantic_discovery::*};
use ferrex_player_foundation::repository::RepositoryError;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Outcome {
    Operation(DiscoveryOperation),
    Created(CreatedLiveCollectionReceipt),
    Retired,
    Rejected { reason: String, status: Option<u16> },
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub message: String,
    pub status: Option<u16>,
    pub rejection: Option<RejectionWitness>,
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            status: None,
            rejection: None,
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
fn failure(error: RepositoryError, submission: bool) -> Failure {
    let status = match &error {
        RepositoryError::HttpStatus { status, .. } => Some(*status),
        _ => None,
    };
    let message = error.to_string();
    let rejection =
        (submission && matches!(status, Some(400 | 422))).then(|| {
            RejectionWitness {
                status,
                reason: message.chars().take(512).collect(),
            }
        });
    Failure {
        message,
        status,
        rejection,
    }
}

/// A rejection witness never replaces readback: an existing operation wins.
/// Ordinary 404s and unknown submissions have no witness and remain pending.
pub async fn read_pending(
    api: &Arc<dyn ApiService>,
    pending: &Pending,
    authority: &DiscoveryAuthority,
    local_rejection: Option<RejectionWitness>,
) -> Result<Outcome, Failure> {
    verify(api, authority).await?;
    let witness = pending
        .rejection
        .clone()
        .filter(|witness| matches!(witness.status, Some(400 | 422)))
        .or(local_rejection);
    match read(api, &pending.command).await {
        Ok(outcome) => Ok(outcome),
        Err(mut error) => {
            verify(api, authority).await?;
            if error.status == Some(404)
                && !matches!(pending.command, Command::Create(_))
                && let Some(witness) = witness.as_ref()
            {
                return Ok(Outcome::Rejected {
                    reason: witness.reason.clone(),
                    status: witness.status,
                });
            }
            error.rejection = witness;
            Err(error)
        }
    }
}

/// Readback never submits inference or retries a mutation. A user-requested
/// replay uses the original journal command, including its original UUID.
pub async fn read(
    api: &Arc<dyn ApiService>,
    command: &Command,
) -> Result<Outcome, Failure> {
    match command {
        Command::Create(request) => {
            read_creation(api, request.request_id).await
        }
        _ => read_operation(api, command.id()).await,
    }
}

/// Receipt retirement is a GET-only fence after server ownership/access checks.
/// It proves neither a failed Save nor a missing collection.
pub async fn read_creation(
    api: &Arc<dyn ApiService>,
    id: uuid::Uuid,
) -> Result<Outcome, Failure> {
    match api.read_live_collection_creation(id).await {
        Ok(receipt) => Ok(Outcome::Created(receipt)),
        Err(RepositoryError::HttpStatus { status: 410, .. }) => {
            Ok(Outcome::Retired)
        }
        Err(error) => Err(failure(error, false)),
    }
}

/// The server fences an authorized stored row before decoding its retired
/// contract. Only this identity-bound read phase can prove retirement.
pub async fn read_operation(
    api: &Arc<dyn ApiService>,
    id: uuid::Uuid,
) -> Result<Outcome, Failure> {
    match api.read_discovery_operation(id).await {
        Ok(operation) => Ok(Outcome::Operation(operation)),
        Err(RepositoryError::HttpStatus { status: 410, .. }) => {
            Ok(Outcome::Retired)
        }
        Err(error) => Err(failure(error, false)),
    }
}

pub async fn submit(
    api: &Arc<dyn ApiService>,
    command: Command,
) -> Result<Outcome, Failure> {
    let id = command.id();
    match command {
        Command::Create(request) => {
            return api
                .create_live_collection_from_proposal(request)
                .await
                .map(Outcome::Created)
                .map_err(|error| failure(error, false));
        }
        Command::Discover(request) => {
            api.start_discovery(request)
                .await
                .map_err(|error| failure(error, true))?;
        }
        Command::Refine(request) => {
            api.refine_discovery(request)
                .await
                .map_err(|error| failure(error, true))?;
        }
        Command::Compare(request) => {
            api.compare_discovery(request)
                .await
                .map_err(|error| failure(error, true))?;
        }
    }
    read_operation(api, id).await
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
