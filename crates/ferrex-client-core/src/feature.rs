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
