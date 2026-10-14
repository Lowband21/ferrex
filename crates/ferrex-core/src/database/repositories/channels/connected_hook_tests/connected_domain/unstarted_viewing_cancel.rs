//! Domain invariants only; Services owns the outer committed authorize journey.
use super::*;
use crate::database::repository_ports::watch_status::WatchStatusRepository;

fn cancel_request(
    start: &BeginOrdinaryViewingRequest,
    binding: &OrdinaryViewingBinding,
) -> CancelUnobservedOrdinaryViewingRequest {
    CancelUnobservedOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        start_command_id: start.command_id,
        device_id: binding.device_id,
        binding: binding.clone(),
        initial_viewing_revision: binding.revision,
        dispatch_evidence: OrdinaryStartDispatchEvidence::NoDispatchProven,
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn unstarted_ordinary_cancel_preserves_prior_state_and_refuses_unknown_or_reissued_viewing(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let watch = PostgresWatchStatusRepository::new(f.pool.clone());
    watch
        .update_watch_progress(
            f.owner,
            &UpdateProgressRequest {
                media_id: *f.episode.as_uuid(),
                media_type: VideoMediaType::Episode,
                position: 60.0,
                duration: 180.0,
                episode: None,
                last_media_uuid: None,
            },
        )
        .await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, key) = ledger::resolve_on(&mut tx, &f.corpus, f.episode).await?;
    tx.rollback().await?;
    // Prior rewatches with current ordinary Resume still available. These are
    // existing facts, not an event or sample manufactured by cancellation.
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count) VALUES($1,$2,false,3) ON CONFLICT(owner_id,canonical_media_key) DO UPDATE SET is_watched=false,completion_count=3")
        .bind(f.owner).bind(key.storage_key()).execute(&f.pool).await?;
    let prior = domain_snapshot(&f).await?;
    let device = Uuid::now_v7();
    let start = BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id: f.episode,
        intent: OrdinaryViewingStartIntent::Resume,
        resume_viewing_id: None,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let binding = ledger::begin_ordinary_viewing_in_transaction(
        &mut tx, &f.corpus, device, &start,
    )
    .await?;
    tx.commit().await?;
    assert_eq!((binding.revision, binding.server_generation), (1, 1));
    let cancel = cancel_request(&start, &binding);
    let issued = domain_snapshot(&f).await?;

    // Unchanged initial row is not proof that native load had no effect.
    let mut unknown = cancel.clone();
    unknown.dispatch_evidence = OrdinaryStartDispatchEvidence::EffectUnknown;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(ledger::cancel_unobserved_ordinary_in_transaction(&mut tx, &f.corpus, &unknown).await, Err(MediaError::Conflict(code)) if code == "watch_no_dispatch_proof_required")
    );
    tx.rollback().await?;
    let mut missing = cancel.clone();
    missing.start_command_id = Uuid::now_v7();
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(ledger::cancel_unobserved_ordinary_in_transaction(&mut tx, &f.corpus, &missing).await, Err(MediaError::Conflict(code)) if code == "watch_start_receipt_unavailable")
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, issued);

    // A late Services save failure can roll back the close and its fact together.
    let mut tx = domain_tx(&f, &repo).await?;
    let first = ledger::cancel_unobserved_ordinary_in_transaction(
        &mut tx, &f.corpus, &cancel,
    )
    .await?;
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, issued);
    let mut tx = domain_tx(&f, &repo).await?;
    let committed = ledger::cancel_unobserved_ordinary_in_transaction(
        &mut tx, &f.corpus, &cancel,
    )
    .await?;
    assert_eq!(committed, first);
    tx.commit().await?;
    let closed = domain_snapshot(&f).await?;
    for field in [
        "ordinary",
        "episode",
        "completed",
        "global",
        "events",
        "mutations",
        "watch_fence",
        "channels",
        "mode",
        "turns",
        "execution",
        "cursors",
        "items",
        "sources",
        "channel_receipts",
    ] {
        assert_eq!(
            closed["state"][field], prior["state"][field],
            "changed prior {field}"
        );
    }
    assert_eq!(closed["tokens"], prior["tokens"]);
    let mut tx = domain_tx(&f, &repo).await?;
    let row = ledger::viewing_on(&mut tx, f.owner, binding.viewing_id).await?;
    assert!(row.playback_closed && row.delivery_id.is_none());
    assert_eq!(
        (row.position_ms, row.duration_ms, row.completion_recorded),
        (0, None, false)
    );
    assert_eq!(row.revision as u64, committed.closed_viewing_revision);
    tx.rollback().await?;
    // The unchanged 053 playback_domain guard retains this factual receipt.
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(sqlx::query("DELETE FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2").bind(f.owner).bind(cancel.command_id).execute(&mut *tx).await.is_err());
    tx.rollback().await?;

    let explicit = BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        ..start.clone()
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let next = ledger::begin_ordinary_viewing_in_transaction(
        &mut tx, &f.corpus, device, &explicit,
    )
    .await?;
    tx.commit().await?;
    assert_ne!(next.viewing_id, binding.viewing_id);
    assert_ne!(next.delivery_id, binding.delivery_id);
    let after_start = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert_eq!(
        ledger::cancel_unobserved_ordinary_in_transaction(
            &mut tx, &f.corpus, &cancel
        )
        .await?,
        committed
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, after_start);
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        ledger::begin_ordinary_viewing_in_transaction(
            &mut tx, &f.corpus, device, &start
        )
        .await
        .is_err()
    );
    tx.rollback().await?;

    // Even a zero-position observation invalidates never-observed issuance.
    let observed_cancel = cancel_request(&explicit, &next);
    let sample = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: next.clone(),
        local_engine_generation: 1,
        event_sequence: 1,
        position_ms: 0,
        duration_ms: None,
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: next.revision,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    ledger::observe_ordinary_viewing_in_transaction(
        &mut tx,
        &f.corpus,
        device,
        next.viewing_id,
        &sample,
    )
    .await?;
    tx.commit().await?;
    let observed = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(ledger::cancel_unobserved_ordinary_in_transaction(&mut tx, &f.corpus, &observed_cancel).await, Err(MediaError::Conflict(code)) if code == "watch_unobserved_viewing_changed")
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, observed);
    // Resume reissue resets generation/sequence fields, so first-issuance counters
    // and the original Begin identity must fence this older observed viewing too.
    let reissue = BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        ..explicit
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let rebound = ledger::begin_ordinary_viewing_in_transaction(
        &mut tx, &f.corpus, device, &reissue,
    )
    .await?;
    tx.commit().await?;
    assert_eq!(rebound.viewing_id, next.viewing_id);
    let before_refusal = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let row = ledger::viewing_on(&mut tx, f.owner, rebound.viewing_id).await?;
    assert!(
        row.local_engine_generation.is_none() && row.event_sequence.is_none()
    );
    assert!(
        matches!(ledger::cancel_unobserved_ordinary_in_transaction(&mut tx, &f.corpus, &cancel_request(&reissue, &rebound)).await, Err(MediaError::Conflict(code)) if code == "watch_unobserved_viewing_changed")
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before_refusal);
    Ok(())
}
