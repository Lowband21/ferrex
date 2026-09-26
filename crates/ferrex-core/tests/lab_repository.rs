//! Isolated PostgreSQL checks for durable authoring authority and atomic state.
use ferrex_core::{
    api::types::lab::*, application::lab_selection::*,
    database::repositories::lab::LabRepository,
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use sqlx::PgPool;
use uuid::Uuid;

async fn fixture(
    pool: &PgPool,
) -> anyhow::Result<(Uuid, Uuid, Recipe, CandidateCheckpoint)> {
    let owner = Uuid::new_v4();
    let other = Uuid::new_v4();
    for id in [owner, other] {
        sqlx::query("INSERT INTO users(id,username,display_name) VALUES ($1,$2,'Lab fixture')")
            .bind(id).bind(format!("lab-{id}")).execute(pool).await?;
    }
    let library = LibraryId(Uuid::new_v4());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES ($1,$2,'movies','{}')")
        .bind(library.0).bind(format!("Lab {library:?}")).execute(pool).await?;
    let snapshot = create_snapshot(
        owner,
        SnapshotCreateRequest {
            library_id: library,
            title: "Fixture".into(),
            rows: (0..4)
                .map(|i| SnapshotRow {
                    media_id: MediaID::Movie(MovieID(Uuid::new_v4())),
                    title: format!("Fixture {i}"),
                    year: Some(2000 + i),
                    genres: vec!["Drama".into()],
                    summary: Some("Synthetic fixture metadata".into()),
                    runtime_minutes: Some(90),
                    available: false,
                    synthetic_fields: vec!["title".into(), "summary".into()],
                })
                .collect(),
        },
    )?;
    let repo = LabRepository::new(pool.clone());
    repo.create_snapshot(owner, &snapshot).await?;
    let recipe = Recipe {
        id: Uuid::new_v4(),
        owner_id: owner,
        revision: 1,
        snapshot_id: snapshot.id,
        title: "Recipe".into(),
        intent: "Drama".into(),
        filters: HardFilters::default(),
        target_count: 2,
        alternate_count: 1,
        exact_movie_count: Some(2),
        policy: default_policy(),
    };
    repo.create_recipe(owner, &recipe).await?;
    let checkpoint = build_candidates(owner, &recipe, &snapshot)?;
    repo.create_candidates(owner, &checkpoint).await?;
    Ok((owner, other, recipe, checkpoint))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn lab_owner_revisions_and_immutable_evidence(
    pool: PgPool,
) -> anyhow::Result<()> {
    let (owner, other, recipe, checkpoint) = fixture(&pool).await?;
    let repo = LabRepository::new(pool.clone());
    assert!(repo.get_snapshot(other, recipe.snapshot_id).await.is_err());
    assert!(repo.get_recipe(other, recipe.id).await.is_err());
    assert!(repo.get_candidates(other, checkpoint.id).await.is_err());
    assert!(repo.list_recipes(other, 20, 0).await?.is_empty());
    let mut foreign = recipe.clone();
    foreign.id = Uuid::new_v4();
    foreign.owner_id = other;
    assert!(repo.create_recipe(other, &foreign).await.is_err());
    assert!(
        repo.get_recipe(other, foreign.id).await.is_err(),
        "failed version FK rolls back head"
    );
    let mut next = recipe.clone();
    next.revision = 2;
    next.intent = "Different intent".into();
    let (first, second) = tokio::join!(
        repo.update_recipe(owner, 1, &next),
        repo.update_recipe(owner, 1, &next)
    );
    assert_ne!(
        first.is_ok(),
        second.is_ok(),
        "exactly one optimistic update wins"
    );
    assert_eq!(
        repo.get_recipe_revision(owner, recipe.id, 1).await?.intent,
        recipe.intent
    );
    assert_eq!(repo.get_recipe(owner, recipe.id).await?.revision, 2);
    assert!(
        sqlx::query(
            "UPDATE lab_candidates SET payload='{}' WHERE owner_id=$1 AND id=$2"
        )
        .bind(owner)
        .bind(checkpoint.id)
        .execute(&pool)
        .await
        .is_err()
    );
    let mut forged = checkpoint.clone();
    forged.id = Uuid::new_v4();
    forged.rows[0].media.title = "Forged".into();
    assert!(repo.create_candidates(owner, &forged).await.is_err());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn lab_terminal_cas_and_canonical_acceptance(
    pool: PgPool,
) -> anyhow::Result<()> {
    let (owner, other, recipe, checkpoint) = fixture(&pool).await?;
    let repo = LabRepository::new(pool.clone());
    let request = ProposalCreateRequest {
        recipe_id: recipe.id,
        candidate_id: checkpoint.id,
        mode: ProposalMode::Deterministic,
        locked_refs: vec![checkpoint.rows[0].reference.clone()],
        excluded_refs: vec![],
    };
    let selection = deterministic_selection(
        owner,
        &recipe,
        &checkpoint,
        &request.locked_refs,
        &request.excluded_refs,
    )?;
    let succeeded = materialize_proposal(
        owner,
        &recipe,
        &checkpoint,
        &request,
        None,
        &selection,
    )?;
    let mut queued = succeeded.clone();
    queued.status = ProposalStatus::Queued;
    queued.items.clear();
    queued.alternates.clear();
    queued.selection_hash.clear();
    repo.insert_proposal(owner, &queued).await?;
    assert!(repo.accepted_selection(owner, queued.id).await.is_err());
    let mut cancelled = queued.clone();
    cancelled.status = ProposalStatus::Cancelled;
    let (success, cancel) = tokio::join!(
        repo.finish_proposal(owner, &succeeded),
        repo.finish_proposal(owner, &cancelled)
    );
    assert_ne!(success.is_ok(), cancel.is_ok());
    assert!(
        repo.finish_proposal(owner, &succeeded).await.is_err(),
        "terminal result cannot be overwritten"
    );
    assert!(repo.get_proposal(other, succeeded.id).await.is_err());
    let mut stored = succeeded.clone();
    stored.id = Uuid::new_v4();
    repo.insert_proposal(owner, &stored).await?;
    let accepted = repo.accepted_selection(owner, stored.id).await?;
    assert_eq!(
        accepted.media_ids,
        stored
            .items
            .iter()
            .map(|i| i.media.media_id)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        accepted.locked_media_ids,
        vec![checkpoint.rows[0].media.media_id]
    );
    let mut forged = stored.clone();
    forged.id = Uuid::new_v4();
    forged.items[0].media.title = "Forged metadata".into();
    forged.selection_hash = proposal_selection_hash(&forged)?;
    assert!(
        repo.insert_proposal(owner, &forged).await.is_err(),
        "self-consistent client hash cannot forge canonical metadata"
    );
    let mut unexecuted_model = stored.clone();
    unexecuted_model.id = Uuid::new_v4();
    unexecuted_model.mode = ProposalMode::ModelChoice;
    unexecuted_model.run_id = Some(Uuid::new_v4());
    assert!(
        repo.insert_proposal(owner, &unexecuted_model)
            .await
            .is_err(),
        "invented run UUID cannot establish model execution"
    );
    let run_id = unexecuted_model.run_id.unwrap();
    let audit = serde_json::json!({"request_metadata":{"lab_checkpoint":{
        "schema_version":1,"recipe_id":recipe.id,"recipe_revision":recipe.revision,
        "candidate_id":checkpoint.id,"candidate_hash":checkpoint.content_hash,
        "snapshot_hash":checkpoint.snapshot_hash,"selection_mode":"model_choice"
    }}});
    sqlx::query("INSERT INTO intelligence_runs(id,run_kind,status,library_id,user_id,metadata,finished_at) VALUES ($1,'recommend','succeeded',$2,$3,$4,now())")
        .bind(run_id).bind(accepted.library_id.0).bind(other).bind(&audit).execute(&pool).await?;
    assert!(
        repo.insert_proposal(owner, &unexecuted_model)
            .await
            .is_err(),
        "other owner's successful run cannot be adopted"
    );
    sqlx::query("UPDATE intelligence_runs SET user_id=$2 WHERE id=$1")
        .bind(run_id)
        .bind(owner)
        .execute(&pool)
        .await?;
    repo.insert_proposal(owner, &unexecuted_model).await?;
    assert_eq!(
        repo.accepted_selection(owner, unexecuted_model.id)
            .await?
            .media_ids,
        accepted.media_ids
    );
    sqlx::query("UPDATE intelligence_runs SET metadata='{}' WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await?;
    assert!(
        repo.accepted_selection(owner, unexecuted_model.id)
            .await
            .is_err(),
        "execution checkpoint evidence must remain verifiable"
    );
    let mut child = stored.clone();
    child.id = Uuid::new_v4();
    child.parent_id = Some(stored.id);
    repo.insert_proposal(owner, &child).await?;
    assert_eq!(
        repo.get_proposal(owner, child.id).await?.parent_id,
        Some(stored.id)
    );
    let mut unlocked = child.clone();
    unlocked.id = Uuid::new_v4();
    unlocked.locked_refs.clear();
    unlocked.selection_hash = proposal_selection_hash(&unlocked)?;
    assert!(
        repo.insert_proposal(owner, &unlocked).await.is_err(),
        "fork cannot discard inherited locks"
    );
    let feedback = Feedback {
        id: Uuid::new_v4(),
        owner_id: owner,
        request: FeedbackRequest {
            proposal_id: stored.id,
            compared_proposal_id: None,
            relevance: Some(4),
            cohesion: Some(4),
            preference: None,
            would_save: Some(true),
            keep_refs: vec![stored.items[0].reference.clone()],
            remove_refs: vec![],
            note: "Review fixture".into(),
        },
    };
    repo.insert_feedback(owner, &feedback).await?;
    assert!(
        repo.list_feedback(other, stored.id, 20, 0)
            .await?
            .is_empty()
    );
    assert_eq!(repo.list_feedback(owner, stored.id, 20, 0).await?.len(), 1);
    // No transcript row is required: durable proposal/checkpoint lineage is independent.
    assert_eq!(
        repo.get_candidates(owner, checkpoint.id)
            .await?
            .content_hash,
        checkpoint.content_hash
    );
    let snapshot = repo.get_snapshot(owner, recipe.snapshot_id).await?;
    sqlx::query("DELETE FROM libraries WHERE id=$1")
        .bind(snapshot.library_id.0)
        .execute(&pool)
        .await?;
    assert_eq!(
        repo.get_snapshot(owner, snapshot.id).await?.content_hash,
        snapshot.content_hash,
        "library removal retains private evidence"
    );
    assert!(
        repo.accepted_selection(owner, stored.id).await.is_err(),
        "detached evidence cannot authorize adoption"
    );
    // Existing user deletion must remove the complete owner graph atomically.
    sqlx::query("DELETE FROM users WHERE id=$1")
        .bind(owner)
        .execute(&pool)
        .await?;
    let retained: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM lab_snapshots WHERE owner_id=$1) +
                (SELECT count(*) FROM lab_recipe_heads WHERE owner_id=$1) +
                (SELECT count(*) FROM lab_recipe_versions WHERE owner_id=$1) +
                (SELECT count(*) FROM lab_candidates WHERE owner_id=$1) +
                (SELECT count(*) FROM lab_proposals WHERE owner_id=$1) +
                (SELECT count(*) FROM lab_feedback WHERE owner_id=$1)",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        retained, 0,
        "user deletion removes all private Lab evidence"
    );
    let other_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1)")
            .bind(other)
            .fetch_one(&pool)
            .await?;
    assert!(
        other_exists,
        "deleting one owner must not affect other users"
    );
    Ok(())
}
