use super::*;
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_idle_volume_and_queue_edits_need_no_fake_context_and_never_start_or_write_watch(
    pool: PgPool,
) -> Result<()> {
    let (mut f, media) = selected_start::idle_fixture(&pool).await?;
    f.repo = f.repo.with_connected_queue();
    f.snapshot
        .capabilities
        .actions
        .extend([ActionKind::QueueMove, ActionKind::QueueRemove]);
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let state = f
        .repo
        .read_connected_state(f.controller, f.grant.grant_id)
        .await?
        .unwrap();
    for action in [
        ActionKind::SetVolume,
        ActionKind::SetMuted,
        ActionKind::QueueMove,
        ActionKind::QueueRemove,
    ] {
        assert!(state.capabilities.actions.contains(&action));
    }
    assert!(!state.capabilities.actions.contains(&ActionKind::Pause));
    for action in [
        Action::SetVolume { level: 700 },
        Action::SetMuted { muted: true },
    ] {
        let request = command(&f, action);
        f.repo
            .submit_connected_command(f.controller, &f.corpus, request.clone())
            .await?;
        let permit = authorize(&f, &request).await?;
        assert!(permit.prepared.is_none() && permit.expected.context.is_none());
        let report = observed(&f, &permit);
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
                .connected_command_receipt(f.controller, request.operation_id)
                .await?,
            receipt
        );
        f.snapshot = report.snapshot;
    }
    assert!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(&f, Action::Pause)
            )
            .await
            .is_err()
    );
    for _ in 0..2 {
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(
                    &f,
                    Action::PlaySelected {
                        target: StartTarget::OrdinaryMedia {
                            media_id: media,
                            intent: OrdinaryViewingStartIntent::Resume,
                        },
                        placement: Placement::Next,
                    },
                ),
            )
            .await?;
    }
    let first = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(first.entries.len(), 2);
    assert_ne!(first.entries[0].entry_id, first.entries[1].entry_id);
    let moving = command(
        &f,
        Action::QueueMove {
            entry_id: first.entries[1].entry_id,
            before_entry_id: Some(first.entries[0].entry_id),
            expected_queue_revision: first.revision,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, moving)
        .await?;
    let moved = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(
        moved.entries,
        vec![first.entries[1].clone(), first.entries[0].clone()]
    );
    let stale = command(
        &f,
        Action::QueueRemove {
            entry_id: first.entries[0].entry_id,
            expected_queue_revision: first.revision,
        },
    );
    assert!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, stale)
            .await
            .is_err()
    );
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?,
        moved
    );
    f.repo
        .submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::QueueRemove {
                    entry_id: first.entries[0].entry_id,
                    expected_queue_revision: moved.revision,
                },
            ),
        )
        .await?;
    let final_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(final_queue.entries, vec![first.entries[1].clone()]);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let latest = f
        .repo
        .read_connected_state(f.controller, f.grant.grant_id)
        .await?
        .unwrap();
    assert!(latest.context.is_none() && latest.state == RuntimeState::Idle);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1 AND execution IN ('pending','authorized','unknown')").bind(f.owner).fetch_one(&pool).await?,0);
    Ok(())
}
