//! Authenticated rule collections are current projections, not prerequisites on
//! a separately refreshed materialization. Never persist a caller's filtered
//! membership into the legacy global materialization cache.
use super::*;
use crate::database::repository_ports::content_access::ContentAccessRepository;

/// A published watch filter means "my watch state" to each reader. Never
/// fetch another user's progress or persist a reader's rewritten predicate.
pub(super) fn reader_rule(
    mut rule: DynamicCollectionRule,
    reader: Uuid,
) -> DynamicCollectionRule {
    use crate::api::types::collections::{
        CollectionRulePredicate as P, CollectionRuleValue as V,
    };
    fn bind(predicate: &mut P, reader: Uuid) {
        match predicate {
            P::All { clauses } | P::Any { clauses } => {
                for clause in clauses {
                    bind(clause, reader);
                }
            }
            P::Not { clause } => bind(clause, reader),
            P::Field {
                value: V::WatchStatus(watch),
                ..
            } => watch.user_id = reader,
            P::Field {
                value: V::WatchProgress(watch),
                ..
            } => watch.user_id = reader,
            P::Field { .. } => {}
        }
    }
    bind(&mut rule.predicate, reader);
    // Watch-based sorts carry the same account binding as predicates.
    // Resolve both in the same scope, including rules with only a sort.
    for key in &mut rule.sort.keys {
        if key.user_id.is_some() {
            key.user_id = Some(reader);
        }
    }
    rule
}

impl PostgresCollectionRepository {
    async fn check_rule_read_authority(&self) -> Result<()> {
        let Some(corpus) = &self.corpus else {
            return Ok(());
        };
        let current =
            super::super::content_access::PostgresContentAccessRepository::new(
                self.pool.clone(),
            )
            .resolve_corpus(corpus.account_id())
            .await?;
        if current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(MediaError::Conflict(
                "collection_authority_changed".into(),
            ));
        }
        Ok(())
    }

    pub(super) async fn evaluate_current_rules(
        &self,
        summaries: &[CollectionSummary],
    ) -> Result<HashMap<CollectionId, DynamicCollectionEvaluation>> {
        let Some(corpus) = &self.corpus else {
            return Ok(HashMap::new());
        };
        let ids: Vec<_> = summaries
            .iter()
            .filter(|s| Self::kind_uses_dynamic_materialization(s.kind))
            .map(|s| s.identity.id.0)
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        self.check_rule_read_authority().await?;
        let rows: Vec<(Uuid, Value)> = sqlx::query!(
            "SELECT collection_id,rule_json FROM collection_dynamic_rules WHERE collection_id=ANY($1) AND enabled ORDER BY collection_id",
            &ids
        ).fetch_all(&self.pool).await?
        .into_iter()
        .map(|r| (r.collection_id, r.rule_json))
        .collect();
        let rules = rows
            .iter()
            .map(|(_, value)| {
                let rule = Self::from_json(value.clone(), "collection rule")?;
                Ok(reader_rule(rule, corpus.account_id()))
            })
            .collect::<Result<Vec<_>>>()?;
        let evaluations =
            DynamicCollectionEvaluator::authorized(&self.pool, corpus)
                .evaluate_authorized_batch(&rules)
                .await?;
        // Definitions and authority can change while candidate evaluation runs.
        // Reject that read rather than label new membership with an old revision.
        let after: Vec<(Uuid, i64, Value)> = sqlx::query!(
            "SELECT cd.id,cd.revision,r.rule_json FROM collection_definitions cd JOIN collection_dynamic_rules r ON r.collection_id=cd.id WHERE cd.id=ANY($1) AND cd.deleted_at IS NULL AND r.enabled",
            &ids
        ).fetch_all(&self.pool).await?
        .into_iter()
        .map(|r| (r.id, r.revision, r.rule_json))
        .collect();
        for (id, rule) in &rows {
            let expected = summaries
                .iter()
                .find(|s| s.identity.id.0 == *id)
                .expect("requested rule");
            if !after.iter().any(|(current_id, revision, current_rule)| {
                current_id == id
                    && *revision as u64 == expected.version.revision
                    && current_rule == rule
            }) {
                return Err(MediaError::Conflict(
                    "collection_definition_changed".into(),
                ));
            }
        }
        self.check_rule_read_authority().await?;
        Ok(rows
            .into_iter()
            .zip(evaluations)
            .map(|((id, _), evaluation)| (CollectionId(id), evaluation))
            .collect())
    }

    pub(super) fn current_rule_items(
        summary: &CollectionSummary,
        evaluation: DynamicCollectionEvaluation,
        request: ListCollectionItemsRequest,
        mode: CollectionReadMode,
    ) -> Result<ListCollectionItemsResponse> {
        let offset = parse_collection_cursor(request.page.cursor.as_deref())?;
        let limit = clamp_collection_page_limit(request.page.limit);
        let mut items: Vec<_> = evaluation
            .items
            .into_iter()
            .filter(|item| match request.availability {
                Some(status) => item.member.availability.status == status,
                None => mode.exposes_preserved_membership() || item.visible,
            })
            .map(|item| item.member)
            .collect();
        for (position, item) in items.iter_mut().enumerate() {
            item.position = position as u32;
        }
        let total = items.len();
        Ok(ListCollectionItemsResponse {
            collection_id: summary.identity.id,
            items: items
                .into_iter()
                .skip(offset)
                .take(limit as usize)
                .collect(),
            page: page_info_for_materialized_slice(offset, limit, total),
            materialization: CollectionMaterializationStatus {
                state: CollectionMaterializationState::Ready,
                item_count: evaluation.visible_count,
                total_count: evaluation.total_count,
                visible_count: evaluation.visible_count,
                rule_hash: Some(evaluation.rule_hash),
                generated_at: Some(Utc::now()),
                ..Default::default()
            },
            version: summary.version.clone(),
        })
    }
}
