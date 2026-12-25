//! Typed provenance and bounded source export. B1 alone reduces sync state.
use super::history_sync::controller::*;
use super::{SearchCheckpoint, history, history_sync::*};
use crate::domains::ui::exploration::journal::{self, history_source};
use ferrex_core::api::types::semantic_discovery::DiscoveryAuthority;
use ferrex_player_api::history::HistorySearch;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub(crate) struct Sources {
    pub recorded_sessions: BTreeSet<Uuid>,
    pub history: Option<history::Store>,
    pub journals: Vec<journal::Store>,
    pub held: Arc<Mutex<Vec<String>>>,
}
pub(crate) fn search(s: &SearchCheckpoint) -> HistorySearch {
    HistorySearch {
        query: s.query.clone(),
        fields: s.fields.clone(),
        filters: s.filters.clone(),
        fuzzy: s.fuzzy,
        library: s.library,
        series: s.series,
    }
}
fn source(namespace: &str, scope: &Scope) -> MigrationSource {
    let digest = Sha256::digest(
        format!(
            "{}\0{}\0{}\0{}",
            scope.origin, scope.server_id, scope.account_id, namespace
        )
        .as_bytes(),
    );
    let mut id = [0; 16];
    id.copy_from_slice(&digest[..16]);
    MigrationSource {
        id: Uuid::from_bytes(id),
        fingerprint: format!("{:x}", digest),
    }
}
fn owns(server: &str, a: &DiscoveryAuthority, scope: &Scope) -> bool {
    // Normalize only syntax through the same URL parser; never replace identity.
    let origin = reqwest::Url::parse(server)
        .ok()
        .map(|u| u.as_str().trim_end_matches('/').to_owned());
    origin.as_deref() == Some(scope.origin.trim_end_matches('/'))
        && a.owner_id == scope.account_id
        && a.server_id == scope.server_id
}
impl Sources {
    fn held(&self, reason: impl Into<String>) {
        let mut held = self.held.lock().unwrap();
        let reason = reason.into();
        if held.len() < 50 && !held.contains(&reason) {
            held.push(reason);
        }
    }
    pub(crate) async fn page(
        &self,
        scope: &Scope,
        completed: &BTreeSet<Uuid>,
        resume: &BTreeMap<Uuid, MigrationCursor>,
    ) -> Result<Option<LegacySourceSnapshot>, StoreError> {
        if let Some(store) = &self.history {
            let first = store
                .source_page(None)
                .await
                .map_err(|_| StoreError::Revoked)?;
            let src = source(&first.namespace, scope);
            if !completed.contains(&src.id) {
                let p = if let Some(c) = resume
                    .get(&src.id)
                    .filter(|c| c.generation == first.generation)
                    .and_then(|c| c.next.clone().map(|n| (c.generation, n)))
                {
                    store
                        .source_page(Some(c))
                        .await
                        .map_err(|_| StoreError::Revoked)?
                } else {
                    first
                };
                let mut admissions = vec![];
                for (sequence, result) in p.records {
                    let record = match result {
                        Ok(r) => r,
                        Err(e) => {
                            self.held(e);
                            continue;
                        }
                    };
                    if self.recorded_sessions.contains(&record.id) {
                        continue;
                    }
                    if !owns(&record.server_url, &record.authority, scope) {
                        self.held("Checkpoint account/server provenance does not match.");
                        continue;
                    }
                    let discovery = if let Some(j) = &record.journal {
                        if !owns(&j.server_url, &j.authority, scope)
                            || j.authority != record.authority
                        {
                            self.held(
                                "Journal/checkpoint provenance mismatch.",
                            );
                            continue;
                        }
                        let Some(request_id) = history_source::request(j)
                        else {
                            self.held(
                                "Unable to identify the picks in this older draft.",
                            );
                            continue;
                        };
                        Some(DiscoveryReference::Awaiting { request_id })
                    } else {
                        None
                    };
                    let Some(recorded_at) =
                        chrono::DateTime::from_timestamp_millis(
                            record.updated_at,
                        )
                    else {
                        self.held("Invalid legacy recorded time.");
                        continue;
                    };
                    admissions.push(Admission {
                        id: record.id,
                        recorded_at,
                        search: search(&record.search),
                        discovery,
                        provenance: Provenance {
                            policy_revision: record.authority.policy_revision,
                            corpus_revision: record.authority.corpus_revision,
                            observed_epoch: None,
                            source: Source::Legacy {
                                source_id: src.id,
                                source_entry_id: record.id,
                                source_sequence: sequence,
                            },
                        },
                        qualification: Qualification::AwaitingEpoch,
                        local_sequence: 0,
                    });
                }
                return Ok(Some(LegacySourceSnapshot {
                    version: 1,
                    source: src,
                    generation: p.generation,
                    clear_cutoff: p.cutoff,
                    deleted_ids: p.deleted,
                    lease: p.lease,
                    admissions,
                    next_cursor: p.next,
                }));
            }
        }
        for store in &self.journals {
            let record = match store.history_record().await {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(e) => {
                    self.held(e);
                    continue;
                }
            };
            if !record.lease.is_current() {
                self.held("Journal source changed during projection.");
                continue;
            }
            let _generation = record.generation;
            let src = source(&record.namespace, scope);
            if completed.contains(&src.id) {
                continue;
            }
            if !owns(&record.server, &record.authority, scope) {
                self.held("Historical journal has mismatched scope.");
                continue;
            }
            // A journal has no original recorded timestamp or complete Search for
            // every old shape. Do not invent these from the current login/draft.
            if record.request.is_none() || record.search.is_none() {
                self.held("Unable to identify a search or collection draft in this older journal.");
            } else {
                self.held("Journal-only record has no original recorded time; preserved for operation recovery.");
            }
        }
        Ok(None)
    }
    pub(crate) async fn fence(
        &self,
        scope: &Scope,
        fence: ImportFence,
    ) -> Result<CheckedSourceFence, StoreError> {
        // Re-read the actual source generation under its IO owner; a copied
        // lease from a previous page is never sufficient.
        let Some(store) = &self.history else {
            return Err(StoreError::Revoked);
        };
        let mut cursor = None;
        let mut found = BTreeSet::new();
        loop {
            let p = store
                .source_page(cursor)
                .await
                .map_err(|_| StoreError::Revoked)?;
            if source(&p.namespace, scope).id != fence.source_id
                || p.generation != fence.generation
                || !p.lease.is_current()
                || fence.entry_ids.iter().any(|id| p.deleted.contains(id))
            {
                return Err(StoreError::Revoked);
            }
            // Source generation guarantees immutable records. IDs can span a
            // batch; collect membership across bounded pages off the UI thread.
            found.extend(
                p.records
                    .iter()
                    .filter(|(seq, _)| *seq > p.cutoff)
                    .filter_map(|(_, r)| {
                        r.as_ref()
                            .ok()
                            .filter(|r| {
                                owns(&r.server_url, &r.authority, scope)
                            })
                            .map(|r| r.id)
                    }),
            );
            if fence.entry_ids.iter().all(|id| found.contains(id)) {
                return Ok(CheckedSourceFence {
                    fence,
                    lease: p.lease,
                });
            }
            let Some(next) = p.next else {
                return Err(StoreError::Revoked);
            };
            cursor = Some((p.generation, next));
        }
    }
}
#[cfg(test)]
mod tests;
