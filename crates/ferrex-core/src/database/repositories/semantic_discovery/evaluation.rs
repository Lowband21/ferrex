//! Persisted, identity-bound evaluated corpus. Paging never invokes a model.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EvaluatedCandidate {
    pub evidence: DiscoveryEvidence,
    pub evidence_hash: String,
    pub judgment: Option<DiscoveryClassifierJudgment>,
    pub judgment_history: Vec<DiscoveryClassifierJudgment>,
    pub lexical_rank: i64,
    pub inspected: bool,
    pub selected: bool,
    pub uncertain: bool,
    pub rank: usize,
}
fn kind(id: MediaID) -> &'static str {
    if matches!(id, MediaID::Movie(_)) {
        "movie"
    } else {
        "series"
    }
}
#[derive(Debug)]
struct EvaluationRow {
    media_kind: String,
    media_id: Uuid,
    evidence: serde_json::Value,
    evidence_hash: String,
    judgment: Option<serde_json::Value>,
    judgment_history: serde_json::Value,
    lexical_rank: i64,
    inspected: bool,
    selected: bool,
    uncertain: bool,
    relevance_rank: Option<i64>,
}
fn decode(row: EvaluationRow) -> Result<EvaluatedCandidate> {
    let evidence: DiscoveryEvidence = serde_json::from_value(row.evidence)?;
    if row.media_id != *evidence.metadata.media_id.as_uuid()
        || row.media_kind != kind(evidence.metadata.media_id)
    {
        return Err(MediaError::Conflict(
            "Persisted evaluation identity changed".into(),
        ));
    }
    Ok(EvaluatedCandidate {
        evidence,
        evidence_hash: row.evidence_hash,
        judgment: row.judgment.map(serde_json::from_value).transpose()?,
        judgment_history: serde_json::from_value(row.judgment_history)?,
        lexical_rank: row.lexical_rank,
        inspected: row.inspected,
        selected: row.selected,
        uncertain: row.uncertain,
        rank: usize::try_from(row.relevance_rank.unwrap_or(0)).unwrap_or(0),
    })
}
impl SemanticDiscoveryRepository {
    pub fn query_repository(
        &self,
    ) -> super::super::query::PostgresQueryRepository {
        super::super::query::PostgresQueryRepository::new(self.pool.clone())
    }
    pub async fn refresh_discovery_metadata(
        &self,
        corpus: &AuthorizedCorpus,
        id: MediaID,
        tmdb_id: u64,
        payload: serde_json::Value,
    ) -> Result<()> {
        // Read ownership before accepting provider data for a canonical local
        // ID; the refresh helper separately fences its exact TMDB identity.
        self.card_for_id(corpus, &id).await?;
        crate::database::repository_ports::tmdb_metadata::refresh_metadata_snapshot(
            &self.pool, kind(id), *id.as_uuid(), tmdb_id, payload,
        ).await
    }
    /// An explicit comparison keeps its own immutable snapshot and Save authority.
    /// Copy frozen evidence/judgments exactly; only this run's inspection/selection
    /// flags are reset. No classifier, research or catalog enrichment is invoked.
    pub async fn copy_frozen_evaluation(
        &self,
        corpus: &AuthorizedCorpus,
        source: &DiscoveryProposal,
        destination: Uuid,
    ) -> Result<String> {
        let snapshot = source.evaluation.as_ref().ok_or_else(|| {
            MediaError::Conflict(
                "Comparison source evaluation is missing".into(),
            )
        })?;
        let plan = source.query_plan.as_ref().ok_or_else(|| {
            MediaError::Conflict(
                "Comparison source query plan is missing".into(),
            )
        })?;
        let plan_revision = canonical_hash(plan)?;
        if plan_revision != snapshot.query_plan_revision
            || source.id == destination
        {
            return Err(MediaError::Conflict(
                "Comparison source plan revision changed".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            .execute(&mut *tx)
            .await?;
        let locked = sqlx::query!("SELECT revision,finalized FROM semantic_discovery_evaluations WHERE proposal_id=$1 FOR SHARE",source.id).fetch_one(&mut *tx).await?;
        if !locked.finalized
            || locked.revision.as_deref() != Some(snapshot.revision.as_str())
        {
            return Err(MediaError::Conflict(
                "Comparison source snapshot revision changed".into(),
            ));
        }
        let included: Vec<_> = source
            .candidates
            .iter()
            .map(|candidate| candidate.metadata.media_id)
            .collect();
        self.revalidate_reviewed_in_transaction(
            &mut tx,
            corpus,
            source,
            &included,
            Some(&snapshot.revision),
        )
        .await?;
        let mut reference_proof = source.clone();
        reference_proof.choices.clear();
        self.revalidate_proposal_in_transaction(
            &mut tx,
            corpus,
            &reference_proof,
        )
        .await?;
        let inserted = sqlx::query!("INSERT INTO semantic_discovery_evaluations(proposal_id,version,query_plan,query_plan_revision) SELECT $1,CASE WHEN ($2::jsonb->>'version')::int>=3 THEN 2 ELSE 1 END,$2,$3 WHERE EXISTS(SELECT 1 FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$4 AND server_id=$5 AND policy_revision=$6 AND corpus_revision=$7 AND comparison->'request'->>'profile'='luna' AND comparison->'request'->>'base_proposal_id'=$8)",destination,serde_json::to_value(plan)?,plan_revision,corpus.account_id(),corpus.server_id(),corpus.policy_revision(),corpus.corpus_revision(),source.id.to_string()).execute(&mut *tx).await?;
        if inserted.rows_affected() != 1 {
            return Err(MediaError::Conflict(
                "Comparison destination authority or parent binding changed"
                    .into(),
            ));
        }
        let copied = sqlx::query!("INSERT INTO semantic_discovery_evaluated_candidates(proposal_id,media_kind,media_id,evidence,evidence_hash,judgment,judgment_history,lexical_rank,match_probability,inspected,selected,uncertain,relevance_rank) SELECT $1,media_kind,media_id,evidence,evidence_hash,judgment,judgment_history,lexical_rank,match_probability,false,false,uncertain,relevance_rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$2",destination,source.id).execute(&mut *tx).await?;
        if copied.rows_affected() != snapshot.evaluated_count as u64 {
            return Err(MediaError::Conflict(
                "Comparison source evaluation membership changed".into(),
            ));
        }
        if matches!(plan.version, 3 | 4) {
            sqlx::query!("INSERT INTO semantic_discovery_progress(proposal_id,root_id,plan_revision,state) SELECT $1,root_id,plan_revision,state FROM semantic_discovery_progress WHERE proposal_id=$2",destination,source.id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(plan_revision)
    }
    pub async fn begin_evaluation(
        &self,
        proposal_id: Uuid,
        plan: &DiscoveryQueryPlan,
    ) -> Result<String> {
        let revision = canonical_hash(plan)?;
        sqlx::query!("INSERT INTO semantic_discovery_evaluations(proposal_id,version,query_plan,query_plan_revision) VALUES($1,CASE WHEN ($2::jsonb->>'version')::int>=3 THEN 2 ELSE 1 END,$2,$3)",proposal_id,serde_json::to_value(plan)?,revision).execute(&self.pool).await?;
        Ok(revision)
    }
    pub async fn store_evaluated(
        &self,
        proposal_id: Uuid,
        candidate: &EvaluatedCandidate,
    ) -> Result<()> {
        let probability = candidate
            .judgment
            .as_ref()
            .and_then(|j| j.match_probability)
            .filter(|p| p.is_finite() && (0.0..=1.0).contains(p));
        if candidate.judgment.as_ref().is_some_and(|j| {
            j.evidence_hash != candidate.evidence_hash
                || j.media_id != candidate.evidence.metadata.media_id
        }) {
            return Err(MediaError::InvalidMedia(
                "Current judgment must bind the exact evaluated evidence"
                    .into(),
            ));
        }
        let updated=sqlx::query!("INSERT INTO semantic_discovery_evaluated_candidates(proposal_id,media_kind,media_id,evidence,evidence_hash,judgment,lexical_rank,match_probability,inspected,selected,uncertain,judgment_history) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12 WHERE EXISTS(SELECT 1 FROM semantic_discovery_evaluations WHERE proposal_id=$1 AND NOT finalized) ON CONFLICT(proposal_id,media_kind,media_id) DO UPDATE SET evidence=EXCLUDED.evidence,evidence_hash=EXCLUDED.evidence_hash,judgment=EXCLUDED.judgment,judgment_history=EXCLUDED.judgment_history,lexical_rank=EXCLUDED.lexical_rank,match_probability=EXCLUDED.match_probability,inspected=EXCLUDED.inspected,selected=EXCLUDED.selected,uncertain=EXCLUDED.uncertain WHERE EXISTS(SELECT 1 FROM semantic_discovery_evaluations WHERE proposal_id=$1 AND NOT finalized)",
            proposal_id,kind(candidate.evidence.metadata.media_id),candidate.evidence.metadata.media_id.as_uuid(),
            serde_json::to_value(&candidate.evidence)?,candidate.evidence_hash,candidate.judgment.as_ref().map(serde_json::to_value).transpose()?,
            candidate.lexical_rank,probability,candidate.inspected,candidate.selected,candidate.uncertain,serde_json::to_value(&candidate.judgment_history)?)
            .execute(&self.pool).await?;
        if updated.rows_affected() != 1 {
            return Err(MediaError::Conflict(
                "Evaluation snapshot is immutable".into(),
            ));
        }
        Ok(())
    }
    pub async fn evaluated_window(
        &self,
        proposal_id: Uuid,
        offset: usize,
        limit: usize,
        sort: DiscoveryConsideredSort,
    ) -> Result<Vec<EvaluatedCandidate>> {
        let ordering = match sort {
            DiscoveryConsideredSort::Relevance => "relevance",
            DiscoveryConsideredSort::Title => "title",
            DiscoveryConsideredSort::Year => "year",
        };
        let offset = i64::try_from(offset).map_err(|_| {
            MediaError::InvalidMedia("Invalid candidate cursor".into())
        })?;
        let limit = i64::try_from(limit.clamp(1, 256)).unwrap();
        let rows=sqlx::query_as!(EvaluationRow,"SELECT media_kind,media_id,evidence,evidence_hash,judgment,judgment_history,lexical_rank,inspected,selected,uncertain,relevance_rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 ORDER BY CASE WHEN $4='title' THEN lower(evidence->'metadata'->>'title') END ASC, CASE WHEN $4='year' THEN (evidence->'metadata'->>'year')::integer END DESC NULLS LAST, CASE WHEN $4='relevance' THEN match_probability END DESC NULLS LAST, CASE WHEN $4='relevance' THEN lexical_rank END DESC,media_kind,media_id OFFSET $2 LIMIT $3",proposal_id,offset,limit,ordering).fetch_all(&self.pool).await?;
        rows.into_iter().map(decode).collect()
    }
    pub async fn evaluated_for_ids(
        &self,
        proposal_id: Uuid,
        ids: &[MediaID],
    ) -> Result<Vec<EvaluatedCandidate>> {
        let requested = ids;
        let ids: Vec<_> = requested.iter().map(|id| *id.as_uuid()).collect();
        let rows=sqlx::query_as!(EvaluationRow,"SELECT media_kind,media_id,evidence,evidence_hash,judgment,judgment_history,lexical_rank,inspected,selected,uncertain,relevance_rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND media_id=ANY($2)",proposal_id,&ids).fetch_all(&self.pool).await?;
        let candidates =
            rows.into_iter().map(decode).collect::<Result<Vec<_>>>()?;
        Ok(candidates
            .into_iter()
            .filter(|c| requested.contains(&c.evidence.metadata.media_id))
            .collect())
    }
    pub async fn mark_inspected(
        &self,
        proposal_id: Uuid,
        ids: &[MediaID],
    ) -> Result<()> {
        let kinds: Vec<_> = ids.iter().map(|id| kind(*id).to_owned()).collect();
        let ids: Vec<_> = ids.iter().map(|id| *id.as_uuid()).collect();
        sqlx::query!("UPDATE semantic_discovery_evaluated_candidates c SET inspected=true WHERE proposal_id=$1 AND EXISTS(SELECT 1 FROM unnest($2::text[],$3::uuid[]) requested(media_kind,media_id) WHERE requested.media_kind=c.media_kind AND requested.media_id=c.media_id) AND EXISTS(SELECT 1 FROM semantic_discovery_evaluations WHERE proposal_id=$1 AND NOT finalized)",proposal_id,&kinds,&ids).execute(&self.pool).await?;
        Ok(())
    }
    pub async fn finalize_evaluation(
        &self,
        proposal_id: Uuid,
        plan_revision: String,
        complete: bool,
        partial_reason: Option<String>,
        choices: &[DiscoveryChoice],
    ) -> Result<DiscoveryEvaluationSnapshot> {
        let mut tx = self.pool.begin().await?;
        let locked=sqlx::query!("SELECT finalized,version FROM semantic_discovery_evaluations WHERE proposal_id=$1 FOR UPDATE",proposal_id).fetch_one(&mut *tx).await?;
        // Recovery can race with another reader of the same interrupted run.
        // Once frozen, reconstruct its exact snapshot without mutating rows.
        if !locked.finalized {
            let selected: Vec<_> =
                choices.iter().map(|c| *c.media_id.as_uuid()).collect();
            let selected_kinds: Vec<_> = choices
                .iter()
                .map(|c| kind(c.media_id).to_owned())
                .collect();
            sqlx::query!("UPDATE semantic_discovery_evaluated_candidates c SET selected=EXISTS(SELECT 1 FROM unnest($2::text[],$3::uuid[]) requested(media_kind,media_id) WHERE requested.media_kind=c.media_kind AND requested.media_id=c.media_id) WHERE proposal_id=$1",proposal_id,&selected_kinds,&selected).execute(&mut *tx).await?;
            sqlx::query!("WITH ranks AS (SELECT media_kind,media_id,row_number() OVER(ORDER BY match_probability DESC NULLS LAST,lexical_rank DESC,media_kind,media_id) AS rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1) UPDATE semantic_discovery_evaluated_candidates c SET relevance_rank=r.rank FROM ranks r WHERE c.proposal_id=$1 AND c.media_kind=r.media_kind AND c.media_id=r.media_id",proposal_id).execute(&mut *tx).await?;
        }
        let mut hash = Sha256::new();
        hash.update(plan_revision.as_bytes());
        let mut after: Option<(String, Uuid)> = None;
        let mut count = 0usize;
        let mut classified = 0;
        let mut inspected = 0;
        loop {
            let rows=sqlx::query_as!(EvaluationRow,"SELECT media_kind,media_id,evidence,evidence_hash,judgment,judgment_history,lexical_rank,inspected,selected,uncertain,relevance_rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND ($2::text IS NULL OR (media_kind,media_id)>($2,$3::uuid)) ORDER BY media_kind,media_id LIMIT 256",proposal_id,after.as_ref().map(|a|a.0.as_str()),after.as_ref().map(|a|a.1)).fetch_all(&mut *tx).await?;
            let done = rows.len() < 256;
            for row in rows {
                after = Some((row.media_kind.clone(), row.media_id));
                let candidate = decode(row)?;
                hash.update(canonical_hash(&candidate)?.as_bytes());
                count += 1;
                classified += usize::from(candidate.judgment.is_some());
                inspected += usize::from(candidate.inspected);
            }
            if done {
                break;
            }
        }
        let revision = hex::encode(hash.finalize());
        if !locked.finalized {
            sqlx::query!("UPDATE semantic_discovery_evaluations SET finalized=true,revision=$2,finalized_at=now() WHERE proposal_id=$1",proposal_id,revision).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(DiscoveryEvaluationSnapshot {
            version: locked.version as u32,
            revision,
            query_plan_revision: plan_revision,
            evaluated_count: count,
            classified_count: classified,
            inspected_count: inspected,
            complete,
            partial_reason,
        })
    }
    /// Revalidate frozen evidence for display or comparison. Unknown query
    /// predicates remain visible; only Save requires a supported branch.
    pub async fn revalidate_reviewed_in_transaction(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
        ids: &[MediaID],
        evidence_revision: Option<&str>,
    ) -> Result<Vec<DiscoveryEvidence>> {
        self.revalidate_reviewed_with_policy(
            connection,
            corpus,
            proposal,
            ids,
            evidence_revision,
            ReviewedEvidencePolicy::Frozen,
        )
        .await
    }
    /// Publish exact reviewed rich evidence within the atomic Save transaction.
    /// Persisted refinement retentions remain mandatory; editable choices still
    /// require a complete deterministic branch.
    pub async fn revalidate_reviewed_for_save_in_transaction(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
        ids: &[MediaID],
        evidence_revision: Option<&str>,
    ) -> Result<Vec<DiscoveryEvidence>> {
        self.revalidate_reviewed_with_policy(
            connection,
            corpus,
            proposal,
            ids,
            evidence_revision,
            ReviewedEvidencePolicy::Save,
        )
        .await
    }
    /// Refinement starts a new preview from these authorized frozen identities.
    /// New rich facts are evaluated and captured by the child, not substituted
    /// into the parent's frozen evidence or accepted implicitly for Save.
    pub async fn revalidate_reviewed_for_refinement_in_transaction(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
        ids: &[MediaID],
        evidence_revision: Option<&str>,
    ) -> Result<Vec<DiscoveryEvidence>> {
        self.revalidate_reviewed_with_policy(
            connection,
            corpus,
            proposal,
            ids,
            evidence_revision,
            ReviewedEvidencePolicy::Refinement,
        )
        .await
    }
    async fn revalidate_reviewed_with_policy(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
        ids: &[MediaID],
        evidence_revision: Option<&str>,
        policy: ReviewedEvidencePolicy,
    ) -> Result<Vec<DiscoveryEvidence>> {
        if !crate::application::discovery_refinement::unique_works(ids) {
            return Err(MediaError::InvalidMedia(
                "Reviewed identities must be distinct top-level works".into(),
            ));
        }
        // The empty final page must still check current live authority.
        self.evidence_for_ids_in_transaction(
            connection,
            corpus,
            &proposal.request.library_ids,
            &[],
            false,
        )
        .await?;
        let mut evidence = Vec::new();
        if let Some(snapshot) = &proposal.evaluation {
            if evidence_revision != Some(snapshot.revision.as_str()) {
                return Err(MediaError::Conflict(
                    "Reviewed evidence revision changed".into(),
                ));
            }
            let stored=sqlx::query!("SELECT revision,finalized FROM semantic_discovery_evaluations WHERE proposal_id=$1",proposal.id).fetch_one(&mut *connection).await?;
            if stored.revision.as_deref() != Some(snapshot.revision.as_str())
                || !stored.finalized
            {
                return Err(MediaError::Conflict(
                    "Evaluation snapshot is unavailable".into(),
                ));
            }
            for chunk in ids.chunks(256) {
                let uuids: Vec<_> =
                    chunk.iter().map(|id| *id.as_uuid()).collect();
                let rows=sqlx::query_as!(EvaluationRow,"SELECT media_kind,media_id,evidence,evidence_hash,judgment,judgment_history,lexical_rank,inspected,selected,uncertain,relevance_rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND media_id=ANY($2)",proposal.id,&uuids).fetch_all(&mut *connection).await?;
                for row in rows {
                    let candidate = decode(row)?;
                    if canonical_hash(&candidate.evidence)?
                        != candidate.evidence_hash
                    {
                        return Err(MediaError::Conflict(
                            "Persisted evidence integrity changed".into(),
                        ));
                    }
                    if chunk.contains(&candidate.evidence.metadata.media_id) {
                        evidence.push(candidate.evidence);
                    }
                }
            }
        } else {
            for id in ids {
                if !proposal.choices.iter().any(|c| c.media_id == *id) {
                    return Err(MediaError::Conflict("Reviewed work was not selected by this historical proposal".into()));
                }
                evidence.push(
                    proposal
                        .candidates
                        .iter()
                        .find(|e| e.metadata.media_id == *id)
                        .cloned()
                        .ok_or_else(|| {
                            MediaError::Conflict(
                                "Reviewed identity has no evidence".into(),
                            )
                        })?,
                );
            }
        }
        let evidence_by_id: std::collections::HashMap<_, _> = evidence
            .iter()
            .map(|item| (item.metadata.media_id, item))
            .collect();
        if ids.iter().any(|id| !evidence_by_id.contains_key(id)) {
            return Err(MediaError::Conflict(
                "Reviewed membership is outside this evaluation snapshot"
                    .into(),
            ));
        }
        let needs_rich_revalidation = policy
            != ReviewedEvidencePolicy::Refinement
            && (proposal
                .query_plan
                .as_ref()
                .is_some_and(|plan| plan.version >= 2)
                || evidence.iter().any(|item| {
                    item.details
                        .as_ref()
                        .and_then(|details| {
                            details.structured_metadata.as_ref()
                        })
                        .is_some()
                }));
        // Only persisted server refinement authority can retain a choice
        // outside the candidate expression. Ordinary request pins and typed
        // plan edits keep their existing query validation.
        let retained_refinement_ids = if policy == ReviewedEvidencePolicy::Save
        {
            let stored = sqlx::query!("SELECT refinement,comparison FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2", proposal.id, corpus.account_id())
                .fetch_one(&mut *connection).await?;
            require_context_pipelines(
                stored.refinement.as_ref(),
                stored.comparison.as_ref(),
            )?;
            match stored
                .refinement
                .map(serde_json::from_value::<DiscoveryStoredRefinementContext>)
                .transpose()?
            {
                Some(DiscoveryStoredRefinementContext::Legacy(context)) => {
                    context.retained_media_ids
                }
                Some(DiscoveryStoredRefinementContext::PlanEdit(_)) => {
                    Vec::new()
                }
                None => stored
                    .comparison
                    .map(serde_json::from_value::<DiscoveryComparisonContext>)
                    .transpose()?
                    .and_then(|context| context.retained_order)
                    .map(|context| context.retained_media_ids)
                    .unwrap_or_default(),
            }
        } else {
            Vec::new()
        };
        if needs_rich_revalidation {
            // The caller already fences canonical media tables. Rich snapshots
            // need the same transaction-long fence before publishing membership.
            sqlx::query!("LOCK TABLE media_metadata_snapshots IN SHARE MODE")
                .execute(&mut *connection)
                .await?;
        }
        for chunk in ids.chunks(256) {
            let current = self
                .evidence_for_ids_in_transaction(
                    connection,
                    corpus,
                    &proposal.request.library_ids,
                    chunk,
                    false,
                )
                .await?;
            let rich_current = if needs_rich_revalidation {
                super::super::query_expression::query_metadata_for_ids_in_connection(
                    connection, corpus, chunk,
                ).await?
            } else {
                Vec::new()
            };
            for id in chunk {
                let original = evidence_by_id[id];
                if !current.iter().any(|i|i.evidence.metadata.media_id==*id && i.evidence.metadata_hash==original.metadata_hash && crate::application::intelligence_runtime::semantic_discovery::matches_hard_filters(proposal.eligibility.as_ref().map(|e|&e.filters).unwrap_or(&proposal.request.filters),&i.evidence.metadata)) {
                    return Err(MediaError::Conflict("Reviewed metadata, authorization, availability or hard filters changed; prepare again".into()));
                }
                if needs_rich_revalidation {
                    revalidate_rich_reviewed_evidence(
                        proposal,
                        original,
                        rich_current
                            .iter()
                            .find(|(media_id, _)| media_id == id)
                            .map(|(_, metadata)| metadata),
                        policy == ReviewedEvidencePolicy::Save
                            && !retained_refinement_ids.contains(id),
                    )?;
                }
            }
        }
        Ok(evidence)
    }
    pub async fn considered_page(
        &self,
        corpus: &AuthorizedCorpus,
        proposal_id: Uuid,
        request: DiscoveryConsideredPageRequest,
    ) -> Result<DiscoveryConsideredPage> {
        if !(1..=96).contains(&request.page_size) {
            return Err(MediaError::InvalidMedia(
                "Considered page size must be 1 to 96".into(),
            ));
        }
        let operation =
            self.operation_for_proposal(corpus, proposal_id).await?;
        let proposal = operation.record.proposal.ok_or_else(|| {
            MediaError::Conflict("Discovery evaluation is not complete".into())
        })?;
        let snapshot = proposal.evaluation.as_ref().ok_or_else(|| {
            MediaError::InvalidMedia(
                "This historical proposal has no considered snapshot".into(),
            )
        })?;
        let sort = match request.sort {
            DiscoveryConsideredSort::Relevance => "relevance",
            DiscoveryConsideredSort::Title => "title",
            DiscoveryConsideredSort::Year => "year",
        };
        let prefix = format!("{}.{sort}.", snapshot.revision);
        let offset=match request.cursor {None=>0,Some(cursor)=>cursor.strip_prefix(&prefix).and_then(|s|s.parse::<usize>().ok()).filter(|offset|*offset<=snapshot.evaluated_count).ok_or_else(||MediaError::Conflict("Considered cursor belongs to a different evidence revision or sort".into()))?};
        let rows = self
            .evaluated_window(
                proposal_id,
                offset,
                request.page_size,
                request.sort,
            )
            .await?;
        let ids: Vec<_> =
            rows.iter().map(|c| c.evidence.metadata.media_id).collect();
        let mut tx = self.pool.begin().await?;
        self.revalidate_reviewed_in_transaction(
            &mut tx,
            corpus,
            &proposal,
            &ids,
            Some(&snapshot.revision),
        )
        .await?;
        tx.commit().await?;
        let mut items = Vec::new();
        for candidate in rows {
            let evidence = candidate.evidence;
            let id = evidence.metadata.media_id;
            let card = Some(self.card_for_id(corpus, &id).await?);
            items.push(DiscoveryConsideredCandidate {
                matched_filter_facts: evidence
                    .details
                    .as_ref()
                    .map(|d| d.matched_filter_facts.clone())
                    .unwrap_or_default(),
                deterministic_match: evidence
                    .details
                    .as_ref()
                    .is_some_and(|d| d.deterministic_match),
                media_id: id,
                title: evidence.metadata.title,
                year: evidence.metadata.year,
                card,
                evidence_hash: candidate.evidence_hash,
                estimated_match_probability: candidate
                    .judgment
                    .as_ref()
                    .and_then(|j| j.match_probability),
                classified: candidate.judgment.is_some(),
                judgment: candidate.judgment,
                inspected: candidate.inspected,
                selected: candidate.selected,
                uncertain: candidate.uncertain,
                rank: candidate.rank,
            });
        }
        // Check live authority again after card hydration; a persisted run read
        // alone cannot detect a revocation concurrent with this request.
        let mut tx = self.pool.begin().await?;
        self.revalidate_reviewed_in_transaction(
            &mut tx,
            corpus,
            &proposal,
            &ids,
            Some(&snapshot.revision),
        )
        .await?;
        tx.commit().await?;
        let next = offset + items.len();
        Ok(DiscoveryConsideredPage {
            version: 1,
            proposal_id,
            proposal_revision: operation.proposal_revision.ok_or_else(
                || MediaError::Conflict("Proposal revision unavailable".into()),
            )?,
            evidence_revision: snapshot.revision.clone(),
            items,
            next_cursor: (next < snapshot.evaluated_count)
                .then(|| format!("{prefix}{next}")),
            total: snapshot.evaluated_count,
        })
    }
    pub async fn cached_research(
        &self,
        evidence: &DiscoveryEvidence,
        query_hash: &str,
    ) -> Result<Option<Vec<DiscoveryResearchSource>>> {
        let row=sqlx::query!("SELECT sources FROM semantic_discovery_research_cache WHERE media_kind=$1 AND media_id=$2 AND metadata_hash=$3 AND query_hash=$4 AND retrieved_at>now()-interval '30 days'",kind(evidence.metadata.media_id),evidence.metadata.media_id.as_uuid(),evidence.metadata_hash,query_hash).fetch_optional(&self.pool).await?;
        row.map(|r| serde_json::from_value(r.sources).map_err(Into::into))
            .transpose()
    }
    pub async fn cache_research(
        &self,
        evidence: &DiscoveryEvidence,
        query_hash: &str,
        sources: &[DiscoveryResearchSource],
    ) -> Result<()> {
        sqlx::query!("INSERT INTO semantic_discovery_research_cache(media_kind,media_id,metadata_hash,query_hash,sources) VALUES($1,$2,$3,$4,$5) ON CONFLICT(media_kind,media_id,metadata_hash,query_hash) DO UPDATE SET sources=EXCLUDED.sources,retrieved_at=now()",kind(evidence.metadata.media_id),evidence.metadata.media_id.as_uuid(),evidence.metadata_hash,query_hash,serde_json::to_value(sources)?).execute(&self.pool).await?;
        Ok(())
    }
}

impl SemanticDiscoveryRepository {
    /// Load complete structured provider evidence. A missing snapshot remains
    /// explicitly incomplete; it never receives a blanket semantic-negative label.
    pub async fn attach_catalog_details(
        &self,
        items: &mut [CorpusWindowItem],
    ) -> Result<()> {
        use crate::database::repository_ports::tmdb_metadata::load_metadata_snapshot;
        use crate::query::expression::{
            QueryField, QueryMetadata, QueryValue, metadata_from_snapshot,
        };
        for item in items {
            let id = item.evidence.metadata.media_id;
            let payload: Option<serde_json::Value> =
                load_metadata_snapshot(&self.pool, kind(id), *id.as_uuid())
                    .await?;
            let mut missing = Vec::new();
            let mut metadata = match payload.as_ref() {
                Some(payload) => metadata_from_snapshot(kind(id), payload)
                    .map_err(|error| {
                        MediaError::InvalidMedia(error.to_string())
                    })?,
                None => {
                    missing.push(
                        "complete_catalog_metadata_not_fetched".to_owned(),
                    );
                    QueryMetadata::default()
                }
            };
            let row = &item.evidence.metadata;
            metadata.known(
                QueryField::MediaKind,
                vec![QueryValue::Text(kind(id).into())],
            );
            metadata.known(
                QueryField::Title,
                vec![QueryValue::Text(row.title.clone())],
            );
            if !metadata.fields.contains_key(&QueryField::ReleaseYear)
                && let Some(year) = row.year
            {
                metadata.observed(
                    QueryField::ReleaseYear,
                    vec![QueryValue::Integer(year.into())],
                );
            }
            if !metadata.fields.contains_key(&QueryField::Description)
                && let Some(summary) = &row.summary
            {
                metadata.observed(
                    QueryField::Description,
                    vec![QueryValue::Text(summary.clone())],
                );
            }
            if !metadata.fields.contains_key(&QueryField::Genre) {
                metadata.observed(
                    QueryField::Genre,
                    row.genres.iter().cloned().map(QueryValue::Text).collect(),
                );
            }
            let keywords = metadata
                .fields
                .get(&QueryField::Keyword)
                .map(|known| {
                    known
                        .values
                        .iter()
                        .filter_map(|value| match value {
                            QueryValue::Text(text) => Some(text.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            item.evidence.details = Some(DiscoveryEvidenceDetails {
                version: 2,
                credits: Vec::new(),
                keywords,
                structured_metadata: Some(metadata),
                missing_information: missing,
                ..Default::default()
            });
        }
        Ok(())
    }
}

impl SemanticDiscoveryRepository {
    pub async fn considered_identities(
        &self,
        corpus: &AuthorizedCorpus,
        proposal_id: Uuid,
        ids: &[MediaID],
    ) -> Result<DiscoveryConsideredPage> {
        if ids.is_empty()
            || ids.len() > 48
            || !crate::application::discovery_refinement::unique_works(ids)
        {
            return Err(MediaError::InvalidMedia(
                "Snapshot lookup requires 1 to 48 distinct top-level works"
                    .into(),
            ));
        }
        let operation =
            self.operation_for_proposal(corpus, proposal_id).await?;
        let proposal = operation.record.proposal.ok_or_else(|| {
            MediaError::Conflict("Discovery evaluation is not complete".into())
        })?;
        let snapshot = proposal.evaluation.as_ref().ok_or_else(|| {
            MediaError::InvalidMedia(
                "This proposal has no evaluated snapshot".into(),
            )
        })?;
        let mut tx = self.pool.begin().await?;
        self.revalidate_reviewed_in_transaction(
            &mut tx,
            corpus,
            &proposal,
            ids,
            Some(&snapshot.revision),
        )
        .await?;
        tx.commit().await?;
        let rows = self.evaluated_for_ids(proposal_id, ids).await?;
        let mut items = Vec::new();
        for id in ids {
            let candidate = rows
                .iter()
                .find(|c| c.evidence.metadata.media_id == *id)
                .ok_or_else(|| {
                    MediaError::Conflict(
                        "Requested work is outside the evaluated snapshot"
                            .into(),
                    )
                })?;
            items.push(DiscoveryConsideredCandidate {
                matched_filter_facts: candidate
                    .evidence
                    .details
                    .as_ref()
                    .map(|d| d.matched_filter_facts.clone())
                    .unwrap_or_default(),
                deterministic_match: candidate
                    .evidence
                    .details
                    .as_ref()
                    .is_some_and(|d| d.deterministic_match),
                media_id: *id,
                title: candidate.evidence.metadata.title.clone(),
                year: candidate.evidence.metadata.year,
                card: Some(self.card_for_id(corpus, id).await?),
                evidence_hash: candidate.evidence_hash.clone(),
                judgment: candidate.judgment.clone(),
                estimated_match_probability: candidate
                    .judgment
                    .as_ref()
                    .and_then(|j| j.match_probability),
                classified: candidate.judgment.is_some(),
                inspected: candidate.inspected,
                selected: candidate.selected,
                uncertain: candidate.uncertain,
                rank: candidate.rank,
            });
        }
        let mut tx = self.pool.begin().await?;
        self.revalidate_reviewed_in_transaction(
            &mut tx,
            corpus,
            &proposal,
            ids,
            Some(&snapshot.revision),
        )
        .await?;
        tx.commit().await?;
        Ok(DiscoveryConsideredPage {
            version: 1,
            proposal_id,
            proposal_revision: operation.proposal_revision.ok_or_else(
                || MediaError::Conflict("Proposal revision unavailable".into()),
            )?,
            evidence_revision: snapshot.revision.clone(),
            items,
            next_cursor: None,
            total: snapshot.evaluated_count,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewedEvidencePolicy {
    Frozen,
    Save,
    Refinement,
}

/// Save uses the exact server-owned evidence projection, without new inference.
fn revalidate_rich_reviewed_evidence(
    proposal: &DiscoveryProposal,
    original: &DiscoveryEvidence,
    current: Option<&crate::query::expression::QueryMetadata>,
    enforce_query: bool,
) -> Result<()> {
    use crate::query::expression::QueryField;
    let plan = proposal
        .query_plan
        .as_ref()
        .filter(|plan| plan.version >= 2);
    let details = original.details.as_ref();
    let original_metadata =
        details.and_then(|details| details.structured_metadata.as_ref());
    if plan.is_none() && original_metadata.is_none() {
        return Ok(());
    }
    let mut current = current.cloned().ok_or_else(|| MediaError::Conflict(
        "Reviewed structured metadata is no longer authorized or available; prepare again".into(),
    ))?;
    if !proposal.request.use_watch_history {
        current.fields.remove(&QueryField::WatchStatus);
    }
    if original_metadata != Some(&current) {
        return Err(MediaError::Conflict(
            "Reviewed structured metadata or completeness changed; prepare again".into(),
        ));
    }
    if let Some(plan) = plan.filter(|_| enforce_query) {
        let logic = plan.logic.as_ref().ok_or_else(|| {
            MediaError::Conflict(
                "Reviewed query logic is missing; prepare again".into(),
            )
        })?;
        let evaluation = logic.evaluate(&current, &Default::default());
        if !logic.has_supported_deterministic_branch(&current)
            || ((plan.semantic_criteria.is_empty()
                || details.is_some_and(|details| details.deterministic_match))
                && !evaluation.deterministic_match)
        {
            return Err(MediaError::Conflict(
                "Reviewed work no longer satisfies a complete deterministic query branch; prepare again".into(),
            ));
        }
    }
    Ok(())
}
