//! Pure normalization and operation identity for private manual creation.
use crate::{
    api::types::collections::{
        CreateCollectionRequest, CreateManualCollectionOnceRequest,
    },
    error::{MediaError, Result},
};
use uuid::Uuid;

/// This narrow flow always creates a private manual collection for its caller.
/// Mutable account labels are deliberately excluded from the durable payload.
pub fn normalize_manual_collection_create(
    owner_id: Uuid,
    mut request: CreateManualCollectionOnceRequest,
) -> Result<CreateManualCollectionOnceRequest> {
    use crate::api::types::collections::*;
    if request.request_id.is_nil() || owner_id.is_nil() {
        return Err(MediaError::InvalidMedia(
            "Creation requires non-nil owner and request identities".into(),
        ));
    }
    // A queued request captured under another account must not be reassigned
    // when a shared client's credentials change before transport dispatch.
    if request
        .collection
        .owner
        .user_id
        .is_some_and(|expected| expected != owner_id)
    {
        return Err(MediaError::InvalidMedia(
            "Creation request owner does not match the authenticated account"
                .into(),
        ));
    }
    if request.collection.rule.is_some() {
        return Err(MediaError::InvalidMedia(
            "Inline manual creation cannot include a dynamic rule".into(),
        ));
    }
    let value = &mut request.collection;
    value.title = value.title.trim().to_string();
    if value.title.is_empty() || value.title.len() > 512 {
        return Err(MediaError::InvalidMedia(
            "Collection title must contain 1..=512 bytes".into(),
        ));
    }
    value.kind = CollectionKind::Manual;
    value.source = CollectionSource::Manual;
    value.owner = CollectionOwner {
        owner_type: CollectionOwnerType::User,
        user_id: Some(owner_id),
        device_id: None,
        display_name: None,
    };
    value.scope = CollectionScope::User;
    value.visibility = CollectionVisibility::Private;
    value.provenance = None;
    Ok(request)
}

/// Versioned canonical semantic payload identity. Array order remains meaningful.
pub fn manual_collection_create_payload_hash(
    request: &CreateCollectionRequest,
) -> Result<String> {
    use serde_json::Value;
    use sha2::{Digest, Sha256};
    fn sorted(value: Value) -> Value {
        match value {
            Value::Object(values) => {
                let mut values: Vec<_> = values.into_iter().collect();
                values.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(
                    values
                        .into_iter()
                        .map(|(key, value)| (key, sorted(value)))
                        .collect(),
                )
            }
            Value::Array(values) => {
                Value::Array(values.into_iter().map(sorted).collect())
            }
            other => other,
        }
    }
    let bytes = serde_json::to_vec(&sorted(serde_json::to_value(request)?))?;
    let mut hash = Sha256::new();
    hash.update(b"ferrex-manual-collection-create-v1\0");
    hash.update(bytes);
    Ok(format!("v1:{:x}", hash.finalize()))
}
