//! Frozen queue and durable admission. Claimed work is never silently reset.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryProgress {
    pub version: u32,
    pub queue_revision: String,
    pub queue: Vec<ProgressEntry>,
    pub retrieval_after: Option<(String, Uuid)>,
    pub retrieval_complete: bool,
    pub retrieved_ids: Vec<MediaID>,
    pub scanned_works: u64,
    pub eligible_works: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressEntry {
    pub id: MediaID,
    pub catalog_hash: String,
    pub operation: Option<Uuid>,
    pub evidence_proposal: Option<Uuid>,
    pub search_attempted: bool,
    pub classifier_dispatches: u8,
    pub evidence_revision: Option<String>,
    pub outcome: Option<String>,
}
impl DiscoveryProgress {
    /// Three relevant candidates followed by one stable identity-hash candidate.
    /// The input relevance order is frozen; ties are exact identity order.
    pub fn freeze(
        mut candidates: Vec<(MediaID, String, i64)>,
        plan_revision: &str,
    ) -> Result<Self> {
        candidates.sort_by(|a, b| {
            b.2.cmp(&a.2).then_with(|| a.0.as_uuid().cmp(b.0.as_uuid()))
        });
        let mut unique = HashSet::new();
        candidates.retain(|c| unique.insert(c.0));
        let mut explore = candidates
            .iter()
            .map(|c| Ok((canonical_hash(&(plan_revision, c.0))?, c.0)))
            .collect::<Result<Vec<_>>>()?;
        explore.sort_by(|a, b| a.0.cmp(&b.0));
        let mut seen = HashSet::new();
        let mut relevant = candidates.iter();
        let mut exploration = explore.iter();
        let mut queue = Vec::new();
        while seen.len() < candidates.len() {
            let id = if queue.len() % 4 == 3 {
                exploration
                    .find(|(_, id)| !seen.contains(id))
                    .map(|(_, id)| *id)
            } else {
                relevant
                    .find(|(id, _, _)| !seen.contains(id))
                    .map(|(id, _, _)| *id)
            };
            let Some(id) = id else {
                break;
            };
            seen.insert(id);
            let c = candidates.iter().find(|c| c.0 == id).unwrap();
            queue.push(ProgressEntry {
                id,
                catalog_hash: c.1.clone(),
                operation: None,
                evidence_proposal: None,
                search_attempted: false,
                classifier_dispatches: 0,
                evidence_revision: None,
                outcome: None,
            });
        }
        let queue_revision = canonical_hash(&(1, plan_revision, &queue))?;
        Ok(Self {
            version: 1,
            queue_revision,
            queue,
            retrieval_after: None,
            retrieval_complete: false,
            retrieved_ids: Vec::new(),
            scanned_works: 0,
            eligible_works: 0,
        })
    }
    fn validate(&self) -> Result<()> {
        if self.version != 1
            || self.queue_revision.is_empty()
            || self
                .queue
                .iter()
                .map(|e| e.id)
                .collect::<HashSet<_>>()
                .len()
                != self.queue.len()
        {
            return Err(MediaError::Conflict(
                "Incompatible discovery progress; start a fresh preview".into(),
            ));
        }
        Ok(())
    }
    fn admit(
        &mut self,
        operation: Uuid,
        resumable: &[Uuid],
        allowance: usize,
        retained: &[MediaID],
        eligible: &[MediaID],
    ) -> Vec<MediaID> {
        let used = self.queue.iter().filter(|e| e.operation.is_some()).count();
        let limit = allowance.saturating_sub(used).min(32);
        let mut admitted = Vec::new();
        for entry in &mut self.queue {
            if eligible.contains(&entry.id)
                && entry.operation.is_some_and(|op| resumable.contains(&op))
                && (matches!(
                    entry.outcome.as_deref(),
                    Some(
                        "admitted"
                            | "research_complete"
                            | "judgment_complete"
                            | "search_reserved_unknown"
                    )
                ) || (entry.outcome.as_deref()
                    == Some("error_or_timeout_unknown")
                    && entry.search_attempted
                    && entry.classifier_dispatches == 0))
            {
                entry.operation = Some(operation);
                admitted.push(entry.id);
            }
        }
        let resumed = admitted.len();
        for entry in &mut self.queue {
            if !eligible.contains(&entry.id)
                || retained.contains(&entry.id)
                || entry.operation.is_some()
            {
                continue;
            }
            if admitted.len().saturating_sub(resumed) >= limit {
                break;
            }
            entry.operation = Some(operation);
            // Admission alone is resumable and never spends an additional allowance.
            entry.outcome = Some("admitted".into());
            admitted.push(entry.id);
        }
        admitted
    }
}
impl SemanticDiscoveryRepository {
    pub async fn initialize_progress(
        &self,
        proposal: Uuid,
        parent: Option<Uuid>,
        plan: &str,
        frozen: &DiscoveryProgress,
    ) -> Result<DiscoveryProgress> {
        let mut tx = self.pool.begin().await?;
        let (root, state) = if let Some(parent) = parent {
            let row = sqlx::query!("SELECT root_id,plan_revision,state FROM semantic_discovery_progress WHERE proposal_id=$1",parent).fetch_optional(&mut *tx).await?
                .ok_or_else(|| MediaError::Conflict("This discovery session predates evidence routing; start a fresh preview".into()))?;
            if row.plan_revision != plan {
                return Err(MediaError::Conflict(
                    "Discovery plan changed; start a fresh preview".into(),
                ));
            }
            let root = sqlx::query!("SELECT state FROM semantic_discovery_progress WHERE proposal_id=$1",row.root_id).fetch_one(&mut *tx).await?;
            (row.root_id, root.state)
        } else {
            (proposal, serde_json::to_value(frozen)?)
        };
        let decoded: DiscoveryProgress = serde_json::from_value(state.clone())?;
        decoded.validate()?;
        sqlx::query!("INSERT INTO semantic_discovery_progress(proposal_id,root_id,plan_revision,state) VALUES($1,$2,$3,$4) ON CONFLICT(proposal_id) DO NOTHING",proposal,root,plan,state).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(decoded)
    }
    async fn update_progress<T>(
        &self,
        proposal: Uuid,
        action: impl FnOnce(&mut DiscoveryProgress) -> Result<T>,
    ) -> Result<T> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query!("SELECT root_id FROM semantic_discovery_progress WHERE proposal_id=$1",proposal).fetch_one(&mut *tx).await?;
        let locked = sqlx::query!("SELECT state FROM semantic_discovery_progress WHERE proposal_id=$1 FOR UPDATE",row.root_id).fetch_one(&mut *tx).await?;
        let mut state: DiscoveryProgress =
            serde_json::from_value(locked.state)?;
        state.validate()?;
        let result = action(&mut state)?;
        sqlx::query!("UPDATE semantic_discovery_progress SET state=$2 WHERE proposal_id=$1",row.root_id,serde_json::to_value(state)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn admit_progress(
        &self,
        proposal: Uuid,
        _parent: Option<Uuid>,
        allowance: usize,
        retained: &[MediaID],
        eligible: &[MediaID],
    ) -> Result<Vec<MediaID>> {
        let state = self.read_progress(proposal).await?;
        let owners: Vec<_> =
            state.queue.iter().filter_map(|e| e.operation).collect();
        let terminal = sqlx::query!("SELECT id FROM semantic_discovery_runs WHERE id=ANY($1) AND status IN ('succeeded','failed','cancelled')",&owners).fetch_all(&self.pool).await?;
        let resumable: Vec<_> = terminal.into_iter().map(|r| r.id).collect();
        self.update_progress(proposal, |state| {
            Ok(
                state
                    .admit(proposal, &resumable, allowance, retained, eligible),
            )
        })
        .await
    }
    pub async fn read_progress(
        &self,
        proposal: Uuid,
    ) -> Result<DiscoveryProgress> {
        self.update_progress(proposal, |state| Ok(state.clone()))
            .await
    }
    pub async fn extend_progress(
        &self,
        proposal: Uuid,
        incoming: &DiscoveryProgress,
    ) -> Result<DiscoveryProgress> {
        self.update_progress(proposal, |state| {
            let mut seen: HashSet<_> =
                state.queue.iter().map(|e| e.id).collect();
            state.queue.extend(
                incoming.queue.iter().filter(|e| seen.insert(e.id)).cloned(),
            );
            // Appending a later completed retrieval preserves the established
            // queue prefix and publishes a new explicit membership revision.
            state.queue_revision = canonical_hash(
                &state
                    .queue
                    .iter()
                    .map(|e| (e.id, &e.catalog_hash))
                    .collect::<Vec<_>>(),
            )?;
            Ok(state.clone())
        })
        .await
    }
    /// Commit eligible membership and cursor together: a restart cannot skip a
    /// window whose candidates were not yet made durable.
    pub async fn checkpoint_retrieval(
        &self,
        proposal: Uuid,
        incoming: &DiscoveryProgress,
        after: Option<(String, Uuid)>,
        complete: bool,
        ids: &[MediaID],
        scanned: u64,
        eligible: u64,
    ) -> Result<()> {
        self.update_progress(proposal, |state| {
            let mut seen: HashSet<_> =
                state.queue.iter().map(|e| e.id).collect();
            state.queue.extend(
                incoming.queue.iter().filter(|e| seen.insert(e.id)).cloned(),
            );
            state.queue_revision = canonical_hash(
                &state
                    .queue
                    .iter()
                    .map(|e| (e.id, &e.catalog_hash))
                    .collect::<Vec<_>>(),
            )?;
            let mut retrieved: HashSet<_> =
                state.retrieved_ids.iter().copied().collect();
            state
                .retrieved_ids
                .extend(ids.iter().copied().filter(|id| retrieved.insert(*id)));
            state.retrieval_after = after;
            state.retrieval_complete = complete;
            state.scanned_works = scanned;
            state.eligible_works = eligible;
            Ok(())
        })
        .await
    }
    pub async fn progress_evidence(
        &self,
        proposal: Uuid,
        ids: &[MediaID],
    ) -> Result<Vec<EvaluatedCandidate>> {
        let state = self.read_progress(proposal).await?;
        let mut grouped =
            std::collections::BTreeMap::<Uuid, Vec<MediaID>>::new();
        for entry in state.queue.iter().filter(|e| ids.contains(&e.id)) {
            if let Some(owner) = entry.evidence_proposal.or(entry.operation) {
                grouped.entry(owner).or_default().push(entry.id);
            }
        }
        let mut rows = Vec::new();
        for (owner, ids) in grouped {
            rows.extend(self.evaluated_for_ids(owner, &ids).await?);
        }
        Ok(rows)
    }
    /// Persist stage intent and its evidence revision before any provider dispatch.
    pub async fn claim_progress_stage(
        &self,
        proposal: Uuid,
        id: MediaID,
        evidence: &str,
        search: bool,
    ) -> Result<bool> {
        self.update_progress(proposal, |state| {
            let Some(entry) = state
                .queue
                .iter_mut()
                .find(|e| e.id == id && e.operation == Some(proposal))
            else {
                return Ok(false);
            };
            if search {
                if entry.search_attempted {
                    return Ok(false);
                }
                entry.search_attempted = true;
            } else {
                if entry.classifier_dispatches >= 2
                    || (entry.classifier_dispatches > 0
                        && entry.evidence_revision.as_deref() == Some(evidence))
                {
                    return Ok(false);
                }
                entry.classifier_dispatches += 1;
                entry.evidence_revision = Some(evidence.into());
            }
            entry.outcome = Some(
                if search {
                    "search_reserved_unknown"
                } else {
                    "judgment_reserved_unknown"
                }
                .into(),
            );
            Ok(true)
        })
        .await
    }
    pub async fn progress_root(&self, proposal: Uuid) -> Result<Uuid> {
        Ok(sqlx::query!("SELECT root_id FROM semantic_discovery_progress WHERE proposal_id=$1",proposal).fetch_one(&self.pool).await?.root_id)
    }
    pub async fn shared_sources(
        &self,
        proposal: Uuid,
        binding: &str,
        reserve: bool,
    ) -> Result<(bool, Option<Vec<DiscoveryResearchSource>>, bool)> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query!("SELECT root_id FROM semantic_discovery_progress WHERE proposal_id=$1",proposal).fetch_one(&mut *tx).await?;
        let claimed = if reserve {
            sqlx::query!("INSERT INTO semantic_discovery_shared_sources(root_id,binding_hash,owner_id,status) VALUES($1,$2,$3,'reserved') ON CONFLICT DO NOTHING",row.root_id,binding,proposal).execute(&mut *tx).await?.rows_affected() == 1
        } else {
            false
        };
        let source = sqlx::query!("SELECT s.status,s.sources,r.status AS owner_status FROM semantic_discovery_shared_sources s JOIN semantic_discovery_runs r ON r.id=s.owner_id WHERE s.root_id=$1 AND s.binding_hash=$2",row.root_id,binding).fetch_optional(&mut *tx).await?;
        tx.commit().await?;
        let complete = source.as_ref().is_some_and(|s| {
            s.status != "reserved"
                || matches!(
                    s.owner_status.as_str(),
                    "failed" | "cancelled" | "succeeded"
                )
        });
        let sources = source
            .and_then(|s| s.sources)
            .map(serde_json::from_value)
            .transpose()?;
        Ok((claimed, sources, complete))
    }
    pub async fn finish_shared_sources(
        &self,
        proposal: Uuid,
        binding: &str,
        sources: Option<&[DiscoveryResearchSource]>,
    ) -> Result<()> {
        let row = sqlx::query!("SELECT root_id FROM semantic_discovery_progress WHERE proposal_id=$1",proposal).fetch_one(&self.pool).await?;
        let status = if sources.is_some() {
            "complete"
        } else {
            "unknown"
        };
        let value = sources.map(serde_json::to_value).transpose()?;
        sqlx::query!("UPDATE semantic_discovery_shared_sources SET status=$3,sources=$4 WHERE root_id=$1 AND binding_hash=$2 AND status IN ('reserved','unknown')",row.root_id,binding,status,value).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn finish_progress(
        &self,
        proposal: Uuid,
        id: MediaID,
        outcome: &str,
    ) -> Result<()> {
        self.update_progress(proposal, |state| {
            if let Some(entry) = state
                .queue
                .iter_mut()
                .find(|e| e.id == id && e.operation == Some(proposal))
            {
                entry.outcome = Some(outcome.into());
                if matches!(
                    outcome,
                    "research_complete"
                        | "judgment_complete"
                        | "supported_positive"
                        | "supported_negative"
                        | "unknown"
                ) {
                    entry.evidence_proposal = Some(proposal);
                }
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidates(n: usize) -> Vec<(MediaID, String, i64)> {
        (0..n)
            .map(|i| {
                (
                    MediaID::Movie(MovieID(Uuid::from_u128(i as u128 + 1))),
                    format!("catalog-{i}"),
                    (n - i) as i64,
                )
            })
            .collect()
    }
    #[test]
    fn queue_is_reproducible_unique_and_explores_every_fourth_identity() {
        let input = candidates(100);
        let mut reversed = input.clone();
        reversed.reverse();
        reversed.push(input[3].clone());
        let a = DiscoveryProgress::freeze(input.clone(), "plan").unwrap();
        let b = DiscoveryProgress::freeze(reversed, "plan").unwrap();
        assert_eq!(a.queue_revision, b.queue_revision);
        assert_eq!(a.queue.len(), 100);
        assert_eq!(
            a.queue[..3].iter().map(|e| e.id).collect::<Vec<_>>(),
            input[..3].iter().map(|c| c.0).collect::<Vec<_>>()
        );
        let expected = input
            .iter()
            .filter(|c| !a.queue[..3].iter().any(|e| e.id == c.0))
            .min_by_key(|c| canonical_hash(&("plan", c.0)).unwrap())
            .unwrap()
            .0;
        assert_eq!(a.queue[3].id, expected);
    }
    #[test]
    fn restart_resumes_unstarted_work_without_recharging_allowance_or_retrying_dispatch()
     {
        let mut state =
            DiscoveryProgress::freeze(candidates(100), "plan").unwrap();
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let eligible: Vec<_> = state.queue.iter().map(|e| e.id).collect();
        let ids = state.admit(first, &[], 40, &[], &eligible);
        assert_eq!(ids.len(), 32);
        state.queue[0].classifier_dispatches = 1;
        state.queue[0].outcome = Some("judgment_reserved_unknown".into());
        state.queue[1].search_attempted = true;
        state.queue[1].outcome = Some("research_complete".into());
        let mut recovered: DiscoveryProgress =
            serde_json::from_value(serde_json::to_value(state).unwrap())
                .unwrap();
        let resumed = recovered.admit(second, &[first], 40, &[], &eligible);
        assert_eq!(resumed.len(), 39); // 31 resumptions and only 8 new identities
        assert!(!resumed.contains(&ids[0]));
        assert!(recovered.queue[1].search_attempted);
        assert_eq!(
            recovered
                .queue
                .iter()
                .filter(|e| e.operation.is_some())
                .count(),
            40
        );
    }
    #[test]
    fn keeps_do_not_consume_new_candidate_admission_and_incompatible_state_fails()
     {
        let mut state =
            DiscoveryProgress::freeze(candidates(50), "plan").unwrap();
        let keep = state.queue[0].id;
        let eligible: Vec<_> = state.queue.iter().map(|e| e.id).collect();
        assert_eq!(
            state
                .admit(Uuid::now_v7(), &[], 4, &[keep], &eligible)
                .len(),
            4
        );
        assert!(state.queue[0].operation.is_none());
        let mut value = serde_json::to_value(&state).unwrap();
        value.as_object_mut().unwrap().remove("queue_revision");
        assert!(serde_json::from_value::<DiscoveryProgress>(value).is_err());
        state.version = 99;
        assert!(state.validate().is_err());
    }
}

#[cfg(test)]
mod admission_authority_tests {
    use super::*;
    #[test]
    fn stale_and_not_yet_hydrated_entries_do_not_spend_allowance() {
        let mut state = DiscoveryProgress::freeze(
            (0..80)
                .map(|n| {
                    (
                        MediaID::Movie(ferrex_model::MovieID(Uuid::from_u128(
                            n + 1,
                        ))),
                        "catalog".into(),
                        80 - n as i64,
                    )
                })
                .collect(),
            "plan",
        )
        .unwrap();
        let eligible: Vec<_> = state.queue[40..].iter().map(|e| e.id).collect();
        let admitted = state.admit(Uuid::now_v7(), &[], 32, &[], &eligible);
        assert_eq!(admitted.len(), 32);
        assert!(admitted.iter().all(|id| eligible.contains(id)));
        assert!(state.queue[..40].iter().all(|e| e.operation.is_none()));
    }
}
