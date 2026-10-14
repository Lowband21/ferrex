use super::*;
async fn exercise(pool: &PgPool, mut f: Fixture) -> Result<()> {
    let before = channel_start::domain_state(pool, f.owner).await?;
    let paused = command(&f, Action::Pause);
    assert!(matches!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, paused)
            .await,
        Err(CompanionError::Conflict("unsupported_context"))
    ));
    assert_eq!(channel_start::domain_state(pool, f.owner).await?, before);
    f.repo = f.repo.with_connected_channel_controls();
    let state = f
        .repo
        .read_connected_state(f.controller, f.grant.grant_id)
        .await?
        .unwrap();
    for action in CONTROLS {
        assert!(state.capabilities.actions.contains(action));
    }
    for action in [
        Action::Pause,
        Action::Play,
        Action::Seek {
            position_ms: 60_000,
        },
        Action::SetVolume { level: 700 },
        Action::SetMuted { muted: true },
        Action::SelectAudio {
            track_id: "audio:2".into(),
        },
        Action::SelectSubtitle {
            track_id: Some("sub:1".into()),
        },
        Action::SelectSubtitle { track_id: None },
    ] {
        let request = command(&f, action);
        f.repo
            .submit_connected_command(f.controller, &f.corpus, request.clone())
            .await?;
        let permit = authorize(&f, &request).await?;
        assert!(permit.prepared.is_none());
        let report = observed(&f, &permit);
        assert!(report.progress.is_none());
        let mut wrong = report.clone();
        wrong.execution_id = Uuid::now_v7();
        assert!(
            f.repo
                .observe_connected_command(
                    f.receiver,
                    &f.corpus,
                    request.operation_id,
                    wrong
                )
                .await
                .is_err()
        );
        let receipt = f
            .repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                report.clone(),
            )
            .await?;
        assert_eq!(receipt.execution, Execution::Observed);
        assert_eq!(
            f.repo
                .observe_connected_command(
                    f.receiver,
                    &f.corpus,
                    request.operation_id,
                    report.clone()
                )
                .await?,
            receipt
        );
        assert_eq!(
            channel_start::domain_state(pool, f.owner).await?,
            before,
            "native control cannot create a normal channel/watch mutation"
        );
        f.snapshot = report.snapshot;
    }
    // Genuine current source authority, not a native capability or copied ticket.
    let mut invalid = f.snapshot.clone();
    match invalid.context.as_mut().unwrap() {
        PlaybackContext::FiniteChannel { ticket, .. } => {
            ticket.channel_id = Uuid::now_v7()
        }
        PlaybackContext::PersonalChannel { ticket, .. } => {
            ticket.ticket.channel_id = Uuid::now_v7()
        }
        _ => unreachable!(),
    }
    invalid.sequence += 1;
    assert!(
        f.repo
            .publish_connected_state(f.receiver, f.incarnation, invalid)
            .await
            .is_err()
    );
    assert_eq!(channel_start::domain_state(pool, f.owner).await?, before);
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(pool, crypto, &token).await?;
    assert!(
        f.repo
            .observe_connected_command(
                renewed,
                &f.corpus,
                request.operation_id,
                observed(&f, &permit)
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                observed(&f, &permit)
            )
            .await
            .is_err()
    );
    assert_eq!(channel_start::domain_state(pool, f.owner).await?, before);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_controls_finite_keep_original_delivery_and_watch_unchanged(
    pool: PgPool,
) -> Result<()> {
    let (f, _, _) = Box::pin(channel_source::fixture_source(&pool)).await?;
    Box::pin(exercise(&pool, f)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_controls_personal_keep_committed_turn_policy_and_watch_unchanged(
    pool: PgPool,
) -> Result<()> {
    let (mut f, _, channel) =
        Box::pin(personal::personal_fixture(&pool)).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::PersonalChannel {
                channel_id: channel,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = channel_start::packet(&f, &request).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    personal::started(&mut f, request.operation_id, &permit, packet.snapshot)
        .await?;
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    Box::pin(exercise(&pool, f)).await
}
