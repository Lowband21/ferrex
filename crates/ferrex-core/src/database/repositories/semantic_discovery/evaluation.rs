//! Persisted, identity-bound evaluated corpus. Paging never invokes a model.
use super::*;
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::HashSet;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EvaluatedCandidate {
    pub evidence: DiscoveryEvidence,
    pub evidence_hash: String,
    pub judgment: Option<DiscoveryClassifierJudgment>,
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
fn decode(row: sqlx::postgres::PgRow) -> Result<EvaluatedCandidate> {
    Ok(EvaluatedCandidate {
        evidence: serde_json::from_value(row.try_get("evidence")?)?,
        evidence_hash: row.try_get("evidence_hash")?,
        judgment: row
            .try_get::<Option<serde_json::Value>, _>("judgment")?
            .map(serde_json::from_value)
            .transpose()?,
        lexical_rank: row.try_get("lexical_rank")?,
        inspected: row.try_get("inspected")?,
        selected: row.try_get("selected")?,
        uncertain: row.try_get("uncertain")?,
        rank: usize::try_from(
            row.try_get::<Option<i64>, _>("relevance_rank")?
                .unwrap_or(0),
        )
        .unwrap_or(0),
    })
}
impl SemanticDiscoveryRepository {
    pub async fn begin_evaluation(
        &self,
        proposal_id: Uuid,
        plan: &DiscoveryQueryPlan,
    ) -> Result<String> {
        let revision = canonical_hash(plan)?;
        sqlx::query("INSERT INTO semantic_discovery_evaluations(proposal_id,version,query_plan,query_plan_revision) VALUES($1,1,$2,$3)")
            .bind(proposal_id).bind(serde_json::to_value(plan)?).bind(&revision).execute(&self.pool).await?;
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
        let updated=sqlx::query("INSERT INTO semantic_discovery_evaluated_candidates(proposal_id,media_kind,media_id,evidence,evidence_hash,judgment,lexical_rank,match_probability,inspected,selected,uncertain) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11 WHERE EXISTS(SELECT 1 FROM semantic_discovery_evaluations WHERE proposal_id=$1 AND NOT finalized) ON CONFLICT(proposal_id,media_kind,media_id) DO UPDATE SET evidence=EXCLUDED.evidence,evidence_hash=EXCLUDED.evidence_hash,judgment=EXCLUDED.judgment,lexical_rank=EXCLUDED.lexical_rank,match_probability=EXCLUDED.match_probability,inspected=EXCLUDED.inspected,selected=EXCLUDED.selected,uncertain=EXCLUDED.uncertain WHERE EXISTS(SELECT 1 FROM semantic_discovery_evaluations WHERE proposal_id=$1 AND NOT finalized)")
            .bind(proposal_id).bind(kind(candidate.evidence.metadata.media_id)).bind(candidate.evidence.metadata.media_id.as_uuid())
            .bind(serde_json::to_value(&candidate.evidence)?).bind(&candidate.evidence_hash).bind(candidate.judgment.as_ref().map(serde_json::to_value).transpose()?)
            .bind(candidate.lexical_rank).bind(probability).bind(candidate.inspected).bind(candidate.selected).bind(candidate.uncertain).execute(&self.pool).await?;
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
            DiscoveryConsideredSort::Relevance => {
                "match_probability DESC NULLS LAST, lexical_rank DESC,media_kind,media_id"
            }
            DiscoveryConsideredSort::Title => {
                "lower(evidence->'metadata'->>'title'),media_kind,media_id"
            }
            DiscoveryConsideredSort::Year => {
                "(evidence->'metadata'->>'year')::integer DESC NULLS LAST,media_kind,media_id"
            }
        };
        let rows=sqlx::query(&format!("SELECT * FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 ORDER BY {ordering} OFFSET $2 LIMIT $3"))
            .bind(proposal_id).bind(i64::try_from(offset).map_err(|_|MediaError::InvalidMedia("Invalid candidate cursor".into()))?).bind(i64::try_from(limit.clamp(1,256)).unwrap()).fetch_all(&self.pool).await?;
        rows.into_iter().map(decode).collect()
    }
    pub async fn evaluated_for_ids(
        &self,
        proposal_id: Uuid,
        ids: &[MediaID],
    ) -> Result<Vec<EvaluatedCandidate>> {
        let ids: Vec<_> = ids.iter().map(|id| *id.as_uuid()).collect();
        let rows=sqlx::query("SELECT * FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND media_id=ANY($2)").bind(proposal_id).bind(ids).fetch_all(&self.pool).await?;
        rows.into_iter().map(decode).collect()
    }
    pub async fn mark_inspected(
        &self,
        proposal_id: Uuid,
        ids: &[MediaID],
    ) -> Result<()> {
        let ids: Vec<_> = ids.iter().map(|id| *id.as_uuid()).collect();
        sqlx::query("UPDATE semantic_discovery_evaluated_candidates SET inspected=true WHERE proposal_id=$1 AND media_id=ANY($2) AND EXISTS(SELECT 1 FROM semantic_discovery_evaluations WHERE proposal_id=$1 AND NOT finalized)")
            .bind(proposal_id).bind(ids).execute(&self.pool).await?;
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
        let locked=sqlx::query("SELECT finalized FROM semantic_discovery_evaluations WHERE proposal_id=$1 FOR UPDATE").bind(proposal_id).fetch_one(&mut *tx).await?;
        if locked.try_get::<bool, _>("finalized")? {
            return Err(MediaError::Conflict(
                "Evaluation snapshot already finalized".into(),
            ));
        }
        let selected: Vec<_> =
            choices.iter().map(|c| *c.media_id.as_uuid()).collect();
        sqlx::query("UPDATE semantic_discovery_evaluated_candidates SET selected=(media_id=ANY($2)) WHERE proposal_id=$1").bind(proposal_id).bind(selected).execute(&mut *tx).await?;
        sqlx::query("WITH ranks AS (SELECT media_kind,media_id,row_number() OVER(ORDER BY match_probability DESC NULLS LAST,lexical_rank DESC,media_kind,media_id) AS rank FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1) UPDATE semantic_discovery_evaluated_candidates c SET relevance_rank=r.rank FROM ranks r WHERE c.proposal_id=$1 AND c.media_kind=r.media_kind AND c.media_id=r.media_id").bind(proposal_id).execute(&mut *tx).await?;
        let mut hash = Sha256::new();
        hash.update(plan_revision.as_bytes());
        let mut after: Option<(String, Uuid)> = None;
        let mut count = 0usize;
        let mut classified = 0;
        let mut inspected = 0;
        loop {
            let rows=sqlx::query("SELECT * FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND ($2::text IS NULL OR (media_kind,media_id)>($2,$3::uuid)) ORDER BY media_kind,media_id LIMIT 256")
                .bind(proposal_id).bind(after.as_ref().map(|a|a.0.as_str())).bind(after.as_ref().map(|a|a.1)).fetch_all(&mut *tx).await?;
            let done = rows.len() < 256;
            for row in rows {
                after = Some((
                    row.try_get("media_kind")?,
                    row.try_get("media_id")?,
                ));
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
        sqlx::query("UPDATE semantic_discovery_evaluations SET finalized=true,revision=$2,finalized_at=now() WHERE proposal_id=$1").bind(proposal_id).bind(&revision).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(DiscoveryEvaluationSnapshot {
            version: 1,
            revision,
            query_plan_revision: plan_revision,
            evaluated_count: count,
            classified_count: classified,
            inspected_count: inspected,
            complete,
            partial_reason,
        })
    }
    /// Validates every reviewed identity within the Save transaction, including
    /// manually added evaluated candidates that the selector never inspected.
    pub async fn revalidate_reviewed_in_transaction(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        proposal: &DiscoveryProposal,
        ids: &[MediaID],
        evidence_revision: Option<&str>,
    ) -> Result<Vec<DiscoveryEvidence>> {
        if !crate::application::discovery_refinement::unique_works(ids) {
            return Err(MediaError::InvalidMedia(
                "Reviewed identities must be distinct top-level works".into(),
            ));
        }
        let mut evidence = Vec::new();
        if let Some(snapshot) = &proposal.evaluation {
            if evidence_revision != Some(snapshot.revision.as_str()) {
                return Err(MediaError::Conflict(
                    "Reviewed evidence revision changed".into(),
                ));
            }
            let stored=sqlx::query("SELECT revision,finalized FROM semantic_discovery_evaluations WHERE proposal_id=$1").bind(proposal.id).fetch_one(&mut *connection).await?;
            if stored.try_get::<Option<String>, _>("revision")?.as_deref()
                != Some(snapshot.revision.as_str())
                || !stored.try_get::<bool, _>("finalized")?
            {
                return Err(MediaError::Conflict(
                    "Evaluation snapshot is unavailable".into(),
                ));
            }
            for chunk in ids.chunks(256) {
                let uuids: Vec<_> =
                    chunk.iter().map(|id| *id.as_uuid()).collect();
                let rows=sqlx::query("SELECT * FROM semantic_discovery_evaluated_candidates WHERE proposal_id=$1 AND media_id=ANY($2)").bind(proposal.id).bind(uuids).fetch_all(&mut *connection).await?;
                for row in rows {
                    let candidate = decode(row)?;
                    if canonical_hash(&candidate.evidence)?
                        != candidate.evidence_hash
                    {
                        return Err(MediaError::Conflict(
                            "Persisted evidence integrity changed".into(),
                        ));
                    }
                    evidence.push(candidate.evidence);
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
        if ids
            .iter()
            .any(|id| !evidence.iter().any(|e| e.metadata.media_id == *id))
        {
            return Err(MediaError::Conflict(
                "Reviewed membership is outside this evaluation snapshot"
                    .into(),
            ));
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
            for id in chunk {
                let original = evidence
                    .iter()
                    .find(|e| e.metadata.media_id == *id)
                    .unwrap();
                if !current.iter().any(|i|i.evidence.metadata.media_id==*id && i.evidence.metadata_hash==original.metadata_hash && crate::application::intelligence_runtime::semantic_discovery::matches_hard_filters(proposal.eligibility.as_ref().map(|e|&e.filters).unwrap_or(&proposal.request.filters),&i.evidence.metadata)) {
                    return Err(MediaError::Conflict("Reviewed metadata, authorization, availability or hard filters changed; prepare again".into()));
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
        // Revalidate after hydration as well; no delayed page may cross revocation.
        self.read(corpus, proposal_id).await?;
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
        let row=sqlx::query("SELECT sources FROM semantic_discovery_research_cache WHERE media_kind=$1 AND media_id=$2 AND metadata_hash=$3 AND query_hash=$4 AND retrieved_at>now()-interval '30 days'").bind(kind(evidence.metadata.media_id)).bind(evidence.metadata.media_id.as_uuid()).bind(&evidence.metadata_hash).bind(query_hash).fetch_optional(&self.pool).await?;
        row.map(|r| {
            serde_json::from_value(r.get("sources")).map_err(Into::into)
        })
        .transpose()
    }
    pub async fn cache_research(
        &self,
        evidence: &DiscoveryEvidence,
        query_hash: &str,
        sources: &[DiscoveryResearchSource],
    ) -> Result<()> {
        sqlx::query("INSERT INTO semantic_discovery_research_cache(media_kind,media_id,metadata_hash,query_hash,sources) VALUES($1,$2,$3,$4,$5) ON CONFLICT(media_kind,media_id,metadata_hash,query_hash) DO UPDATE SET sources=EXCLUDED.sources,retrieved_at=now()")
            .bind(kind(evidence.metadata.media_id)).bind(evidence.metadata.media_id.as_uuid()).bind(&evidence.metadata_hash).bind(query_hash).bind(serde_json::to_value(sources)?).execute(&self.pool).await?;
        Ok(())
    }
}
