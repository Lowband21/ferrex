//! Input validation shared by the native feature request builders.
use serde::Serialize;
use uuid::Uuid;

/// Refusal before sending a feature request. Contains no user input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FeatureRequestError {
    /// Invalid or out-of-bounds input.
    #[error("invalid request")]
    Invalid,
    /// The requested action is not available here.
    #[error("unsupported action")]
    Unsupported,
    /// The request is for another authority or no longer matches its base.
    #[error("request context changed")]
    Stale,
}

pub(crate) fn id(raw: &str) -> Result<Uuid, FeatureRequestError> {
    Uuid::try_parse(raw)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == raw)
        .ok_or(FeatureRequestError::Invalid)
}

/// An opaque navigation identity for a device-bound login saved before
/// clients persisted a random login generation. Pass the session UUID once
/// on migration and persist the result across token and session rotation.
/// Never use this value as authorization or pass credentials to this API.
pub fn legacy_login_generation(session_id: &str) -> Option<String> {
    use sha2::{Digest, Sha256};

    let session = id(session_id).ok()?;
    let digest = Sha256::new()
        .chain_update(b"ferrex.legacy-shell-login.v1/")
        .chain_update(session.to_string().to_ascii_uppercase())
        .finalize();
    Some(Uuid::from_slice(&digest[..16]).ok()?.to_string())
}

pub(crate) fn json(
    value: &impl Serialize,
) -> Result<Vec<u8>, FeatureRequestError> {
    serde_json::to_vec(value).map_err(|_| FeatureRequestError::Invalid)
}

pub(crate) fn present(raw: &str, max: usize) -> bool {
    raw.len() <= max && !raw.trim().is_empty()
}

pub(crate) fn hash_valid(raw: &str) -> bool {
    raw.strip_prefix("v1:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Typed methods used by the feature adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureMethod {
    /// Read.
    Get,
    /// Read with a body or execute an action.
    Post,
    /// Replace.
    Put,
    /// Partial update.
    Patch,
    /// Remove.
    Delete,
}

/// One query parameter for the host to encode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureParameter {
    /// Server parameter name.
    pub name: String,
    /// Decoded value, never interpolated into a URL.
    pub value: String,
}

/// A credential-free request. Only the host chooses a route, attaches the
/// current credential, enforces the transfer limit and records evidence.
#[derive(Clone, PartialEq, Eq)]
pub struct FeatureRequest {
    /// Server operation.
    pub method: FeatureMethod,
    /// A read may be sent again under the same verified grant. A write
    /// always requires the operation's own recovery decision, including
    /// when the host successfully rotates a token.
    pub read_only: bool,
    /// Relative path starting with a slash. No origin or query.
    pub path: String,
    /// Ordered parameters.
    pub query: Vec<FeatureParameter>,
    /// Serialized request if one is required.
    pub body: Option<Vec<u8>>,
    /// Maximum response bytes, also enforced at decode.
    pub maximum_bytes: u32,
}

// Requests may contain search terms, personal data or a password.
impl std::fmt::Debug for FeatureRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeatureRequest")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl FeatureRequest {
    pub(crate) fn new(
        method: FeatureMethod,
        path: impl Into<String>,
        maximum_bytes: usize,
    ) -> Self {
        Self {
            method,
            read_only: method == FeatureMethod::Get,
            path: path.into(),
            query: Vec::new(),
            body: None,
            maximum_bytes: maximum_bytes as u32,
        }
    }

    /// Explicitly classify a read with a JSON body. Other POST requests
    /// default to single dispatch, including idempotent mutations.
    pub(crate) fn post_read(
        path: impl Into<String>,
        maximum_bytes: usize,
    ) -> Self {
        Self {
            read_only: true,
            ..Self::new(FeatureMethod::Post, path, maximum_bytes)
        }
    }

    pub(crate) fn parameter(
        mut self,
        name: &str,
        value: impl ToString,
    ) -> Self {
        self.query.push(FeatureParameter {
            name: name.to_owned(),
            value: value.to_string(),
        });
        self
    }

    pub(crate) fn with_body(
        mut self,
        value: &impl Serialize,
    ) -> Result<Self, FeatureRequestError> {
        self.body = Some(json(value)?);
        Ok(self)
    }
}

/// The content authority from a verified access snapshot. Permission checks
/// on individual library IDs take place against this same grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureGrant {
    /// Stable account UUID on this server.
    pub account_id: String,
    /// Server UUID, distinct from the route.
    pub server_id: String,
    /// Access-policy revision.
    pub policy_revision: i64,
    /// Current corpus revision.
    pub corpus_revision: i64,
    /// Libraries authorized by this grant.
    pub permitted_libraries: Vec<String>,
}

impl FeatureGrant {
    /// A malformed grant must never degrade into an unrestricted read.
    pub fn validate(&self) -> Result<(), FeatureRequestError> {
        id(&self.account_id)?;
        id(&self.server_id)?;
        if self.policy_revision <= 0
            || self.corpus_revision <= 0
            || self.permitted_libraries.len() > crate::WINDOW_MAX
        {
            return Err(FeatureRequestError::Invalid);
        }
        for library in &self.permitted_libraries {
            id(library)?;
        }
        Ok(())
    }
}
