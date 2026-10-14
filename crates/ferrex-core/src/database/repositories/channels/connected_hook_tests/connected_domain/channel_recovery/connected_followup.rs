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
        let request = PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(),
            device_id: device,
            expected_mode_revision: *mode_revision,
            expected_session_revision: Some(*session_revision),
            expected_definition_revision: if no_load { None } else { Some(1) },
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
