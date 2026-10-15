use super::*;
async fn exercise(pool: &PgPool, f: Fixture) -> Result<()> {
    let before = channel_start::domain_state(pool, f.owner).await?;
    for action in [
        Action::Play,
        Action::Pause,
        Action::Seek { position_ms: 60000 },
        Action::SetVolume { level: 700 },
        Action::SetMuted { muted: true },
        Action::SelectAudio {
            track_id: "audio:2".into(),
        },
        Action::SelectSubtitle { track_id: None },
    ] {
        assert!(matches!(
            f.repo
                .submit_connected_command(
                    f.controller,
                    &f.corpus,
                    command(&f, action)
                )
                .await,
            Err(CompanionError::Conflict("live_control_required"))
        ));
    }
    assert_eq!(channel_start::domain_state(pool, f.owner).await?, before);
    Ok(())
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_controls_finite_require_live_transport_and_keep_domain_state_unchanged(
    pool: PgPool,
) -> Result<()> {
    let (f, _, _) = Box::pin(channel_source::fixture_source(&pool)).await?;
    Box::pin(exercise(&pool, f)).await
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_controls_personal_require_live_transport_and_keep_committed_turn_unchanged(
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
