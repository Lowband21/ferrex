//! Canonical JSON hashing for stored plans, proposals and their revisions.
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The value could not be serialized to JSON, so it has no canonical hash.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct CanonicalHashError(#[from] pub serde_json::Error);

/// Versioned, recursive key ordering; arrays retain their semantic order.
pub fn canonical_hash<T: Serialize>(
    value: &T,
) -> Result<String, CanonicalHashError> {
    fn sorted(v: Value) -> Value {
        match v {
            Value::Object(map) => {
                let mut pairs: Vec<_> = map.into_iter().collect();
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(
                    pairs.into_iter().map(|(k, v)| (k, sorted(v))).collect(),
                )
            }
            Value::Array(rows) => {
                Value::Array(rows.into_iter().map(sorted).collect())
            }
            v => v,
        }
    }
    let bytes = serde_json::to_vec(&sorted(serde_json::to_value(value)?))?;
    let mut hash = Sha256::new();
    hash.update(b"ferrex-lab-v1\0");
    hash.update(bytes);
    Ok(format!("v1:{:x}", hash.finalize()))
}
