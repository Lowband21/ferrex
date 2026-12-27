//! Changed authorization, mutation identity and caller rollback boundaries only.
use super::*;

async fn current_viewing(f: &Fixture, context: &DomainContext) -> Result<Uuid> {
    Ok(match context {
        DomainContext::Ordinary { binding, .. } => binding.viewing_id,
        DomainContext::Personal { ticket, .. } => ticket.viewing_binding.viewing_id,
        DomainContext::Finite { ticket, .. } => sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_session_id=$2 AND finite_occurrence_id=$3")
            .bind(f.owner).bind(ticket.session_id).bind(ticket.occurrence_id).fetch_one(&f.pool).await?,
    })
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn return_identity_is_current_authorized_typed_and_read_only(
    pool: PgPool,
) -> Result<()> {
    for personal in [false, true] {
        let mut f = fixture(&pool).await?;
        another_episode(&mut f, 2).await?;
        let device = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        let (_, context) = start(&f, personal, device).await?;
        let channel = channel_of(&context);
        let reference = held(&f, context, device).await?;
        let before = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        let target = repo
            .connected_return_target_in_transaction(
                &mut tx, &f.corpus, device, reference,
            )
            .await?;
        assert_eq!(
            target,
            if personal {
                StartChannelTarget::Personal {
                    channel_id: channel,
                }
            } else {
                StartChannelTarget::Finite {
                    channel_id: channel,
                }
            }
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        for (wrong_device, wrong_ref) in [
            (Uuid::now_v7(), reference),
            (
                device,
                ContinuationRef {
                    token_id: Uuid::now_v7(),
                },
            ),
        ] {
            let mut tx = domain_tx(&f, &repo).await?;
            assert!(matches!(
                repo.connected_return_target_in_transaction(
                    &mut tx,
                    &f.corpus,
                    wrong_device,
                    wrong_ref
                )
                .await
                .unwrap_err(),
                DomainHookError::Superseded
            ));
            tx.commit().await?;
            assert_eq!(domain_snapshot(&f).await?, before);
        }
        let foreign = fixture(&pool).await?;
        let mut tx = domain_tx(&foreign, &repo).await?;
        assert!(matches!(
            repo.connected_return_target_in_transaction(
                &mut tx,
                &foreign.corpus,
                device,
                reference
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, before);

        // The foreign fixture added a library to the shared catalog. Use the
        // current corpus for subsequent access/currentness checks on this owner.
        f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
        if !personal {
            sqlx::query("UPDATE collection_definitions SET archived_at=now() WHERE id=$1")
                .bind(f.collection.0).execute(&f.pool).await?;
            f.corpus =
                corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
            let mut tx = domain_tx(&f, &repo).await?;
            assert!(matches!(
                repo.connected_return_target_in_transaction(
                    &mut tx, &f.corpus, device, reference
                )
                .await
                .unwrap_err(),
                DomainHookError::Superseded
            ));
            tx.commit().await?;
            assert_eq!(domain_snapshot(&f).await?, before);
            sqlx::query("UPDATE collection_definitions SET archived_at=NULL WHERE id=$1")
                .bind(f.collection.0).execute(&f.pool).await?;
            f.corpus =
                corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
        }
        let (_, resumed) = resume(&f, reference, device).await?;
        let consumed = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.connected_return_target_in_transaction(
                &mut tx, &f.corpus, device, reference
            )
            .await
            .unwrap_err(),
            DomainHookError::Consumed
        ));
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, consumed);
        let reference = held(&f, resumed, device).await?;
        sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
            .bind(f.owner).execute(&f.pool).await?;
        f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
        let denied = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            repo.connected_return_target_in_transaction(
                &mut tx, &f.corpus, device, reference
            )
            .await
            .is_err()
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, denied);
    }
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn waiting_return_exposes_actual_channel_before_any_no_load_rotation(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let device = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let context = channel(&f, true, 1, device).await?;
    let channel_a = channel_of(&context);
    let (channel_b, _) = definition(&f, true).await?;
    let finish = FinishRequest {
        command_id: Uuid::now_v7(),
        source_device_id: device,
        eof: progress(&context, device, true, 600_000),
        expected: context,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (receipt, _) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &finish,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let reference = receipt.continuation.unwrap();
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let actual = repo
        .connected_return_target_in_transaction(
            &mut tx, &f.corpus, device, reference,
        )
        .await?;
    assert_eq!(
        actual,
        StartChannelTarget::Personal {
            channel_id: channel_a
        }
    );
    assert_ne!(
        actual,
        StartChannelTarget::Personal {
            channel_id: channel_b
        }
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (waiting, prepared) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: device,
                continuation: reference,
            },
            negotiation(),
        )
        .await?,
    );
    assert_eq!(waiting.outcome, DomainOutcome::Waiting);
    assert!(prepared.is_none());
    tx.commit().await?;
    let successor = waiting.continuation.unwrap();
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert_eq!(
        repo.connected_return_target_in_transaction(
            &mut tx, &f.corpus, device, successor
        )
        .await?,
        actual
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    // The closed original item still gates disclosure when no open remainder exists.
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(f.owner).execute(&f.pool).await?;
    f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        repo.connected_return_target_in_transaction(
            &mut tx, &f.corpus, device, successor
        )
        .await
        .is_err()
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn unused_transfer_retains_actual_destination_and_recovers_same_viewing(
    pool: PgPool,
) -> Result<()> {
    for kind in 0..3 {
        let mut f = fixture(&pool).await?;
        another_episode(&mut f, 2).await?;
        let source = Uuid::now_v7();
        let destination = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        // Ordinary transfers also carry an independently retained channel return.
        let retained = if kind == 0 {
            let c = channel(&f, true, 1, source).await?;
            let finish = FinishRequest {
                command_id: Uuid::now_v7(),
                source_device_id: source,
                eof: progress(&c, source, true, 600_000),
                expected: c,
            };
            let mut tx = domain_tx(&f, &repo).await?;
            let (held, _) = applied(
                repo.finish_and_retain_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &finish,
                    negotiation(),
                )
                .await?,
            );
            tx.commit().await?;
            held.continuation
        } else {
            None
        };
        let context = if kind == 0 {
            ordinary(&f, source).await?
        } else {
            start(&f, kind == 2, source).await?.1
        };
        let id = current_viewing(&f, &context).await?;
        let transfer = TransferRequest {
            command_id: Uuid::now_v7(),
            source_device_id: source,
            destination_device_id: destination,
            quiescent_heartbeat: progress(&context, source, false, 100_000),
            expected: context,
            retained_continuation: retained,
        };
        let mut tx = domain_tx(&f, &repo).await?;
        let (transferred, prepared) = applied(
            repo.transfer_open_in_transaction(
                &mut tx,
                &f.corpus,
                &transfer,
                negotiation(),
            )
            .await?,
        );
        let current = context_from_prepared(prepared.unwrap());
        tx.commit().await?;
        assert_eq!(current_viewing(&f, &current).await?, id);
        let request = RetainNoDispatchTransferRequest {
            command_id: Uuid::now_v7(),
            device_id: destination,
            origin: transfer.clone(),
            expected: current.clone(),
            dispatch_evidence: ChannelIssueDispatchEvidence::NoDispatchProven {
                proof: ChannelNoDispatchProof {
                    operation_id: Uuid::now_v7(),
                    execution_id: Uuid::now_v7(),
                    receiver_incarnation: Uuid::now_v7(),
                    control_epoch: 1,
                    local_generation: 1,
                },
            },
        };
        let before = domain_snapshot(&f).await?;
        for variant in 0..4 {
            let mut wrong = request.clone();
            match variant {
                0 => {
                    wrong.dispatch_evidence =
                        ChannelIssueDispatchEvidence::EffectUnknown
                }
                1 => wrong.device_id = source,
                2 => wrong.origin.command_id = Uuid::now_v7(),
                3 => match &mut wrong.expected {
                    DomainContext::Ordinary {
                        viewing_revision, ..
                    }
                    | DomainContext::Finite {
                        viewing_revision, ..
                    }
                    | DomainContext::Personal {
                        viewing_revision, ..
                    } => *viewing_revision += 1,
                },
                _ => unreachable!(),
            }
            let mut tx = domain_tx(&f, &repo).await?;
            assert!(
                repo.retain_no_dispatch_transfer_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &wrong,
                    negotiation()
                )
                .await
                .is_err()
            );
            tx.commit().await?;
            assert_eq!(domain_snapshot(&f).await?, before);
        }
        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, p) = applied(
            repo.retain_no_dispatch_transfer_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(
            p.is_none()
                && receipt.issued.is_none()
                && receipt.observation_command_id.is_none()
        );
        assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, _) = applied(
            repo.retain_no_dispatch_transfer_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        unchanged_progress(&before, &after);
        unchanged_history(&before, &after, id);
        if kind != 0 {
            unchanged_protected(&before, &after, channel_of(&current));
        }
        assert_eq!(viewing(&after, id)["device_id"], json!(destination));
        assert_eq!(viewing(&after, id)["position_ms"], 100_000);
        assert_eq!(viewing(&after, id)["delivery_id"], Value::Null);
        assert_eq!(viewing(&after, id)["playback_closed"], false);
        if let Some(old) = retained {
            assert_eq!(
                token(&after, old)["consumed_command_id"],
                json!(transfer.command_id)
            );
            let successor = transferred.continuation.unwrap();
            assert_eq!(token(&after, successor), token(&before, successor));
        }
        let new_hold = receipt.continuation.unwrap();
        let (_, recovered) = resume(&f, new_hold, destination).await?;
        assert_eq!(current_viewing(&f, &recovered).await?, id);
        if kind != 0 {
            assert_eq!(occurrence_of(&current), occurrence_of(&recovered));
        }
        let recovered_state = domain_snapshot(&f).await?;
        assert_eq!(
            viewing(&recovered_state, id)["device_id"],
            json!(destination)
        );
        assert_eq!(viewing(&recovered_state, id)["position_ms"], 100_000);
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            matches!(repo.retain_no_dispatch_transfer_in_transaction(&mut tx, &f.corpus, &request, negotiation()).await?, DomainHookResult::Replayed { receipt: r } if r == receipt)
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, recovered_state);
        // A real sample on a fresh transferred delivery prevents unused cleanup.
        let second = TransferRequest {
            command_id: Uuid::now_v7(),
            source_device_id: destination,
            destination_device_id: source,
            expected: recovered.clone(),
            quiescent_heartbeat: progress(
                &recovered,
                destination,
                false,
                120_000,
            ),
            retained_continuation: None,
        };
        let mut tx = domain_tx(&f, &repo).await?;
        let (_, p) = applied(
            repo.transfer_open_in_transaction(
                &mut tx,
                &f.corpus,
                &second,
                negotiation(),
            )
            .await?,
        );
        let c = context_from_prepared(p.unwrap());
        tx.commit().await?;
        let checkpoint = progress(&c, source, false, 140_000);
        let mut tx = domain_tx(&f, &repo).await?;
        match &checkpoint {
            ProgressIdentity::Ordinary { request, .. } => {
                ledger::observe_ordinary_viewing_in_transaction(
                    &mut tx, &f.corpus, source, id, request,
                )
                .await?;
            }
            ProgressIdentity::Finite { request, .. } => {
                repo.command_with_source_in_transaction(
                    &mut tx,
                    f.owner,
                    request.clone(),
                    Some(1),
                )
                .await?;
            }
            ProgressIdentity::Personal { request, .. } => {
                repo.personal_command_in_transaction(
                    &mut tx,
                    f.owner,
                    request.clone(),
                    negotiation(),
                )
                .await?;
            }
        }
        tx.commit().await?;
        let observed = domain_snapshot(&f).await?;
        let mut wrong = request.clone();
        wrong.command_id = Uuid::now_v7();
        wrong.device_id = source;
        wrong.origin = second;
        wrong.expected = c;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            repo.retain_no_dispatch_transfer_in_transaction(
                &mut tx,
                &f.corpus,
                &wrong,
                negotiation()
            )
            .await
            .is_err()
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, observed);
    }
    Ok(())
}

fn finite_next(context: &DomainContext, device: Uuid) -> ChannelCommandRequest {
    let DomainContext::Finite {
        ticket,
        mode_revision,
        session_revision,
        ..
    } = context
    else {
        unreachable!()
    };
    ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        device_id: device,
        expected_mode_revision: *mode_revision,
        expected_session_revision: Some(*session_revision),
        expected_definition_revision: Some(1),
        command: ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::UserSkip,
            observation: None,
        },
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn finite_next_is_canonical_atomic_first_only_and_exhausts_without_eof(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let next_media = another_episode(&mut f, 2).await?;
    let device = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let (_, issued) = start(&f, false, device).await?;
    // Existing finite Next admits the real Checkpoint first. Capture actual
    // post-checkpoint CAS; UserSkip itself must not write/count that sample again.
    let ProgressIdentity::Finite {
        request: checkpoint,
        ..
    } = progress(&issued, device, false, 100_000)
    else {
        unreachable!()
    };
    let mut tx = domain_tx(&f, &repo).await?;
    repo.command_with_source_in_transaction(
        &mut tx,
        f.owner,
        checkpoint.clone(),
        Some(1),
    )
    .await?;
    let old = repo
        .current_domain_context_in_transaction(
            &mut tx, &f.corpus, device, &issued,
        )
        .await?;
    tx.commit().await?;
    let old_id = current_viewing(&f, &old).await?;
    let mut request = finite_next(&old, device);
    if let (
        ChannelCommand::Advance { observation, .. },
        ChannelCommand::Checkpoint {
            observation: sample,
        },
    ) = (&mut request.command, checkpoint.command)
    {
        *observation = Some(sample);
    }
    let before = domain_snapshot(&f).await?;
    for variant in 0..3 {
        let mut wrong = request.clone();
        match &mut wrong.command {
            ChannelCommand::Advance { ticket, reason, .. } => match variant {
                0 => *reason = ChannelAdvanceReason::Eof,
                1 => ticket.directive_id = Uuid::now_v7(),
                2 => wrong.device_id = Uuid::now_v7(),
                _ => unreachable!(),
            },
            _ => unreachable!(),
        }
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            repo.next_finite_item_in_transaction(
                &mut tx,
                &f.corpus,
                &old,
                &wrong,
                negotiation()
            )
            .await
            .is_err()
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
    }
    let mut tx = domain_tx(&f, &repo).await?;
    applied(
        repo.next_finite_item_in_transaction(
            &mut tx,
            &f.corpus,
            &old,
            &request,
            negotiation(),
        )
        .await?,
    );
    assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (receipt, prepared) = applied(
        repo.next_finite_item_in_transaction(
            &mut tx,
            &f.corpus,
            &old,
            &request,
            negotiation(),
        )
        .await?,
    );
    let current = context_from_prepared(prepared.unwrap());
    assert_eq!(
        repo.current_domain_context_in_transaction(
            &mut tx, &f.corpus, device, &current
        )
        .await?,
        current
    );
    tx.commit().await?;
    let DomainContext::Finite { ticket, .. } = &current else {
        unreachable!()
    };
    assert_eq!(ticket.media_id, next_media);
    let after = domain_snapshot(&f).await?;
    unchanged_history(&before, &after, old_id);
    assert_eq!(viewing(&after, old_id)["delivery_id"], Value::Null);
    assert_eq!(protected(&after, ticket.channel_id)["session"]["cursor"], 1);
    for field in [
        "events",
        "global",
        "ordinary",
        "completed",
        "episode",
        "mutations",
        "items",
    ] {
        assert_eq!(after["state"][field], before["state"][field]);
    }
    let next = finite_next(&current, device);
    let mut tx = domain_tx(&f, &repo).await?;
    let (exhausted, prepared) = applied(
        repo.next_finite_item_in_transaction(
            &mut tx,
            &f.corpus,
            &current,
            &next,
            negotiation(),
        )
        .await?,
    );
    assert_eq!(exhausted.outcome, DomainOutcome::Exhausted);
    assert!(prepared.is_none() && exhausted.issued.is_none());
    tx.commit().await?;
    let exhausted_state = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.next_finite_item_in_transaction(&mut tx, &f.corpus, &old, &request, negotiation()).await?, DomainHookResult::Replayed { receipt: r } if r == receipt)
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, exhausted_state);
    let mut collision = request.clone();
    collision.command_id = Uuid::now_v7();
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(matches!(
        repo.next_finite_item_in_transaction(
            &mut tx,
            &f.corpus,
            &old,
            &collision,
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Superseded
    ));
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, exhausted_state);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn personal_skip_keeps_resumable_turn_and_real_skip_sample_never_completes(
    pool: PgPool,
) -> Result<()> {
    for no_load in [false, true] {
        let mut f = fixture(&pool).await?;
        another_episode(&mut f, 2).await?;
        let device = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        let (_, old) = start(&f, true, device).await?;
        let old_id = current_viewing(&f, &old).await?;
        let DomainContext::Personal {
            ticket,
            mode_revision,
            session_revision,
            ..
        } = &old
        else {
            unreachable!()
        };
        if no_load {
            empty_schedule::clear_future_sources(
                &repo,
                f.owner,
                ticket.ticket.channel_id,
                negotiation(),
            )
            .await?;
        }
        let request = PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(),
            device_id: device,
            expected_mode_revision: *mode_revision,
            expected_session_revision: Some(*session_revision),
            expected_definition_revision: None,
            command: PersonalChannelCommand::SkipTurn {
                ticket: ticket.clone(),
                observation: Some(PersonalChannelPlaybackObservation {
                    ticket: ticket.clone(),
                    local_engine_generation: 1,
                    event_sequence: 1,
                    position_ms: 600_000,
                    duration_ms: Some(600_000),
                }),
            },
        };
        let before = domain_snapshot(&f).await?;
        let mut wrong = request.clone();
        if let PersonalChannelCommand::SkipTurn {
            observation: Some(o),
            ..
        } = &mut wrong.command
        {
            o.ticket.ticket.directive_id = Uuid::now_v7();
        }
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            repo.skip_personal_turn_in_transaction(
                &mut tx,
                &f.corpus,
                &old,
                &wrong,
                negotiation()
            )
            .await
            .is_err()
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        applied(
            repo.skip_personal_turn_in_transaction(
                &mut tx,
                &f.corpus,
                &old,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, prepared) = applied(
            repo.skip_personal_turn_in_transaction(
                &mut tx,
                &f.corpus,
                &old,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert_eq!(receipt.observation_command_id, Some(request.command_id));
        if no_load {
            assert_eq!(receipt.outcome, DomainOutcome::Waiting);
            assert!(prepared.is_none() && receipt.issued.is_none());
        } else {
            assert_eq!(receipt.outcome, DomainOutcome::Prepared);
            let c = context_from_prepared(prepared.unwrap());
            assert_eq!(occurrence_of(&c), occurrence_of(&old));
            assert_eq!(
                repo.current_domain_context_in_transaction(
                    &mut tx, &f.corpus, device, &c
                )
                .await?,
                c
            );
        }
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        assert_eq!(viewing(&after, old_id)["playback_closed"], false);
        assert_eq!(viewing(&after, old_id)["completion_recorded"], false);
        assert_eq!(viewing(&after, old_id)["position_ms"], 600_000);
        assert_eq!(
            viewing(&after, old_id)["cursor_id"],
            viewing(&before, old_id)["cursor_id"]
        );
        assert_eq!(
            viewing(&after, old_id)["cursor_cycle"],
            viewing(&before, old_id)["cursor_cycle"]
        );
        for field in [
            "events",
            "global",
            "ordinary",
            "completed",
            "episode",
            "mutations",
        ] {
            assert_eq!(after["state"][field], before["state"][field]);
        }
        assert!(
            after["state"]["execution"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["state"] == "pending")
        );
        assert!(
            after["state"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["is_completed"] == false)
        );
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            matches!(repo.skip_personal_turn_in_transaction(&mut tx, &f.corpus, &old, &request, negotiation()).await?, DomainHookResult::Replayed { receipt: r } if r == receipt)
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, after);
        let mut wrong = request.clone();
        wrong.command_id = Uuid::now_v7();
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.skip_personal_turn_in_transaction(
                &mut tx,
                &f.corpus,
                &old,
                &wrong,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, after);
    }
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn receipt_only_reads_plain_and_retained_eof_after_the_active_kind_changes(
    pool: PgPool,
) -> Result<()> {
    for personal in [false, true] {
        let mut f = fixture(&pool).await?;
        another_episode(&mut f, 2).await?;
        let device = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        let (_, context) = start(&f, personal, device).await?;
        let checkpoint = progress(&context, device, false, 123_000);
        let original = match &checkpoint {
            ProgressIdentity::Finite { request, .. } => {
                repo.command_qualified(f.owner, request.clone(), Some(1))
                    .await?;
                serde_json::to_value(request)?
            }
            ProgressIdentity::Personal { request, .. } => {
                repo.personal_command(f.owner, request.clone(), negotiation())
                    .await?;
                serde_json::to_value(request)?
            }
            _ => unreachable!(),
        };
        let mut tx = domain_tx(&f, &repo).await?;
        let actual = repo
            .current_domain_context_in_transaction(
                &mut tx, &f.corpus, device, &context,
            )
            .await?;
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &SuspendRequest {
                command_id: Uuid::now_v7(),
                source_device_id: device,
                expected: actual,
                heartbeat: checkpoint,
            },
            negotiation(),
        )
        .await?;
        tx.commit().await?;
        // A genuinely different current family must never select the decoder
        // for the old normal request. Its paused viewing/history remain intact.
        let (_, next_context) = start(&f, !personal, device).await?;
        let before = domain_snapshot(&f).await?;
        let saved: Value = sqlx::query_scalar("SELECT response FROM channel_receipts WHERE owner_id=$1 AND command_id=$2")
            .bind(f.owner).bind(Uuid::parse_str(original["command_id"].as_str().unwrap())?).fetch_one(&f.pool).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        let acknowledged = tokio::time::timeout(
            std::time::Duration::from_secs(6),
            repo.command_receipt_only_in_transaction(
                &mut tx,
                &f.corpus,
                device,
                &original,
                negotiation(),
            ),
        )
        .await??;
        assert_eq!(serde_json::to_value(&acknowledged.mode)?, saved["mode"]);
        assert_eq!(
            acknowledged.receipt.mode_revision,
            saved["mode"]["revision"].as_u64().unwrap()
        );
        assert_eq!(
            acknowledged.receipt.session_revision,
            saved["session"]["revision"].as_u64()
        );
        assert!(
            acknowledged.receipt.replayed
                && !acknowledged.receipt.directive_current
        );
        assert!(
            acknowledged.session.is_none() && acknowledged.directive.is_none()
        );
        assert_ne!(
            serde_json::to_value(&acknowledged.mode)?,
            before["state"]["mode"]["document"]
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut changed = original.clone();
        *changed
            .pointer_mut("/command/observation/position_ms")
            .unwrap() = json!(124_000);
        let mut missing = original.clone();
        missing["command_id"] = json!(Uuid::now_v7());
        let mut extra = original.clone();
        extra
            .pointer_mut("/command/observation/ticket")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("ignored_nested_field".into(), json!(true));
        for (body, actual_device) in [
            (&changed, device),
            (&missing, device),
            (&extra, device),
            (&original, Uuid::now_v7()),
        ] {
            let mut tx = domain_tx(&f, &repo).await?;
            assert!(
                repo.command_receipt_only_in_transaction(
                    &mut tx,
                    &f.corpus,
                    actual_device,
                    body,
                    negotiation()
                )
                .await
                .is_err()
            );
            tx.commit().await?;
            assert_eq!(domain_snapshot(&f).await?, before);
        }
        let eof = progress(&next_context, device, true, 600_000);
        let (eof_body, eof_id) = match &eof {
            ProgressIdentity::Finite { request, .. } => {
                (serde_json::to_value(request)?, request.command_id)
            }
            ProgressIdentity::Personal { request, .. } => {
                (serde_json::to_value(request)?, request.command_id)
            }
            _ => unreachable!(),
        };
        let mut tx = domain_tx(&f, &repo).await?;
        let (closed, _) = applied(
            repo.finish_and_retain_in_transaction(
                &mut tx,
                &f.corpus,
                &FinishRequest {
                    command_id: Uuid::now_v7(),
                    source_device_id: device,
                    expected: next_context,
                    eof: eof.clone(),
                },
                negotiation(),
            )
            .await?,
        );
        tx.commit().await?;
        resume(&f, closed.continuation.unwrap(), device).await?;
        let before = domain_snapshot(&f).await?;
        // Existing public normal submission retains its exact envelope refusal.
        let normal_error = match &eof {
            ProgressIdentity::Finite { request, .. } => repo
                .command_qualified(f.owner, request.clone(), Some(1))
                .await
                .unwrap_err(),
            ProgressIdentity::Personal { request, .. } => repo
                .personal_command(f.owner, request.clone(), negotiation())
                .await
                .unwrap_err(),
            _ => unreachable!(),
        };
        assert!(
            matches!(normal_error, crate::error::MediaError::Conflict(code) if code == "channel_command_id_reused")
        );
        let saved: Value = sqlx::query_scalar("SELECT response FROM channel_receipts WHERE owner_id=$1 AND command_id=$2")
            .bind(f.owner).bind(eof_id).fetch_one(&f.pool).await?;
        let acknowledgement = repo
            .command_receipt_only_authorized(
                f.owner,
                device,
                eof_body.clone(),
                negotiation(),
            )
            .await?;
        assert_eq!(serde_json::to_value(&acknowledgement.mode)?, saved["mode"]);
        assert_eq!(acknowledgement.receipt.command_id, eof_id);
        assert_eq!(
            acknowledgement.receipt.mode_revision,
            saved["mode"]["revision"].as_u64().unwrap()
        );
        assert_eq!(
            acknowledgement.receipt.session_revision,
            saved["session"]["revision"].as_u64()
        );
        assert!(
            acknowledgement.session.is_none()
                && acknowledgement.directive.is_none()
        );
        assert!(
            acknowledgement.receipt.replayed
                && !acknowledgement.receipt.directive_current
        );
        assert_eq!(domain_snapshot(&f).await?, before);
        // Current authority is mandatory even for these minimal historical facts.
        let mut tx = domain_tx(&f, &repo).await?;
        sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1")
            .bind(f.owner).execute(&mut *tx).await?;
        assert!(
            repo.command_receipt_only_in_transaction(
                &mut tx,
                &f.corpus,
                device,
                &eof_body,
                negotiation()
            )
            .await
            .is_err()
        );
        let current = corpus_on(&mut tx, f.owner).await?;
        assert!(
            matches!(repo.command_receipt_only_in_transaction(&mut tx, &current, device, &eof_body, negotiation()).await,
            Err(crate::error::MediaError::Conflict(code)) if code == "channel_receipt_reconcile_required")
        );
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
    }
    Ok(())
}

fn unused_issuance_request(
    origin: PlaybackIssuanceOrigin,
    expected: DomainContext,
    device_id: Uuid,
) -> RetainNoDispatchPlaybackRequest {
    RetainNoDispatchPlaybackRequest {
        command_id: Uuid::now_v7(),
        device_id,
        origin,
        expected,
        dispatch_evidence: ChannelIssueDispatchEvidence::NoDispatchProven {
            proof: ChannelNoDispatchProof {
                operation_id: Uuid::now_v7(),
                execution_id: Uuid::now_v7(),
                receiver_incarnation: Uuid::now_v7(),
                control_epoch: 1,
                local_generation: 1,
            },
        },
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn unused_issuance_ordinary_resume_keeps_transferred_history_and_consumed_holds(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let source = Uuid::now_v7();
    let destination = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let context = ordinary(&f, source).await?;
    let id = current_viewing(&f, &context).await?;
    let transfer = TransferRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        destination_device_id: destination,
        expected: context.clone(),
        quiescent_heartbeat: progress(&context, source, false, 570_000),
        retained_continuation: None,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, prepared) = applied(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation(),
        )
        .await?,
    );
    let transferred = context_from_prepared(prepared.unwrap());
    tx.commit().await?;
    let proof = ChannelIssueDispatchEvidence::NoDispatchProven {
        proof: ChannelNoDispatchProof {
            operation_id: Uuid::now_v7(),
            execution_id: Uuid::now_v7(),
            receiver_incarnation: Uuid::now_v7(),
            control_epoch: 1,
            local_generation: 1,
        },
    };
    let retire_transfer = RetainNoDispatchTransferRequest {
        command_id: Uuid::now_v7(),
        device_id: destination,
        origin: transfer,
        expected: transferred,
        dispatch_evidence: proof.clone(),
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.retain_no_dispatch_transfer_in_transaction(
            &mut tx,
            &f.corpus,
            &retire_transfer,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let original_hold = held.continuation.unwrap();
    let (origin, current) = resume(&f, original_hold, destination).await?;
    let ChannelIssuanceOrigin::Resume {
        request: original_resume,
    } = origin
    else {
        unreachable!()
    };
    let request = unused_issuance_request(
        PlaybackIssuanceOrigin::OrdinaryResume {
            request: original_resume.clone(),
        },
        current.clone(),
        destination,
    );
    let before = domain_snapshot(&f).await?;
    assert_eq!(viewing(&before, id)["position_ms"], 570_000);
    assert_eq!(viewing(&before, id)["completion_recorded"], true);
    assert_eq!(
        token(&before, original_hold)["consumed_command_id"],
        json!(original_resume.command_id)
    );
    for variant in 0..5 {
        let mut wrong = request.clone();
        match variant {
            0 => {
                wrong.dispatch_evidence =
                    ChannelIssueDispatchEvidence::EffectUnknown
            }
            1 => wrong.device_id = source,
            2 => {
                if let PlaybackIssuanceOrigin::OrdinaryResume { request } =
                    &mut wrong.origin
                {
                    request.continuation.token_id = Uuid::now_v7();
                }
            }
            3 => {
                if let DomainContext::Ordinary { binding, .. } =
                    &mut wrong.expected
                {
                    binding.revision += 1;
                }
            }
            4 => {
                if let DomainContext::Ordinary {
                    viewing_revision, ..
                } = &mut wrong.expected
                {
                    *viewing_revision += 1;
                }
            }
            _ => unreachable!(),
        }
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            repo.retain_no_dispatch_playback_in_transaction(
                &mut tx,
                &f.corpus,
                &wrong,
                negotiation()
            )
            .await
            .is_err()
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
    }
    // A current GET/context revision cannot reinterpret an observed delivery as unused.
    let mut tx = domain_tx(&f, &repo).await?;
    let ProgressIdentity::Ordinary {
        request: sample, ..
    } = progress(&current, destination, false, 580_000)
    else {
        unreachable!()
    };
    ledger::observe_ordinary_viewing_in_transaction(
        &mut tx,
        &f.corpus,
        destination,
        id,
        &sample,
    )
    .await?;
    let mut observed = request.clone();
    observed.expected = repo
        .current_domain_context_in_transaction(
            &mut tx,
            &f.corpus,
            destination,
            &current,
        )
        .await?;
    assert!(
        repo.retain_no_dispatch_playback_in_transaction(
            &mut tx,
            &f.corpus,
            &observed,
            negotiation()
        )
        .await
        .is_err()
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    applied(
        repo.retain_no_dispatch_playback_in_transaction(
            &mut tx,
            &f.corpus,
            &request,
            negotiation(),
        )
        .await?,
    );
    assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (retained, p) = applied(
        repo.retain_no_dispatch_playback_in_transaction(
            &mut tx,
            &f.corpus,
            &request,
            negotiation(),
        )
        .await?,
    );
    assert_eq!(retained.outcome, DomainOutcome::Retained);
    assert!(
        p.is_none()
            && retained.issued.is_none()
            && retained.observation_command_id.is_none()
    );
    tx.commit().await?;
    let after = domain_snapshot(&f).await?;
    unchanged_progress(&before, &after);
    unchanged_history(&before, &after, id);
    assert_eq!(viewing(&after, id)["device_id"], json!(destination));
    assert_eq!(viewing(&after, id)["delivery_id"], Value::Null);
    assert_eq!(token(&after, original_hold), token(&before, original_hold));
    let hold = retained.continuation.unwrap();
    assert_ne!(hold, original_hold);
    let (_, recovered) = resume(&f, hold, destination).await?;
    assert_eq!(current_viewing(&f, &recovered).await?, id);
    let recovered_state = domain_snapshot(&f).await?;
    unchanged_history(&before, &recovered_state, id);
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.retain_no_dispatch_playback_in_transaction(&mut tx, &f.corpus, &request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == retained)
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, recovered_state);
    assert_eq!(
        token(&recovered_state, original_hold),
        token(&before, original_hold)
    );
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn unused_issuance_channel_step_keeps_advancement_and_resumes_the_new_item(
    pool: PgPool,
) -> Result<()> {
    for personal in [false, true] {
        let mut f = fixture(&pool).await?;
        another_episode(&mut f, 2).await?;
        let device = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        let source = if personal {
            let preview = repo
                .personal_preview(
                    f.owner,
                    PersonalChannelPreviewRequest {
                        channel_id: None,
                        expected_definition_revision: None,
                        draft: PersonalChannelDraft {
                            title: "Two real Skip sources".into(),
                            source_order: SourceOrder::Ordered,
                            turn_length: TurnLength::EpisodeCount {
                                episodes: 2,
                            },
                            sources: vec![
                                SourceEntryDraft {
                                    source_id: Uuid::now_v7(),
                                    source: PersonalChannelSource::Series {
                                        media_id: f.series,
                                    },
                                    collection_processing:
                                        CollectionProcessing::AfterTurn,
                                    progress_policy:
                                        ChannelProgressPolicy::Ordinary,
                                    independent_start: None,
                                    caught_up: CaughtUpBehavior::Wait,
                                },
                                SourceEntryDraft {
                                    source_id: Uuid::now_v7(),
                                    source: PersonalChannelSource::Collection {
                                        collection_id: f.collection,
                                    },
                                    collection_processing:
                                        CollectionProcessing::AfterTurn,
                                    progress_policy:
                                        ChannelProgressPolicy::Independent,
                                    independent_start: Some(
                                        IndependentStart::Beginning,
                                    ),
                                    caught_up: CaughtUpBehavior::Wait,
                                },
                            ],
                        },
                    },
                    negotiation(),
                )
                .await?;
            let saved = repo
                .save_personal(
                    f.owner,
                    SaveChannelRequest {
                        preview_id: preview.preview_id,
                        command_id: Uuid::now_v7(),
                    },
                    negotiation(),
                )
                .await?;
            start_existing(&f, true, saved.id, saved.revision, device)
                .await?
                .1
        } else {
            let (_, initial) = start(&f, false, device).await?;
            let ProgressIdentity::Finite {
                request: checkpoint,
                ..
            } = progress(&initial, device, false, 123_000)
            else {
                unreachable!()
            };
            let mut tx = domain_tx(&f, &repo).await?;
            repo.command_with_source_in_transaction(
                &mut tx,
                f.owner,
                checkpoint,
                Some(1),
            )
            .await?;
            let latest = repo
                .current_domain_context_in_transaction(
                    &mut tx, &f.corpus, device, &initial,
                )
                .await?;
            tx.commit().await?;
            latest
        };
        let old_id = current_viewing(&f, &source).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        let (origin, issued, prepared) = if personal {
            let DomainContext::Personal {
                ticket,
                mode_revision,
                session_revision,
                ..
            } = &source
            else {
                unreachable!()
            };
            let raw = PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: *mode_revision,
                expected_session_revision: Some(*session_revision),
                expected_definition_revision: Some(1),
                command: PersonalChannelCommand::SkipTurn {
                    ticket: ticket.clone(),
                    observation: Some(PersonalChannelPlaybackObservation {
                        ticket: ticket.clone(),
                        local_engine_generation: 1,
                        event_sequence: 1,
                        position_ms: 123_000,
                        duration_ms: Some(600_000),
                    }),
                },
            };
            let (receipt, prepared) = applied(
                repo.skip_personal_turn_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &source,
                    &raw,
                    negotiation(),
                )
                .await?,
            );
            assert_eq!(receipt.observation_command_id, Some(raw.command_id));
            (
                PlaybackIssuanceOrigin::PersonalSkip {
                    expected: source.clone(),
                    request: raw,
                },
                receipt,
                prepared,
            )
        } else {
            let raw = finite_next(&source, device);
            let (receipt, prepared) = applied(
                repo.next_finite_item_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &source,
                    &raw,
                    negotiation(),
                )
                .await?,
            );
            (
                PlaybackIssuanceOrigin::FiniteNext {
                    expected: source.clone(),
                    request: raw,
                },
                receipt,
                prepared,
            )
        };
        let current = context_from_prepared(prepared.unwrap());
        tx.commit().await?;
        let id = current_viewing(&f, &current).await?;
        assert_ne!(id, old_id);
        if let (
            DomainContext::Personal { ticket: old, .. },
            DomainContext::Personal { ticket: new, .. },
        ) = (&source, &current)
        {
            assert_ne!(
                old.viewing_binding.turn_id,
                new.viewing_binding.turn_id
            );
            assert_ne!(
                old.viewing_binding.source_id,
                new.viewing_binding.source_id
            );
        }
        let request = unused_issuance_request(origin, current.clone(), device);
        let before = domain_snapshot(&f).await?;
        assert_eq!(viewing(&before, old_id)["position_ms"], 123_000);
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            repo.current_domain_context_in_transaction(
                &mut tx, &f.corpus, device, &source
            )
            .await
            .is_err()
        );
        tx.rollback().await?;
        for variant in 0..4 {
            let mut wrong = request.clone();
            match variant {
                0 => {
                    wrong.dispatch_evidence =
                        ChannelIssueDispatchEvidence::EffectUnknown
                }
                1 => match &mut wrong.origin {
                    PlaybackIssuanceOrigin::FiniteNext {
                        expected:
                            DomainContext::Finite {
                                viewing_revision, ..
                            },
                        ..
                    }
                    | PlaybackIssuanceOrigin::PersonalSkip {
                        expected:
                            DomainContext::Personal {
                                viewing_revision, ..
                            },
                        ..
                    } => *viewing_revision += 1,
                    _ => unreachable!(),
                },
                2 => wrong.expected = source.clone(),
                3 => match &mut wrong.expected {
                    DomainContext::Finite {
                        viewing_revision, ..
                    }
                    | DomainContext::Personal {
                        viewing_revision, ..
                    } => *viewing_revision += 1,
                    _ => unreachable!(),
                },
                _ => unreachable!(),
            }
            let mut tx = domain_tx(&f, &repo).await?;
            assert!(
                repo.retain_no_dispatch_playback_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &wrong,
                    negotiation()
                )
                .await
                .is_err()
            );
            tx.commit().await?;
            assert_eq!(domain_snapshot(&f).await?, before);
        }
        // A legitimate new delivery sample prevents unused retention; rollback
        // this independent sample before proving the original positive failure.
        let mut tx = domain_tx(&f, &repo).await?;
        match progress(&current, device, false, 150_000) {
            ProgressIdentity::Finite { request, .. } => {
                repo.command_with_source_in_transaction(
                    &mut tx,
                    f.owner,
                    request,
                    Some(1),
                )
                .await?;
            }
            ProgressIdentity::Personal { request, .. } => {
                repo.personal_command_in_transaction(
                    &mut tx,
                    f.owner,
                    request,
                    negotiation(),
                )
                .await?;
            }
            _ => unreachable!(),
        }
        let mut observed = request.clone();
        observed.expected = repo
            .current_domain_context_in_transaction(
                &mut tx, &f.corpus, device, &current,
            )
            .await?;
        assert!(
            repo.retain_no_dispatch_playback_in_transaction(
                &mut tx,
                &f.corpus,
                &observed,
                negotiation()
            )
            .await
            .is_err()
        );
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        applied(
            repo.retain_no_dispatch_playback_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        let (retained, prepared) = applied(
            repo.retain_no_dispatch_playback_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(
            prepared.is_none()
                && retained.issued.is_none()
                && retained.observation_command_id.is_none()
        );
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        unchanged_progress(&before, &after);
        unchanged_protected(&before, &after, channel_of(&current));
        unchanged_history(&before, &after, id);
        assert_eq!(viewing(&before, old_id), viewing(&after, old_id));
        let hold = retained.continuation.unwrap();
        let (_, recovered) = resume(&f, hold, device).await?;
        assert_eq!(current_viewing(&f, &recovered).await?, id);
        assert_eq!(occurrence_of(&recovered), occurrence_of(&current));
        if let (
            DomainContext::Personal { ticket: a, .. },
            DomainContext::Personal { ticket: b, .. },
        ) = (&current, &recovered)
        {
            assert_eq!(a.viewing_binding, b.viewing_binding);
        }
        let recovered_state = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            matches!(repo.retain_no_dispatch_playback_in_transaction(&mut tx, &f.corpus, &request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == retained)
        );
        tx.commit().await?;
        assert_eq!(domain_snapshot(&f).await?, recovered_state);
        assert_eq!(viewing(&before, old_id), viewing(&recovered_state, old_id));
        // Canonical no-load steps have no new issuance to retain.
        if personal {
            empty_schedule::clear_future_sources(
                &repo,
                f.owner,
                channel_of(&recovered),
                negotiation(),
            )
            .await?;
        }
        let before_no_load = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        let (origin, no_load) = if personal {
            let DomainContext::Personal {
                ticket,
                mode_revision,
                session_revision,
                ..
            } = &recovered
            else {
                unreachable!()
            };
            let raw = PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: *mode_revision,
                expected_session_revision: Some(*session_revision),
                expected_definition_revision: None,
                command: PersonalChannelCommand::SkipTurn {
                    ticket: ticket.clone(),
                    observation: None,
                },
            };
            let (receipt, p) = applied(
                repo.skip_personal_turn_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &recovered,
                    &raw,
                    negotiation(),
                )
                .await?,
            );
            assert_eq!(receipt.outcome, DomainOutcome::Waiting);
            assert!(p.is_none());
            (
                PlaybackIssuanceOrigin::PersonalSkip {
                    expected: recovered.clone(),
                    request: raw,
                },
                receipt,
            )
        } else {
            let raw = finite_next(&recovered, device);
            let (receipt, p) = applied(
                repo.next_finite_item_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &recovered,
                    &raw,
                    negotiation(),
                )
                .await?,
            );
            assert!(p.is_none());
            (
                PlaybackIssuanceOrigin::FiniteNext {
                    expected: recovered.clone(),
                    request: raw,
                },
                receipt,
            )
        };
        assert!(no_load.issued.is_none());
        let missing = unused_issuance_request(origin, recovered, device);
        assert!(
            repo.retain_no_dispatch_playback_in_transaction(
                &mut tx,
                &f.corpus,
                &missing,
                negotiation()
            )
            .await
            .is_err()
        );
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before_no_load);
        assert_eq!(
            issued.command_id,
            match &request.origin {
                PlaybackIssuanceOrigin::FiniteNext { request, .. } =>
                    request.command_id,
                PlaybackIssuanceOrigin::PersonalSkip { request, .. } =>
                    request.command_id,
                _ => unreachable!(),
            }
        );
    }
    Ok(())
}
