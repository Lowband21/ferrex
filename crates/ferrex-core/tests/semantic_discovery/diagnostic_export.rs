//! Frozen evidence access never dispatches, repairs or mutates persisted state.
use super::*;
use ferrex_core::application::lab_selection::canonical_hash;

async fn stored_state(pool: &PgPool, id: Uuid) -> Value {
    let run: Value = sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM semantic_discovery_runs r WHERE id=$1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap();
    let evaluation: Value = sqlx::query_scalar("SELECT to_jsonb(e) FROM semantic_discovery_evaluations e WHERE proposal_id=$1").bind(id).fetch_one(pool).await.unwrap();
    let rows: Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(c) ORDER BY media_kind,media_id) FROM semantic_discovery_evaluated_candidates c WHERE proposal_id=$1").bind(id).fetch_one(pool).await.unwrap();
    json!({"run":run,"evaluation":evaluation,"rows":rows})
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn diagnostic_export_is_frozen_scoped_paginated_and_read_only(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 7).await;
    let other = fixture(&pool, 2).await;
    f.corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickAll]);
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let proposal = runtime.execute_discovery(prepared).await.unwrap();
    let revision = proposal.evaluation.as_ref().unwrap().revision.clone();
    let mut query = DiscoveryEvidenceExportRequest {
        export_id: Uuid::new_v4(),
        evaluation_revision: revision.clone(),
        offset: 0,
        limit: 4,
    };
    let before = stored_state(&pool, proposal.id).await;
    let calls = (
        provider
            .classifications
            .load(std::sync::atomic::Ordering::SeqCst),
        provider
            .researches
            .load(std::sync::atomic::Ordering::SeqCst),
    );
    let mut ids = Vec::new();
    loop {
        let page = f
            .repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .unwrap();
        assert_eq!(page.total, 7);
        assert_eq!(page.evaluation.revision, revision);
        assert_eq!(
            canonical_hash(&page.query_plan).unwrap(),
            page.evaluation.query_plan_revision
        );
        let encoded = serde_json::to_value(&page).unwrap();
        for (item, json) in
            page.items.iter().zip(encoded["items"].as_array().unwrap())
        {
            assert_eq!(
                canonical_hash(&item.evidence).unwrap(),
                item.evidence_hash
            );
            assert!(
                json.get("judgment").is_none()
                    && json.get("judgment_history").is_none()
            );
            let stored = before["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["evidence_hash"] == item.evidence_hash)
                .unwrap();
            assert_eq!(
                serde_json::to_value(&item.evidence).unwrap(),
                stored["evidence"]
            );
            ids.push(item.evidence.metadata.media_id);
        }
        match page.next_offset {
            Some(next) => query.offset = next,
            None => break,
        }
    }
    ids.sort_by_key(|id| *id.as_uuid());
    ids.dedup();
    assert_eq!(ids.len(), 7);
    query.offset = 7;
    assert!(
        f.repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        f.repository
            .diagnostic_evidence_export(&other.corpus, proposal.id, &query)
            .await
            .is_err()
    );
    query.evaluation_revision = "0".repeat(64);
    assert!(
        f.repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .is_err()
    );
    query.evaluation_revision = revision;
    query.limit = 5;
    assert!(
        f.repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .is_err()
    );
    assert_eq!(before, stored_state(&pool, proposal.id).await);
    assert_eq!(
        calls,
        (
            provider
                .classifications
                .load(std::sync::atomic::Ordering::SeqCst),
            provider
                .researches
                .load(std::sync::atomic::Ordering::SeqCst)
        )
    );
    // A snapshot changed between pages fails even when the request still names
    // the original proposal revision, including an empty terminal page.
    query.limit = 4;
    sqlx::query("UPDATE semantic_discovery_evaluations SET revision=$2 WHERE proposal_id=$1")
        .bind(proposal.id).bind("b".repeat(64)).execute(&pool).await.unwrap();
    let changed = stored_state(&pool, proposal.id).await;
    assert!(
        f.repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .is_err()
    );
    assert_eq!(changed, stored_state(&pool, proposal.id).await);
    // Failed unfinalized records must not trigger read()'s repair/finalization path.
    sqlx::query("UPDATE semantic_discovery_runs SET status='failed',proposal=proposal-'evaluation' WHERE id=$1").bind(proposal.id).execute(&pool).await.unwrap();
    sqlx::query("UPDATE semantic_discovery_evaluations SET finalized=false WHERE proposal_id=$1").bind(proposal.id).execute(&pool).await.unwrap();
    let interrupted = stored_state(&pool, proposal.id).await;
    query.limit = 4;
    assert!(
        f.repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .is_err()
    );
    assert_eq!(interrupted, stored_state(&pool, proposal.id).await);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn diagnostic_export_includes_negatives_unknowns_and_rejects_revoked_access(
    pool: PgPool,
) {
    let mut f = fixture(&pool, 8).await;
    f.request.pinned_media_ids.clear();
    f.request.filters.exclude_media_ids.clear();
    f.request.reference_media_ids.clear();
    f.request.prompt = "Character-focused dramas".into();
    f.request.pipeline.max_evaluated_candidates = 8;
    f.request.target_count = 8;
    let provider = ScriptedProvider::new(vec![Step::Plan, Step::PickNone]);
    let rows = f
        .repository
        .corpus_window(&f.corpus, &f.request.library_ids, None, false)
        .await
        .unwrap();
    for (index, item) in rows.iter().enumerate() {
        provider.classification_overrides.lock().unwrap().insert(
            item.evidence.metadata.media_id,
            typed_scripted_provider::ScriptedJudgment {
                aggregate_match: 0.1,
                aggregate_sufficient: index < 4,
                criterion_match: 0.1,
                criterion_sufficiency: if index < 4 { 0.9 } else { 0.1 },
            },
        );
    }
    let runtime = manager(&pool, provider.clone(), Duration::from_secs(120));
    let prepared = runtime
        .prepare_discovery(
            f.corpus.clone(),
            f.request.clone(),
            f.repository.clone(),
            f.access.clone(),
            None,
            false,
        )
        .await
        .unwrap();
    let proposal = runtime.execute_discovery(prepared).await.unwrap();
    assert!(proposal.choices.is_empty());
    let stored = f
        .repository
        .evaluated_window(proposal.id, 0, 8, DiscoveryConsideredSort::Title)
        .await
        .unwrap();
    assert_eq!(
        stored
            .iter()
            .filter(|r| r.judgment.as_ref().is_some_and(|j| j.raw["criteria"]
                [0]["evidence_sufficiency_probability"]
                == json!(0.9)))
            .count(),
        4
    );
    assert_eq!(
        stored
            .iter()
            .filter(|r| r.judgment.as_ref().is_some_and(|j| j.raw["criteria"]
                [0]["evidence_sufficiency_probability"]
                == json!(0.1)))
            .count(),
        4
    );
    assert!(
        stored.iter().all(|row| row
            .judgment
            .as_ref()
            .is_some_and(|j| j.evidence_sufficient.is_none())),
        "new contract preserves raw advice without server-derived support labels"
    );
    let before = stored_state(&pool, proposal.id).await;
    let mut query = DiscoveryEvidenceExportRequest {
        export_id: Uuid::new_v4(),
        evaluation_revision: proposal
            .evaluation
            .as_ref()
            .unwrap()
            .revision
            .clone(),
        offset: 0,
        limit: 4,
    };
    for offset in [0, 4] {
        query.offset = offset;
        let page = f
            .repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 4);
        for (item, original) in
            page.items.iter().zip(&stored[offset..offset + 4])
        {
            assert_eq!(item.evidence_hash, original.evidence_hash);
        }
    }
    assert_eq!(before, stored_state(&pool, proposal.id).await);
    f.access.update_policy(f.owner, f.owner,
        ferrex_core::api::types::content_access::UpdateContentAccessRequest {
            expected_revision: f.corpus.policy_revision(), all_libraries: false, library_ids: vec![],
        }).await.unwrap();
    assert!(
        f.repository
            .diagnostic_evidence_export(&f.corpus, proposal.id, &query)
            .await
            .is_err(),
        "stale authority must fail its live revalidation"
    );
    let current = f.access.resolve_corpus(f.owner).await.unwrap();
    assert!(
        f.repository
            .diagnostic_evidence_export(&current, proposal.id, &query)
            .await
            .is_err(),
        "fresh revoked authority cannot read historical evidence"
    );
    assert_eq!(before, stored_state(&pool, proposal.id).await);
}
