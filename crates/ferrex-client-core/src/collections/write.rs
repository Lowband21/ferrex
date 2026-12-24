//! The recoverable v1 authoring protocol. Validate even a retained operation
//! before deriving any paths, and correlate both direct and recovered answers
//! to the server's hash of the *typed* request.
use crate::{
    feature::{FeatureRequestError as Error, hash_valid, id, json, present},
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::{
        routes::v1::collections as paths,
        types::{
            collection_authoring::{
                BROWSE_MEMBER_LIMIT, COLLECTION_AUTHORING_VERSION as VERSION,
                COLLECTION_EDIT_LIMIT,
                CollectionAuthoringOperationOutcome as Outcome,
                CollectionAuthoringOperationResult, CollectionAuthoringReceipt,
                CollectionEdit, CollectionEditVersion,
                CreateBrowseCollectionRequest, LiveOrderIntent,
                OriginalCollectionAuthoringOperation as Original,
                ResolveCollectionAuthoringOperationRequest,
                SaveCollectionEditsRequest, UpdateBrowseCollectionRequest,
            },
            collections::CollectionId,
        },
    },
    canonical::canonical_hash,
};
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use uuid::Uuid;

const MAX_BYTES: usize = 1024 * 1024;

/// Persist these four fields together under the host's authenticated binding.
/// Never recreate the request from UI state during recovery.
#[derive(Clone, PartialEq, Eq)]
pub struct CollectionWrite {
    /// create_browse, update_browse, save_edits, or create_from_proposal.
    pub kind: String,
    /// Host-supplied non-nil operation UUID.
    pub operation: String,
    /// Absent only when creating a collection.
    pub collection: Option<String>,
    /// Exact UTF-8 JSON, including observations and the operation ID.
    pub body: Vec<u8>,
}

impl std::fmt::Debug for CollectionWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectionWrite").finish_non_exhaustive()
    }
}

/// Relative routes and correlation data for a validated command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionWriteDispatch {
    /// POST or PUT. Submit the retained bytes unchanged.
    pub method: String,
    /// Submission route.
    pub path: String,
    /// GET a receipt.
    pub receipt_path: String,
    /// GET a terminal result or snapshot absence.
    pub outcome_path: String,
    /// POST only after negotiating terminal_operation_resolution_v1.
    pub resolve_path: String,
    /// Explicit resolution carries the original body as a JSON string.
    pub resolve_body: Vec<u8>,
    /// Canonical hash as computed in the collection repository.
    pub payload_hash: String,
}

/// Only a committed or rejected result may settle an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionWriteState {
    /// The server has a matching receipt.
    Committed,
    /// A matched terminal rejection, never inferred from an HTTP status.
    Rejected,
    /// No outcome observed yet.
    Unresolved,
}

/// A correlated server answer, with no user input or error prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionWriteResult {
    /// The operation's disposition.
    pub state: CollectionWriteState,
    /// The collection in the receipt, if committed.
    pub collection_id: Option<String>,
    /// Revision committed by this operation.
    pub result_revision: Option<u64>,
    /// A replayed commit may no longer be visible.
    pub available: bool,
}

struct Checked {
    operation: Uuid,
    collection: Option<CollectionId>,
    revision: Option<u64>,
    edits: usize,
    hash: String,
    method: &'static str,
    path: String,
    original: Original,
}

fn parse<T: DeserializeOwned>(body: &str) -> Result<T, Error> {
    serde_json::from_str(body).map_err(|_| Error::Invalid)
}

fn validate_edits(request: &SaveCollectionEditsRequest) -> Result<(), Error> {
    let observation = &request.expected_observation;
    let (revision, version) = match request.expected {
        CollectionEditVersion::Manual {
            definition_revision,
        } => (definition_revision, None),
        CollectionEditVersion::Live {
            definition_revision,
            version,
        } => (definition_revision, Some(version)),
    };
    if revision != observation.definition_revision
        || version != observation.live_version
        || !hash_valid(&observation.ordered_membership_hash)
        || observation.member_count > BROWSE_MEMBER_LIMIT
        || request.edits.len() > COLLECTION_EDIT_LIMIT
        || request
            .order
            .as_ref()
            .is_some_and(|v| v.len() > BROWSE_MEMBER_LIMIT)
        || request.live_order_intent.as_ref().is_some_and(
            |LiveOrderIntent::SurvivorsThenAppendV1 { keys }| {
                request.order.is_some()
                    || version.is_none()
                    || keys.len() > BROWSE_MEMBER_LIMIT
            },
        )
    {
        return Err(Error::Invalid);
    }
    let mut clients = HashSet::new();
    for edit in &request.edits {
        let valid = match edit {
            CollectionEdit::Add {
                client_key,
                media_id,
                title_override,
            } => {
                present(client_key, 128)
                    && clients.insert(client_key)
                    && !media_id.as_uuid().is_nil()
                    && title_override.as_ref().is_none_or(|s| present(s, 1000))
            }
            CollectionEdit::Remove { item_key } => {
                present(item_key.as_str(), 256)
            }
            CollectionEdit::ClearOverlay { media_id } => {
                version.is_some() && !media_id.as_uuid().is_nil()
            }
        };
        if !valid {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

impl CollectionWrite {
    fn check(&self, server: Uuid) -> Result<Checked, Error> {
        if self.body.len() > MAX_BYTES {
            return Err(Error::Invalid);
        }
        let operation = id(&self.operation)?;
        let collection = self
            .collection
            .as_deref()
            .map(id)
            .transpose()?
            .map(CollectionId);
        let raw =
            std::str::from_utf8(&self.body).map_err(|_| Error::Invalid)?;
        let validate = |schema, op, title: Option<&str>, expected_server| {
            if schema != VERSION
                || op != operation
                || title.is_some_and(|s| !present(s, 512))
            {
                Err(Error::Invalid)
            } else if expected_server != server {
                Err(Error::Stale)
            } else {
                Ok(())
            }
        };
        let (revision, edits, hash, method, path, original) =
            match (self.kind.as_str(), collection) {
                ("create_browse", None) => {
                    let r: CreateBrowseCollectionRequest = parse(raw)?;
                    validate(
                        r.schema_version,
                        r.operation_id,
                        Some(&r.title),
                        r.expected_observation.authority.server_id,
                    )?;
                    (
                        None,
                        0,
                        canonical_hash(&("create_browse", &r)),
                        "POST",
                        paths::BROWSE_CREATE.to_owned(),
                        Original::CreateBrowse {
                            request_json: raw.to_owned(),
                        },
                    )
                }
                ("update_browse", Some(key)) => {
                    let r: UpdateBrowseCollectionRequest = parse(raw)?;
                    validate(
                        r.schema_version,
                        r.operation_id,
                        Some(&r.title),
                        r.expected_observation.authority.server_id,
                    )?;
                    (
                        Some(r.expected_revision),
                        0,
                        canonical_hash(&("update_browse", key, &r)),
                        "PUT",
                        paths::BROWSE_UPDATE
                            .replace("{collection_id}", &key.to_string()),
                        Original::UpdateBrowse {
                            collection_id: key,
                            request_json: raw.to_owned(),
                        },
                    )
                }
                ("save_edits", Some(key)) => {
                    let r: SaveCollectionEditsRequest = parse(raw)?;
                    validate(
                        r.schema_version,
                        r.operation_id,
                        r.title.as_deref(),
                        r.expected_observation.authority.server_id,
                    )?;
                    validate_edits(&r)?;
                    (
                        Some(r.expected_observation.definition_revision),
                        r.edits.len(),
                        canonical_hash(&("collection_edits_v1", key, &r)),
                        "POST",
                        paths::AUTHORING_EDITS
                            .replace("{collection_id}", &key.to_string()),
                        Original::SaveEdits {
                            collection_id: key,
                            request_json: raw.to_owned(),
                        },
                    )
                }
                _ => return Err(Error::Invalid),
            };
        Ok(Checked {
            operation,
            collection,
            revision,
            edits,
            hash: hash.map_err(|_| Error::Invalid)?,
            method,
            path,
            original,
        })
    }

    /// Revalidate a retained operation and derive all of its routes.
    pub fn plan(
        &self,
        server_id: &str,
    ) -> Result<CollectionWriteDispatch, Error> {
        let server = id(server_id)?;
        let checked = self.check(server)?;
        let route =
            |path: &str| path.replace("{operation_id}", &self.operation);
        Ok(CollectionWriteDispatch {
            method: checked.method.to_owned(),
            path: checked.path,
            receipt_path: route(paths::AUTHORING_OPERATION),
            outcome_path: route(paths::AUTHORING_OUTCOME),
            resolve_path: route(paths::AUTHORING_RESOLVE),
            resolve_body: json(&ResolveCollectionAuthoringOperationRequest {
                schema_version: VERSION,
                expected_server_id: server,
                operation: checked.original,
            })?,
            payload_hash: checked.hash,
        })
    }

    /// Decode a submission or receipt, or (with `outcome`) a GET outcome or
    /// explicit resolve answer. A missing receipt is never an acknowledgement.
    pub fn decode(
        &self,
        account_id: &str,
        server_id: &str,
        outcome: bool,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionWriteResult, ResponseError> {
        let malformed = ResponseError::Malformed;
        let account = id(account_id).map_err(|_| malformed.clone())?;
        let server = id(server_id).map_err(|_| malformed.clone())?;
        let checked = self.check(server).map_err(|_| malformed.clone())?;
        if !outcome {
            return checked.receipt(response::decode(
                status,
                retry_after,
                body,
                MAX_BYTES,
            )?);
        }
        let answer: CollectionAuthoringOperationResult =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if answer.schema_version != VERSION
            || answer.account_id != account
            || answer.server_id != server
        {
            return Err(malformed);
        }
        let state = match answer.outcome {
            Outcome::Committed { receipt } => return checked.receipt(receipt),
            Outcome::Rejected { rejection }
                if rejection.operation_id == checked.operation
                    && rejection.payload_hash == checked.hash =>
            {
                CollectionWriteState::Rejected
            }
            Outcome::Unresolved { operation_id }
                if operation_id == checked.operation =>
            {
                CollectionWriteState::Unresolved
            }
            _ => return Err(malformed),
        };
        Ok(CollectionWriteResult {
            state,
            collection_id: None,
            result_revision: None,
            available: false,
        })
    }
}

impl Checked {
    fn receipt(
        &self,
        r: CollectionAuthoringReceipt,
    ) -> Result<CollectionWriteResult, ResponseError> {
        if r.schema_version != VERSION
            || r.operation_id != self.operation
            || r.payload_hash != self.hash
            || r.collection_id.0.is_nil()
            || self.collection.is_some_and(|id| id != r.collection_id)
            || r.base_revision != self.revision
            || self.revision.is_some_and(|base| r.result_revision < base)
            || !hash_valid(&r.definition_hash)
            || !hash_valid(&r.membership_hash)
            || r.member_count > BROWSE_MEMBER_LIMIT
            || r.outcomes.len() != self.edits
            || r.outcomes
                .iter()
                .enumerate()
                .any(|(index, row)| row.edit_index != index)
        {
            return Err(ResponseError::Malformed);
        }
        Ok(CollectionWriteResult {
            state: CollectionWriteState::Committed,
            collection_id: Some(r.collection_id.to_string()),
            result_revision: Some(r.result_revision),
            available: r.available,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_api_types::api::types::{ApiResponse, collection_authoring::*};
    use serde_json::{Value, json};

    const ACCOUNT: &str = "00000000-0000-4000-8000-000000000acc";
    const SERVER: &str = "00000000-0000-4000-8000-00000000005e";
    const OP: &str = "00000000-0000-4000-8000-00000000bef1";
    const COLLECTION: &str = "00000000-0000-4000-8000-000000000011";

    fn edit() -> CollectionWrite {
        let body = json!({
            "schema_version":1, "operation_id":OP,
            "expected":{"kind":"manual", "definition_revision":12},
            "expected_observation":{
                "definition_revision":12,
                "authority":{"server_id":SERVER, "policy_revision":7, "corpus_revision":11},
                "live_version":null,
                "ordered_membership_hash":canonical_hash(&[("opaque",0)]).unwrap(),
                "member_count":1
            },
            "edits":[{"kind":"remove","item_key":"opaque"}],
            "title": "Edited", "order":[]
        });
        CollectionWrite {
            kind: "save_edits".into(),
            operation: OP.into(),
            collection: Some(COLLECTION.into()),
            body: serde_json::to_vec_pretty(&body).unwrap(),
        }
    }

    fn receipt(command: &CollectionWrite) -> CollectionAuthoringReceipt {
        let request: SaveCollectionEditsRequest =
            serde_json::from_slice(&command.body).unwrap();
        let collection_id = CollectionId(id(COLLECTION).unwrap());
        CollectionAuthoringReceipt {
            schema_version: 1,
            operation_id: request.operation_id,
            collection_id,
            payload_hash: canonical_hash(&(
                "collection_edits_v1",
                collection_id,
                &request,
            ))
            .unwrap(),
            base_revision: Some(12),
            result_revision: 13,
            definition_hash: canonical_hash(&"definition").unwrap(),
            membership_hash: canonical_hash(&Vec::<String>::new()).unwrap(),
            member_count: 0,
            outcomes: vec![CollectionAuthoringOutcome {
                edit_index: 0,
                client_key: None,
                member_key: Some("opaque".into()),
                status: "removed".into(),
            }],
            live_version: None,
            available: false,
            replayed: true,
        }
    }

    #[test]
    fn exact_edits_survive_recovery_and_an_unavailable_commit_stays_committed()
    {
        let command = edit();
        let plan = command.plan(SERVER).unwrap();
        assert_eq!(
            plan.path,
            format!("/api/v1/collections/{COLLECTION}/edits")
        );
        assert_eq!(
            plan.outcome_path,
            format!("/api/v1/collections/authoring-operations/{OP}/outcome")
        );
        let resolve: ResolveCollectionAuthoringOperationRequest =
            serde_json::from_slice(&plan.resolve_body).unwrap();
        let Original::SaveEdits {
            collection_id,
            request_json,
        } = resolve.operation
        else {
            panic!("wrong operation")
        };
        assert_eq!(collection_id.to_string(), COLLECTION);
        assert_eq!(request_json.as_bytes(), command.body);
        let receipt = receipt(&command);
        assert_eq!(receipt.payload_hash, plan.payload_hash);
        let mut answer =
            serde_json::to_value(ApiResponse::success(receipt)).unwrap();
        let read = |v: &Value| {
            command.decode(ACCOUNT, SERVER, false, 200, None, &json(v).unwrap())
        };
        let committed = read(&answer).unwrap();
        assert_eq!(committed.state, CollectionWriteState::Committed);
        assert!(!committed.available);
        assert_eq!(committed.result_revision, Some(13));
        for (key, bad) in [
            ("operation_id", json!(ACCOUNT)),
            ("collection_id", json!(OP)),
            ("base_revision", json!(13)),
            ("result_revision", json!(11)),
            ("payload_hash", json!(canonical_hash(&"other").unwrap())),
            ("outcomes", json!([])),
        ] {
            let original = answer["data"][key].take();
            answer["data"][key] = bad;
            assert_eq!(read(&answer), Err(ResponseError::Malformed), "{key}");
            answer["data"][key] = original;
        }
    }

    #[test]
    fn wrong_binding_unknown_outcome_and_conflict_are_never_receipts() {
        let mut command = edit();
        assert_eq!(command.plan(ACCOUNT), Err(Error::Stale));
        assert!(matches!(
            command.decode(ACCOUNT, SERVER, false, 409, None, b""),
            Err(ResponseError::Conflict { .. })
        ));
        let result = |op, outcome, account: &str| {
            let body = json(&ApiResponse::success(CollectionAuthoringOperationResult {
                schema_version:1, account_id:id(ACCOUNT).unwrap(), server_id:id(SERVER).unwrap(),
                outcome:if outcome { Outcome::Rejected { rejection: CollectionAuthoringRejection {
                    operation_id: op, payload_hash: receipt(&command).payload_hash,
                    reason:CollectionAuthoringRejectionReason::RevisionChanged } } }
                else { Outcome::Unresolved { operation_id: op } },
            })).unwrap();
            command
                .decode(account, SERVER, true, 200, None, &body)
                .map(|r| r.state)
        };
        assert_eq!(
            result(id(OP).unwrap(), false, ACCOUNT),
            Ok(CollectionWriteState::Unresolved)
        );
        assert_eq!(
            result(id(OP).unwrap(), true, ACCOUNT),
            Ok(CollectionWriteState::Rejected)
        );
        assert_eq!(
            result(id(OP).unwrap(), true, OP),
            Err(ResponseError::Malformed)
        );
        assert_eq!(
            result(id(ACCOUNT).unwrap(), true, ACCOUNT),
            Err(ResponseError::Malformed)
        );
        command.operation = ACCOUNT.into();
        assert_eq!(command.plan(SERVER), Err(Error::Invalid));
        command.collection = Some("../another".into());
        assert_eq!(command.plan(SERVER), Err(Error::Invalid));
    }
}
