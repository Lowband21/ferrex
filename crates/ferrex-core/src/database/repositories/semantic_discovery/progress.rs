//! Frozen queue and durable admission. Claimed work is never silently reset.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryProgress {
    pub version: u32,
    pub queue_revision: String,
    /// Missing only in immutable legacy progress; new execution requires v2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<DiscoveryEvaluationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_policies:
        Option<std::collections::BTreeMap<Uuid, DiscoveryEvaluationPolicy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research_allocations:
        Option<std::collections::BTreeMap<Uuid, Vec<ResearchAllocation>>>,
    pub queue: Vec<ProgressEntry>,
    pub retrieval_after: Option<(String, Uuid)>,
    pub retrieval_complete: bool,
    pub retrieved_ids: Vec<MediaID>,
    pub scanned_works: u64,
    pub eligible_works: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResearchAllocation {
    pub id: MediaID,
    pub criterion_id: String,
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
        let hashes: std::collections::HashMap<_, _> =
            candidates.iter().map(|(id, hash, _)| (*id, hash)).collect();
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
            queue.push(ProgressEntry {
                id,
                catalog_hash: hashes[&id].clone(),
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
            version: 2,
            queue_revision,
            policy: Some(DiscoveryEvaluationPolicy::default()),
            operation_policies: Some(Default::default()),
            research_allocations: Some(Default::default()),
            queue,
            retrieval_after: None,
            retrieval_complete: false,
            retrieved_ids: Vec::new(),
            scanned_works: 0,
            eligible_works: 0,
        })
    }
    pub fn policy_for(
        &self,
        operation: Uuid,
    ) -> Result<DiscoveryEvaluationPolicy> {
        self.operation_policies
            .as_ref()
            .and_then(|policies| policies.get(&operation))
            .copied()
            .ok_or_else(|| {
                MediaError::Conflict(
                    "Missing operation policy snapshot; start a fresh preview"
                        .into(),
                )
            })
    }
    fn snapshot_policy(
        &mut self,
        operation: Uuid,
        policy: DiscoveryEvaluationPolicy,
    ) -> Result<()> {
        if !policy.valid() {
            return Err(MediaError::Conflict(
                "Invalid operation policy".into(),
            ));
        }
        self.operation_policies
            .as_mut()
            .ok_or_else(|| {
                MediaError::Conflict("Missing operation policy history".into())
            })?
            .entry(operation)
            .or_insert(policy);
        Ok(())
    }
    fn merge_pending(&mut self, incoming: &Self) -> Result<()> {
        // Index durable attempts once, keeping the prefix and any
        // temporarily absent identities in their original order.
        let existing = std::mem::take(&mut self.queue);
        let by_id: std::collections::HashMap<_, _> =
            existing.iter().map(|entry| (entry.id, entry)).collect();
        let mut ordered: Vec<_> = existing
            .iter()
            .filter(|e| e.operation.is_some())
            .cloned()
            .collect();
        let mut seen: HashSet<_> = ordered.iter().map(|e| e.id).collect();
        for next in &incoming.queue {
            if seen.insert(next.id) {
                let mut entry =
                    by_id.get(&next.id).copied().unwrap_or(next).clone();
                entry.catalog_hash = next.catalog_hash.clone();
                if entry.operation.is_none() {
                    entry.outcome = next.outcome.clone();
                }
                ordered.push(entry);
            }
        }
        // Incomplete retrieval/hydration never drops a durable pending identity.
        ordered.extend(existing.into_iter().filter(|e| seen.insert(e.id)));
        self.queue = ordered;
        // Only claimed history is frozen. Globally order the unclaimed suffix
        // from all hydrated/retrieved candidates before the next admission.
        self.queue_revision = canonical_hash(
            &self
                .queue
                .iter()
                .map(|e| (e.id, &e.catalog_hash))
                .collect::<Vec<_>>(),
        )?;
        Ok(())
    }
    fn allocate(
        &mut self,
        proposal: Uuid,
        requested: &[(MediaID, String)],
        general_attempted: bool,
    ) -> Result<Vec<(MediaID, String)>> {
        let cap = self
            .policy_for(proposal)?
            .research_requests_per_operation
            .saturating_sub(usize::from(general_attempted));
        let allocations =
            self.research_allocations.as_mut().ok_or_else(|| {
                MediaError::Conflict("Missing research allocation state".into())
            })?;
        if let Some(existing) = allocations.get(&proposal) {
            return Ok(existing
                .iter()
                .map(|a| (a.id, a.criterion_id.clone()))
                .collect());
        }
        let mut selected = Vec::new();
        let mut used = 0;
        let mut seen = HashSet::new();
        for (id, criterion) in requested {
            let Some(entry) = self
                .queue
                .iter()
                .find(|e| e.id == *id && e.operation == Some(proposal))
            else {
                continue;
            };
            if !seen.insert(*id) {
                continue;
            }
            if !entry.search_attempted {
                if used >= cap {
                    continue;
                }
                used += 1;
            }
            selected.push(ResearchAllocation {
                id: *id,
                criterion_id: criterion.clone(),
            });
        }
        let result = selected
            .iter()
            .map(|a| (a.id, a.criterion_id.clone()))
            .collect();
        allocations.insert(proposal, selected);
        Ok(result)
    }
    fn claim_stage(
        &mut self,
        proposal: Uuid,
        id: MediaID,
        evidence: &str,
        search: bool,
    ) -> Result<bool> {
        if search
            && self.version == 2
            && !self
                .research_allocations
                .as_ref()
                .and_then(|a| a.get(&proposal))
                .is_some_and(|jobs| jobs.iter().any(|j| j.id == id))
        {
            return Ok(false);
        }
        let Some(entry) = self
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
    }
    fn validate(&self) -> Result<()> {
        if !matches!(self.version, 1 | 2)
            || (self.version == 2
                && (self.policy.is_none_or(|p| !p.valid())
                    || self.operation_policies.as_ref().is_none_or(
                        |policies| policies.values().any(|p| !p.valid()),
                    )
                    || self.research_allocations.is_none()))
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
        // Repository initialization snapshots this before admission. Pure queue
        // callers retain the same immutable operation semantics.
        if let Some(policy) = self.policy {
            self.snapshot_policy(operation, policy)
                .expect("validated progress policy");
        }
        let used = self.queue.iter().filter(|e| e.operation.is_some()).count();
        let limit = allowance.saturating_sub(used).min(
            self.policy_for(operation)
                .expect("operation policy")
                .candidate_window,
        );
        let eligible: HashSet<_> = eligible.iter().copied().collect();
        let mut admitted = Vec::new();
        for entry in &mut self.queue {
            if entry.operation.is_some_and(|op| resumable.contains(&op))
                && eligible.contains(&entry.id)
                && (matches!(
                    entry.outcome.as_deref(),
                    Some(
                        "admitted"
                            | "research_complete"
                            | "judgment_complete"
                            | "advisory_complete"
                            | "search_reserved_unknown"
                    )
                ) || (entry.outcome.as_deref()
                    == Some("error_or_timeout_unknown")
                    && entry.search_attempted
                    && entry.classifier_dispatches <= 1))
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
                || entry.outcome.as_deref() == Some("deterministic_complete")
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
        if decoded.version != 2 {
            return Err(MediaError::Conflict("This session predates model-owned research; start a fresh preview. Historical attempts remain preserved".into()));
        }
        sqlx::query!("INSERT INTO semantic_discovery_progress(proposal_id,root_id,plan_revision,state) VALUES($1,$2,$3,$4) ON CONFLICT(proposal_id) DO NOTHING",proposal,root,plan,state).execute(&mut *tx).await?;
        tx.commit().await?;
        let policy = frozen.policy.ok_or_else(|| {
            MediaError::Conflict("Missing configured operation policy".into())
        })?;
        self.update_progress(proposal, |state| {
            state.snapshot_policy(proposal, policy)?;
            Ok(state.clone())
        })
        .await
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
        sqlx::query!("UPDATE semantic_discovery_progress SET state=$2 WHERE proposal_id=$1",row.root_id,sqlx::types::Json(&state) as _).execute(&mut *tx).await?;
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
        // The root never changes. Readers can take a committed snapshot
        // without locking and rewriting the entire evaluation queue.
        let root = self.progress_root(proposal).await?;
        let snapshot = sqlx::query!(
            "SELECT state FROM semantic_discovery_progress WHERE proposal_id=$1",
            root
        ).fetch_one(&self.pool).await?;
        let progress: DiscoveryProgress =
            serde_json::from_value(snapshot.state)?;
        progress.validate()?;
        Ok(progress)
    }
    pub async fn extend_progress(
        &self,
        proposal: Uuid,
        incoming: &DiscoveryProgress,
    ) -> Result<DiscoveryProgress> {
        self.update_progress(proposal, |state| {
            state.merge_pending(incoming)?;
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
    pub async fn resolve_deterministic_progress(
        &self,
        proposal: Uuid,
        ids: &[MediaID],
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let ids: HashSet<_> = ids.iter().copied().collect();
        self.update_progress(proposal, |state| {
            for entry in &mut state.queue {
                if ids.contains(&entry.id) && entry.operation.is_none() {
                    entry.outcome = Some("deterministic_complete".into());
                }
            }
            Ok(())
        })
        .await
    }
    /// Atomically freeze model-selected recipe order before any search claim.
    /// Retried execution reuses this exact list; a changed arrival order cannot
    /// reset the budget or cause additional dispatches.
    pub async fn allocate_research(
        &self,
        proposal: Uuid,
        requested: &[(MediaID, String)],
        general_attempted: bool,
    ) -> Result<Vec<(MediaID, String)>> {
        self.update_progress(proposal, |state| {
            state.allocate(proposal, requested, general_attempted)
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
            state.claim_stage(proposal, id, evidence, search)
        })
        .await
    }
    /// Reserve exactly the rows about to share a classifier dispatch under
    /// one lock. A prior attempt or unchanged evidence stays fenced per row.
    pub(crate) async fn claim_judgments(
        &self,
        proposal: Uuid,
        evidence: &[(MediaID, &str)],
    ) -> Result<Vec<bool>> {
        self.update_progress(proposal, |state| {
            evidence
                .iter()
                .map(|(id, hash)| state.claim_stage(proposal, *id, hash, false))
                .collect()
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
        self.finish_progress_batch(proposal, &[id], outcome).await
    }
    pub(crate) async fn finish_progress_batch(
        &self,
        proposal: Uuid,
        ids: &[MediaID],
        outcome: &str,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.update_progress(proposal, |state| {
            for entry in state.queue.iter_mut().filter(|e| {
                e.operation == Some(proposal) && ids.contains(&e.id)
            }) {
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
    #[tokio::test]
    async fn post_search_persist_failure_recovers_cached_response_after_first_classifier_without_redispatch()
     {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut state =
            DiscoveryProgress::freeze(candidates(1), "plan").unwrap();
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let id = state.queue[0].id;
        assert_eq!(state.admit(first, &[], 1, &[], &[id]), vec![id]);
        state
            .allocate(first, &[(id, "quality".into())], false)
            .unwrap();
        assert!(state.claim_stage(first, id, "catalog", false).unwrap());
        assert!(state.claim_stage(first, id, "catalog", true).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let ledger = dir.path().join("parallel.json");
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint =
            format!("http://{}/v1/search", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buffer[..n]);
                if let Some(start) =
                    bytes.windows(4).position(|v| v == b"\r\n\r\n")
                {
                    let header = String::from_utf8_lossy(&bytes[..start])
                        .to_ascii_lowercase();
                    let length: usize = header
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if bytes.len() >= start + 4 + length {
                        break;
                    }
                }
            }
            let body=serde_json::json!({"search_id":"durable","results":[{"url":"https://example.test/exact","excerpts":["Bound recovered evidence"]}]}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        });
        let binding = canonical_hash(&("root", id, "quality")).unwrap();
        let mut request = crate::infra::DiscoveryResearchRequest {
            identity: serde_json::to_string(&id).unwrap(),
            evidence_hash: canonical_hash(&"catalog").unwrap(),
            criteria: vec![],
            state: serde_json::json!({"binding_hash":binding,"operation_id":first,"objective":"Exact work question","search_queries":["Exact work question"]}),
        };
        let first_response = crate::infra::parallel::loopback_search(
            request.clone(),
            endpoint.clone(),
            ledger.clone(),
        )
        .await
        .unwrap();
        assert!(!first_response.cached);
        server.await.unwrap();
        // Simulate interruption after durable provider response, before candidate/event persistence.
        drop(first_response);
        state.queue[0].outcome = Some("error_or_timeout_unknown".into());
        let mut restored: DiscoveryProgress =
            serde_json::from_value(serde_json::to_value(state).unwrap())
                .unwrap();
        assert_eq!(restored.admit(second, &[first], 1, &[], &[id]), vec![id]);
        assert_eq!(restored.queue[0].classifier_dispatches, 1);
        restored
            .allocate(second, &[(id, "quality".into())], false)
            .unwrap();
        assert!(!restored.claim_stage(second, id, "catalog", true).unwrap());
        assert!(!restored.claim_stage(second, id, "catalog", false).unwrap());
        request.state["operation_id"] = serde_json::json!(second);
        request.state["cache_only"] = serde_json::json!(true);
        // Listener is gone: this can only succeed via the actual durable adapter cache.
        let response = crate::infra::parallel::loopback_search(
            request,
            endpoint,
            ledger.clone(),
        )
        .await
        .unwrap();
        assert!(response.cached);
        assert_eq!(response.sources.len(), 1);
        assert!(
            restored
                .claim_stage(second, id, "catalog-with-recovered-source", false)
                .unwrap()
        );
        assert!(
            !restored
                .claim_stage(second, id, "third-revision", false)
                .unwrap()
        );
        let ledger: serde_json::Value =
            serde_json::from_slice(&std::fs::read(ledger).unwrap()).unwrap();
        assert_eq!(ledger["attempts"].as_object().unwrap().len(), 1);
    }
    #[test]
    fn recall_window_skips_pending_membership_and_preserves_cumulative_allowance()
     {
        let mut state =
            DiscoveryProgress::freeze(candidates(160), "plan").unwrap();
        let pending: Vec<_> = state.queue[..20].iter().map(|e| e.id).collect();
        let eligible: Vec<_> = state.queue[20..].iter().map(|e| e.id).collect();
        let first = state.admit(Uuid::now_v7(), &[], 120, &[], &eligible);
        assert_eq!(first.len(), 96);
        assert!(first.iter().all(|id| !pending.contains(id)));
        let second = state.admit(Uuid::now_v7(), &[], 120, &[], &eligible);
        assert_eq!(second.len(), 24);
        assert!(first.iter().all(|id| !second.contains(id)));
        assert_eq!(state.policy.unwrap().candidate_window, 96);
        assert!(state.queue[..20].iter().all(|e| e.operation.is_none()));
    }
    #[test]
    fn late_retrieval_high_rank_enters_global_schedule_without_reordering_claimed_history()
     {
        let input = candidates(300);
        let mut state =
            DiscoveryProgress::freeze(input[..256].to_vec(), "plan").unwrap();
        let mut full = input.clone();
        full[299].2 = 10000;
        let global = DiscoveryProgress::freeze(full, "plan").unwrap();
        state.merge_pending(&global).unwrap();
        assert_eq!(state.queue[0].id, input[299].0);
        assert_eq!(
            state.queue.iter().map(|e| e.id).collect::<Vec<_>>(),
            global.queue.iter().map(|e| e.id).collect::<Vec<_>>()
        );
        state.queue[0].operation = Some(Uuid::now_v7());
        let claimed = state.queue[0].id;
        state
            .merge_pending(&DiscoveryProgress::freeze(input, "plan").unwrap())
            .unwrap();
        assert_eq!(state.queue[0].id, claimed);
        assert!(state.queue[0].operation.is_some());
    }
    #[test]
    fn research_allocation_is_durable_bounded_and_missing_required_state_is_not_defaulted()
     {
        let mut state =
            DiscoveryProgress::freeze(candidates(20), "plan").unwrap();
        let op = Uuid::now_v7();
        let eligible: Vec<_> = state.queue.iter().map(|e| e.id).collect();
        state.admit(op, &[], 20, &[], &eligible);
        let requests: Vec<_> =
            eligible.iter().map(|id| (*id, "recipe".into())).collect();
        let chosen = state.allocate(op, &requests, true).unwrap();
        assert_eq!(chosen.len(), 7); // general clarification counts toward eight
        state.queue[0].search_attempted = true;
        let mut restored: DiscoveryProgress =
            serde_json::from_value(serde_json::to_value(&state).unwrap())
                .unwrap();
        let mut reversed = requests.clone();
        reversed.reverse();
        assert_eq!(restored.allocate(op, &reversed, false).unwrap(), chosen);
        assert!(restored.queue[0].search_attempted);
        let mut invalid = serde_json::to_value(&restored).unwrap();
        invalid.as_object_mut().unwrap().remove("policy");
        assert!(
            serde_json::from_value::<DiscoveryProgress>(invalid)
                .unwrap()
                .validate()
                .is_err()
        );
        restored
            .policy
            .as_mut()
            .unwrap()
            .research_requests_per_operation = 0;
        let disabled_operation = Uuid::now_v7();
        restored
            .snapshot_policy(disabled_operation, restored.policy.unwrap())
            .unwrap();
        for entry in &mut restored.queue {
            entry.operation = Some(disabled_operation);
            entry.search_attempted = false;
        }
        assert!(
            restored
                .allocate(disabled_operation, &requests, false)
                .unwrap()
                .is_empty()
        );
        assert!(restored.queue.iter().all(|entry| !entry.search_attempted));

        // The global ceiling includes the optional planning request. Allocation
        // only reserves identities; it must not claim their candidate attempts.
        for general_attempted in [false, true] {
            let mut maximum =
                DiscoveryProgress::freeze(candidates(96), "plan").unwrap();
            maximum
                .policy
                .as_mut()
                .unwrap()
                .research_requests_per_operation = 64;
            let operation = Uuid::now_v7();
            let eligible: Vec<_> =
                maximum.queue.iter().map(|entry| entry.id).collect();
            maximum.admit(operation, &[], 96, &[], &eligible);
            let requests: Vec<_> =
                eligible.iter().map(|id| (*id, "recipe".into())).collect();
            let allocated = maximum
                .allocate(operation, &requests, general_attempted)
                .unwrap();
            assert_eq!(allocated.len(), 64 - usize::from(general_attempted));
            assert!(maximum.queue.iter().all(|entry| !entry.search_attempted));
        }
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
        assert_eq!(ids.len(), 40);
        state.queue[0].classifier_dispatches = 1;
        state.queue[0].outcome = Some("judgment_reserved_unknown".into());
        state.queue[1].search_attempted = true;
        state.queue[1].outcome = Some("research_complete".into());
        let mut recovered: DiscoveryProgress =
            serde_json::from_value(serde_json::to_value(state).unwrap())
                .unwrap();
        let resumed = recovered.admit(second, &[first], 40, &[], &eligible);
        assert_eq!(resumed.len(), 39); // 39 resumptions; cumulative allowance was already exhausted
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
