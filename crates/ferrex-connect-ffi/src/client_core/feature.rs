//! Method, query parameters and bounded JSON bytes for native adapters.
use ferrex_client_core::feature::{
    FeatureGrant, FeatureMethod, FeatureParameter, FeatureRequest,
    FeatureRequestError,
};

#[uniffi::remote(Enum)]
pub enum FeatureMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

#[uniffi::remote(Record)]
pub struct FeatureParameter {
    pub name: String,
    pub value: String,
}

#[uniffi::remote(Record)]
pub struct FeatureRequest {
    pub method: FeatureMethod,
    pub read_only: bool,
    pub path: String,
    pub query: Vec<FeatureParameter>,
    pub body: Option<Vec<u8>>,
    pub maximum_bytes: u32,
}

#[uniffi::remote(Record)]
pub struct FeatureGrant {
    pub account_id: String,
    pub server_id: String,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub permitted_libraries: Vec<String>,
}

#[uniffi::remote(Error)]
pub enum FeatureRequestError {
    Invalid,
    Unsupported,
    Stale,
}

/// Migrate the session UUID of an older device login to a separate UI identity.
#[uniffi::export]
pub fn legacy_login_generation(session_id: String) -> Option<String> {
    ferrex_client_core::feature::legacy_login_generation(&session_id)
}
