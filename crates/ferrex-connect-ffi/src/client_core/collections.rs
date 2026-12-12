//! Collection authoring handoff to the host's recoverable operation store.
use ferrex_client_core::{
    ResponseError,
    collections::write::{
        CollectionWrite, CollectionWriteDispatch, CollectionWriteResult,
        CollectionWriteState,
    },
    feature::FeatureRequestError,
};

#[uniffi::remote(Error)]
pub enum FeatureRequestError {
    Invalid,
    Unsupported,
    Stale,
}

/// Exact command fields for storage, with no credential or origin.
#[uniffi::remote(Record)]
pub struct CollectionWrite {
    pub kind: String,
    pub operation: String,
    pub collection: Option<String>,
    pub body: Vec<u8>,
}

#[uniffi::remote(Record)]
pub struct CollectionWriteDispatch {
    pub method: String,
    pub path: String,
    pub receipt_path: String,
    pub outcome_path: String,
    pub resolve_path: String,
    pub resolve_body: Vec<u8>,
    pub payload_hash: String,
}

#[uniffi::remote(Enum)]
pub enum CollectionWriteState {
    Committed,
    Rejected,
    Unresolved,
}

#[uniffi::remote(Record)]
pub struct CollectionWriteResult {
    pub state: CollectionWriteState,
    pub collection_id: Option<String>,
    pub result_revision: Option<u64>,
    pub available: bool,
}

/// Validate a retained command. Post the resolve body only when the server
/// advertises terminal_operation_resolution_v1.
#[uniffi::export]
pub fn collection_write_plan(
    command: CollectionWrite,
    server_id: String,
) -> Result<CollectionWriteDispatch, FeatureRequestError> {
    command.plan(&server_id)
}

/// Outcome is true for the outcome and explicit resolve routes only.
#[uniffi::export]
pub fn decode_collection_write(
    command: CollectionWrite,
    account_id: String,
    server_id: String,
    outcome: bool,
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
) -> Result<CollectionWriteResult, ResponseError> {
    command.decode(
        &account_id,
        &server_id,
        outcome,
        status,
        retry_after.as_deref(),
        &body,
    )
}
