//! Actual persisted session/output authority, without native or personal data.
use super::*;
use ferrex_core::api::types::companion::live::PlaybackState;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn consolidated_projection_separates_timeline_output_and_observation_and_rechecks_authority(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let initial = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    let own = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert_eq!(initial.session, own.session);
    assert_eq!(initial.observation, f.snapshot);
    assert_eq!(initial.output.fence, f.snapshot.fence);
    assert_eq!(
        initial.output.ownership_revision,
        Some(initial.session.as_ref().unwrap().ownership_revision)
    );
    assert!(
        initial.timeline.is_none(),
        "Playing without actual rate is not a 1x timeline"
    );
    let initial_revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM companion_session_timelines WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert!(
        initial.server_clock.sent_at_us >= initial.server_clock.received_at_us
    );
    assert_eq!(initial.blocker, None);
    assert!(
        f.repo
            .connected_session_projection(
                f.sibling,
                &f.corpus,
                f.grant.grant_id
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .own_connected_session_projection(
                f.controller,
                &f.corpus,
                f.incarnation
            )
            .await
            .is_err()
    );
    assert_eq!(
        watch_snapshot(&pool, f.owner).await?,
        before,
        "projection never writes progress"
    );

    f.snapshot.sequence += 1;
    f.snapshot.state = RuntimeState::Paused;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let paused = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(paused.session, initial.session);
    assert_eq!(paused.output, initial.output);
    let paused = paused.timeline.unwrap();
    assert!(paused.revision > initial_revision as u64);
    assert_eq!(paused.rate_ppm, 0);
    assert_eq!(paused.uncertainty_us, None);
    assert_eq!(
        paused
            .position_at(paused.clock_id, paused.anchor_time_us + 9_000_000)?,
        42_000_000
    );

    // Retained observations from another server clock epoch cannot be projected
    // as current timing. Revision survives both missing output position and the
    // eventual fresh anchor in the process's current clock epoch.
    sqlx::query(
        "UPDATE companion_session_timelines SET clock_id=$2 WHERE owner_id=$1",
    )
    .bind(f.owner)
    .bind(Uuid::now_v7())
    .execute(&pool)
    .await?;
    let stale = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert!(stale.timeline.is_none());
    f.snapshot.sequence += 1;
    f.snapshot.fence.local_generation += 1;
    f.snapshot.position = None;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let missing = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert!(missing.timeline.is_none());
    let missing_revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM companion_session_timelines WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert!(missing_revision as u64 > paused.revision);
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 42_000,
        duration_ms: Some(100_000),
    });
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let restored = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    let anchor = restored.timeline.unwrap();
    assert!(anchor.revision > missing_revision as u64);
    assert_eq!(anchor.rate_ppm, 0);
    assert_eq!(anchor.clock_id, restored.server_clock.clock_id);
    assert_eq!(restored.session, initial.session);
    f.snapshot.sequence += 1;
    f.snapshot.state = RuntimeState::Playing;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let running = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert!(
        running.timeline.is_none(),
        "unknown running rate withholds extrapolation"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn consolidated_live_publication_fences_stale_callbacks_before_session_projection(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let state = PlaybackState {
        native_observation_revision: None,
        sequence: 10,
        generation: f.snapshot.fence.local_generation,
        context: f.snapshot.context.clone(),
        state: f.snapshot.state,
        position: f.snapshot.position.clone(),
        volume: f.snapshot.volume.clone(),
        audio_tracks: f.snapshot.audio_tracks.clone(),
        subtitle_tracks: f.snapshot.subtitle_tracks.clone(),
        selected_audio: f.snapshot.selected_audio.clone(),
        selected_subtitle: f.snapshot.selected_subtitle.clone(),
        capabilities: f.snapshot.capabilities.clone(),
        session: None,
        control_epoch: 0,
    };
    f.repo
        .project_live_playback_state(f.receiver, f.incarnation, state.clone())
        .await?;
    let original = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    let mut late = state.clone();
    late.sequence -= 1;
    late.context = None;
    late.state = RuntimeState::Idle;
    assert!(matches!(
        f.repo
            .project_live_playback_state(f.receiver, f.incarnation, late)
            .await,
        Err(CompanionError::Conflict("stale_native_observation"))
    ));
    assert!(
        f.repo
            .project_live_playback_state(
                f.receiver,
                f.incarnation,
                state.clone()
            )
            .await
            .is_err()
    );
    let unchanged = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(unchanged.session, original.session);
    assert_eq!(unchanged.timeline, original.timeline);
    let mut next = state;
    next.sequence += 1;
    next.generation += 1;
    let native_generation = next.generation;
    next.state = RuntimeState::Paused;
    f.repo
        .project_live_playback_state(f.receiver, f.incarnation, next)
        .await?;
    let newer = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(newer.timeline.as_ref().unwrap().rate_ppm, 0);
    // A reconstructed publisher may restart its sequence within the same native
    // process incarnation. The server socket, not the media timeline or durable
    // publication counter, scopes that fresh sequence space.
    let old_connection = Uuid::new_v4();
    f.repo
        .begin_live_playback_publications(
            f.receiver,
            f.incarnation,
            old_connection,
        )
        .await?;
    let mut reset = PlaybackState::idle(1, native_generation);
    reset.context = f.snapshot.context.clone();
    reset.position = f.snapshot.position.clone();
    reset.state = RuntimeState::Paused;
    let mut backwards = reset.clone();
    backwards.generation -= 1;
    backwards.context = None;
    backwards.position = None;
    backwards.state = RuntimeState::Idle;
    assert!(matches!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                old_connection,
                backwards.clone(),
            )
            .await,
        Err(CompanionError::Conflict("stale_native_observation"))
    ));
    let protected = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(protected.session, newer.session);
    assert_eq!(protected.timeline, newer.timeline);
    f.repo
        .project_live_playback_state_for_connection(
            f.receiver,
            f.incarnation,
            old_connection,
            reset.clone(),
        )
        .await?;
    let replacement = Uuid::new_v4();
    f.repo
        .begin_live_playback_publications(
            f.receiver,
            f.incarnation,
            replacement,
        )
        .await?;
    assert!(matches!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                old_connection,
                reset.clone()
            )
            .await,
        Err(CompanionError::Conflict("publication_connection_changed"))
    ));
    // The replacement socket still cannot reset generation. Rejection does not
    // consume sequence 1, so its actual current generation can publish at once.
    assert!(matches!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                replacement,
                backwards,
            )
            .await,
        Err(CompanionError::Conflict("stale_native_observation"))
    ));
    f.repo
        .project_live_playback_state_for_connection(
            f.receiver,
            f.incarnation,
            replacement,
            reset,
        )
        .await?;
    let high_water: i64 = sqlx::query_scalar("SELECT live_output_generation FROM companion_receivers WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(high_water as u64, native_generation);
    let resumed = f
        .repo
        .own_connected_playback_authority(f.receiver, f.incarnation)
        .await?;
    assert_eq!(
        resumed.session,
        original.session.map(|s| PlaybackSessionFence {
            id: s.id,
            ownership_revision: s.ownership_revision
        })
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn live_native_observation_and_timeline_share_one_snapshot_without_mixing_publication_cursors(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    f.snapshot.sequence = 700;
    f.snapshot.native_observation_revision = Some(100);
    f.snapshot.fence.local_generation = 4;
    f.snapshot.position.as_mut().unwrap().event_sequence = 658;
    f.snapshot.position.as_mut().unwrap().position_ms = 29_867;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let watch_before = watch_snapshot(&pool, f.owner).await?;
    let connection = Uuid::new_v4();
    f.repo
        .begin_live_playback_publications(f.receiver, f.incarnation, connection)
        .await?;
    let mut state = PlaybackState {
        native_observation_revision: Some(101),
        sequence: 68,
        generation: 4,
        context: f.snapshot.context.clone(),
        state: RuntimeState::Paused,
        position: f.snapshot.position.clone(),
        volume: f.snapshot.volume.clone(),
        audio_tracks: f.snapshot.audio_tracks.clone(),
        subtitle_tracks: f.snapshot.subtitle_tracks.clone(),
        selected_audio: f.snapshot.selected_audio.clone(),
        selected_subtitle: f.snapshot.selected_subtitle.clone(),
        // Live controls advertise fewer actions than durable start/handoff.
        capabilities: ReceiverCapabilities::default(),
        session: None,
        control_epoch: f.snapshot.fence.control_epoch,
    };
    state.position.as_mut().unwrap().event_sequence = 659;
    state.position.as_mut().unwrap().position_ms = 30_733;
    f.repo
        .project_live_playback_state_for_connection(
            f.receiver,
            f.incarnation,
            connection,
            state.clone(),
        )
        .await?;
    let paused = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(
        paused.observation.sequence, 700,
        "socket cursor never replaces HTTP cursor"
    );
    assert_eq!(paused.observation.state, RuntimeState::Paused);
    assert_eq!(paused.observation.position, state.position);
    assert_eq!(paused.observation.capabilities, f.snapshot.capabilities);
    assert_eq!(paused.output.fence, paused.observation.fence);
    assert_eq!(paused.timeline.as_ref().unwrap().position_us, 30_733_000);
    assert_eq!(paused.timeline.as_ref().unwrap().rate_ppm, 0);
    let http_cursor: i64 = sqlx::query_scalar("SELECT sequence FROM companion_connected_states WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(http_cursor, 700);
    let own = f
        .repo
        .own_connected_session_projection(f.receiver, &f.corpus, f.incarnation)
        .await?;
    assert_eq!(own.observation, paused.observation);
    assert_eq!(own.timeline, paused.timeline);

    // Lost HTTP acknowledgements retain exact replay identity even though the
    // canonical native body advanced at the same HTTP cursor.
    assert_eq!(
        f.repo
            .publish_connected_state(
                f.receiver,
                f.incarnation,
                f.snapshot.clone()
            )
            .await?,
        f.snapshot
    );
    let mut conflicting = f.snapshot.clone();
    conflicting.state = RuntimeState::Paused;
    assert!(
        f.repo
            .publish_connected_state(f.receiver, f.incarnation, conflicting)
            .await
            .is_err()
    );

    // State-only publication can share a position watermark. A larger HTTP
    // cursor alone cannot undo the accepted live Pause at that same sample.
    let mut tied = f.snapshot.clone();
    tied.sequence = 701;
    tied.position = paused.observation.position.clone();
    assert!(
        f.repo
            .publish_connected_state(f.receiver, f.incarnation, tied)
            .await
            .is_err()
    );

    // A later HTTP counter is not proof that its native observation is newer.
    f.snapshot.sequence = 701;
    assert!(
        f.repo
            .publish_connected_state(
                f.receiver,
                f.incarnation,
                f.snapshot.clone()
            )
            .await
            .is_err()
    );
    state.sequence += 1;
    state.position.as_mut().unwrap().event_sequence = 658;
    state.position.as_mut().unwrap().position_ms = 29_867;
    assert!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                connection,
                state.clone()
            )
            .await
            .is_err()
    );
    let retained = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(retained.observation, paused.observation);
    assert_eq!(retained.timeline, paused.timeline);
    assert_eq!(
        watch_snapshot(&pool, f.owner).await?,
        watch_before,
        "observation never writes watch progress"
    );

    // Socket replacement can reset its publication counter, never the shared
    // native revision. Equal revision with changed state is not a new event.
    let next_connection = Uuid::new_v4();
    f.repo
        .begin_live_playback_publications(
            f.receiver,
            f.incarnation,
            next_connection,
        )
        .await?;
    let mut reset = PlaybackState {
        native_observation_revision: paused
            .observation
            .native_observation_revision,
        sequence: 1,
        generation: 4,
        context: paused.observation.context.clone(),
        state: paused.observation.state,
        position: paused.observation.position.clone(),
        volume: paused.observation.volume.clone(),
        audio_tracks: paused.observation.audio_tracks.clone(),
        subtitle_tracks: paused.observation.subtitle_tracks.clone(),
        selected_audio: paused.observation.selected_audio.clone(),
        selected_subtitle: paused.observation.selected_subtitle.clone(),
        capabilities: ReceiverCapabilities::default(),
        session: None,
        control_epoch: paused.observation.fence.control_epoch,
    };
    f.repo
        .project_live_playback_state_for_connection(
            f.receiver,
            f.incarnation,
            next_connection,
            reset.clone(),
        )
        .await?;
    reset.sequence = 2;
    reset.state = RuntimeState::Playing;
    assert!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                next_connection,
                reset.clone()
            )
            .await
            .is_err()
    );
    reset.native_observation_revision = Some(102);
    assert!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                connection,
                reset.clone()
            )
            .await
            .is_err()
    );
    // A genuine state-only resume advances at the exact same position sample.
    f.repo
        .project_live_playback_state_for_connection(
            f.receiver,
            f.incarnation,
            next_connection,
            reset.clone(),
        )
        .await?;
    let playing = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(playing.observation.state, RuntimeState::Playing);
    assert_eq!(playing.observation.position, paused.observation.position);
    assert!(playing.timeline.is_none());
    let mut delayed_pause = paused.observation.clone();
    delayed_pause.sequence = 701;
    assert!(
        f.repo
            .publish_connected_state(f.receiver, f.incarnation, delayed_pause)
            .await
            .is_err()
    );
    reset.sequence = 3;
    reset.native_observation_revision = None;
    assert!(
        f.repo
            .project_live_playback_state_for_connection(
                f.receiver,
                f.incarnation,
                next_connection,
                reset
            )
            .await
            .is_err()
    );

    // A genuine newer HTTP native sample still advances normally.
    f.snapshot.sequence = 702;
    f.snapshot.native_observation_revision = Some(103);
    f.snapshot.position.as_mut().unwrap().event_sequence = 660;
    f.snapshot.position.as_mut().unwrap().position_ms = 31_000;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let resumed = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(resumed.observation, f.snapshot);
    assert!(resumed.timeline.is_none());

    // A retained anchor from an operation's previous observation cannot leak
    // into a new state, even if it is still in the current server clock epoch.
    sqlx::query(
        "UPDATE companion_session_timelines SET timeline=$2 WHERE owner_id=$1",
    )
    .bind(f.owner)
    .bind(serde_json::to_value(paused.timeline)?)
    .execute(&pool)
    .await?;
    let coherent = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert!(coherent.timeline.is_none());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn late_stamped_completion_settles_original_receipt_without_rewinding_native_state(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    f.snapshot.sequence += 1;
    f.snapshot.native_observation_revision = Some(100);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let request = command(&f, Action::Pause);
    let permit = seed_historical_control(&pool, &f, &request, true)
        .await?
        .unwrap();
    let mut report = observed(&f, &permit);
    report.snapshot.native_observation_revision = Some(101);
    // Pause completed, but the receiver resumed before that correlated report
    // arrived. Live delivery retains the HTTP cursor, so the report's HTTP
    // sequence is higher while its native revision is older.
    let state = PlaybackState {
        native_observation_revision: Some(102),
        sequence: 1,
        generation: f.snapshot.fence.local_generation,
        context: f.snapshot.context.clone(),
        state: RuntimeState::Playing,
        position: f.snapshot.position.clone(),
        volume: f.snapshot.volume.clone(),
        audio_tracks: f.snapshot.audio_tracks.clone(),
        subtitle_tracks: f.snapshot.subtitle_tracks.clone(),
        selected_audio: f.snapshot.selected_audio.clone(),
        selected_subtitle: f.snapshot.selected_subtitle.clone(),
        capabilities: ReceiverCapabilities::default(),
        session: None,
        control_epoch: f.snapshot.fence.control_epoch,
    };
    f.repo
        .project_live_playback_state(f.receiver, f.incarnation, state)
        .await?;
    let before = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    let watch_before = watch_snapshot(&pool, f.owner).await?;
    let receipt = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            report.clone(),
        )
        .await?;
    assert_eq!(receipt.operation_id, request.operation_id);
    assert_eq!(receipt.execution, Execution::Observed);
    assert_eq!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                report
            )
            .await?,
        receipt
    );
    let after = f
        .repo
        .connected_session_projection(f.controller, &f.corpus, f.grant.grant_id)
        .await?;
    assert_eq!(after.observation, before.observation);
    assert_eq!(after.timeline, before.timeline);
    assert!(
        after.blocker.is_none(),
        "factual completion releases execution claim"
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, watch_before);
    Ok(())
}
