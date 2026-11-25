//! Exact unused-delivery retention and permanent-return supersession.
//! Reuses accepted disposable fixtures; Services proves receiver/outer phases.
use super::*;
mod connected_followup;

async fn definition(f: &Fixture, personal: bool) -> Result<(Uuid, u64)> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    if personal {
        let preview = repo
            .personal_preview(
                f.owner,
                PersonalChannelPreviewRequest {
                    channel_id: None,
                    expected_definition_revision: None,
                    draft: PersonalChannelDraft {
                        title: "Recovery protected turn".into(),
                        source_order: SourceOrder::Ordered,
                        turn_length: TurnLength::EpisodeCount { episodes: 2 },
                        sources: vec![SourceEntryDraft {
                            source_id: Uuid::now_v7(),
                            source: PersonalChannelSource::Series {
                                media_id: f.series,
                            },
                            collection_processing:
                                CollectionProcessing::AfterTurn,
                            progress_policy: ChannelProgressPolicy::Independent,
                            independent_start: Some(
                                IndependentStart::Beginning,
                            ),
                            caught_up: CaughtUpBehavior::Wait,
                        }],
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
        Ok((saved.id, saved.revision))
    } else {
        let preview = repo
            .collection_preview(
                f.owner,
                CollectionChannelPreviewRequest {
                    title: "Recovery protected lineup".into(),
                    collection_id: f.collection,
                    policy: ChannelPolicy::default(),
                },
                Some(1),
            )
            .await?;
        let saved = repo
            .save_qualified(
                f.owner,
                SaveChannelRequest {
                    preview_id: preview.preview_id,
                    command_id: Uuid::now_v7(),
                },
                Some(1),
            )
            .await?;
        Ok((saved.id, saved.revision))
    }
}
async fn start(
    f: &Fixture,
    personal: bool,
    device: Uuid,
) -> Result<(ChannelIssuanceOrigin, DomainContext)> {
    let (id, revision) = definition(f, personal).await?;
    start_existing(f, personal, id, revision, device).await
}
async fn start_existing(
    f: &Fixture,
    personal: bool,
    id: Uuid,
    revision: u64,
    device: Uuid,
) -> Result<(ChannelIssuanceOrigin, DomainContext)> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let session = if personal {
        repo.personal_session(f.owner, id, negotiation())
            .await?
            .revision
    } else {
        repo.session(f.owner, id).await?.revision
    };
    let mut tx = domain_tx(f, &repo).await?;
    let mode = repo
        .lock_connected_sources_in_transaction(&mut tx, &f.corpus, &[id], &[])
        .await?;
    let request = StartChannelRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: device,
        target: if personal {
            StartChannelTarget::Personal { channel_id: id }
        } else {
            StartChannelTarget::Finite { channel_id: id }
        },
        expected_mode_revision: mode.revision,
        expected_session_revision: session,
        expected_definition_revision: revision,
    };
    let (_, prepared) = applied(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &request,
            negotiation(),
        )
        .await?,
    );
    let context = context_from_prepared(prepared.unwrap());
    tx.commit().await?;
    Ok((ChannelIssuanceOrigin::Start { request }, context))
}
async fn resume(
    f: &Fixture,
    reference: ContinuationRef,
    device: Uuid,
) -> Result<(ChannelIssuanceOrigin, DomainContext)> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let request = ResumeRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: device,
        continuation: reference,
    };
    let mut tx = domain_tx(f, &repo).await?;
    let (_, prepared) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &request,
            negotiation(),
        )
        .await?,
    );
    let context = context_from_prepared(prepared.unwrap());
    tx.commit().await?;
    Ok((ChannelIssuanceOrigin::Resume { request }, context))
}
fn retained_request(
    origin: ChannelIssuanceOrigin,
    context: DomainContext,
    device: Uuid,
) -> RetainNoDispatchChannelRequest {
    RetainNoDispatchChannelRequest {
        command_id: Uuid::now_v7(),
        device_id: device,
        origin,
        expected: context,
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
fn channel_of(context: &DomainContext) -> Uuid {
    match context {
        DomainContext::Finite { ticket, .. } => ticket.channel_id,
        DomainContext::Personal { ticket, .. } => ticket.ticket.channel_id,
        _ => unreachable!(),
    }
}
fn occurrence_of(context: &DomainContext) -> Uuid {
    match context {
        DomainContext::Finite { ticket, .. } => ticket.occurrence_id,
        DomainContext::Personal { ticket, .. } => ticket.ticket.occurrence_id,
        _ => unreachable!(),
    }
}
fn viewing(snapshot: &Value, id: Uuid) -> &Value {
    snapshot["state"]["viewings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["viewing_id"] == json!(id))
        .unwrap()
}
fn token(snapshot: &Value, reference: ContinuationRef) -> &Value {
    snapshot["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["token_id"] == json!(reference.token_id))
        .unwrap()
}
fn protected(snapshot: &Value, channel: Uuid) -> &Value {
    &snapshot["state"]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(channel))
        .unwrap()["document"]
}
fn unchanged_progress(before: &Value, after: &Value) {
    for field in [
        "turns",
        "execution",
        "cursors",
        "items",
        "sources",
        "events",
        "global",
        "ordinary",
        "completed",
        "episode",
        "mutations",
        "watch_fence",
    ] {
        assert_eq!(
            after["state"][field], before["state"][field],
            "recovery changed {field}"
        );
    }
}
fn unchanged_protected(before: &Value, after: &Value, channel: Uuid) {
    let before = protected(before, channel);
    let after = protected(after, channel);
    assert_eq!(after["definition"], before["definition"]);
    for field in [
        "id",
        "channel_id",
        "schema_version",
        "definition_revision",
        "lineup",
        "cursor",
        "current_turn",
        "item_index",
        "position_ms",
        "duration_ms",
        "source_states",
        "round",
        "has_started",
    ] {
        assert_eq!(
            after["session"][field], before["session"][field],
            "retention changed protected {field}"
        );
    }
}
fn unchanged_history(before: &Value, after: &Value, id: Uuid) {
    for field in [
        "viewing_id",
        "canonical_media_key",
        "media_id",
        "progress_policy",
        "channel_id",
        "cursor_id",
        "cursor_cycle",
        "finite_session_id",
        "finite_lineup_id",
        "finite_occurrence_id",
        "position_ms",
        "duration_ms",
        "completion_recorded",
        "playback_closed",
    ] {
        assert_eq!(
            viewing(after, id)[field],
            viewing(before, id)[field],
            "retirement changed lifetime {field}"
        );
    }
}
async fn held(
    f: &Fixture,
    context: DomainContext,
    device: Uuid,
) -> Result<ContinuationRef> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let request = SuspendRequest {
        command_id: Uuid::now_v7(),
        source_device_id: device,
        heartbeat: progress(&context, device, false, 123_000),
        expected: context,
    };
    let mut tx = domain_tx(f, &repo).await?;
    let (receipt, prepared) = applied(
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &request,
            negotiation(),
        )
        .await?,
    );
    assert!(prepared.is_none());
    tx.commit().await?;
    Ok(receipt.continuation.unwrap())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn no_dispatch_start_and_observed_redelivery_keep_exact_current_and_lifetime_history(
    pool: PgPool,
) -> Result<()> {
    for personal in [false, true] {
        let mut f = fixture(&pool).await?;
        another_episode(&mut f, 2).await?;
        let device = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        let (origin, context) = start(&f, personal, device).await?;
        let request = retained_request(origin, context.clone(), device);
        let before = domain_snapshot(&f).await?;
        let mut wrong = request.clone();
        wrong.command_id = Uuid::now_v7();
        wrong.dispatch_evidence = ChannelIssueDispatchEvidence::EffectUnknown;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &wrong,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Unsupported
        ));
        tx.rollback().await?;
        let mut wrong = request.clone();
        wrong.command_id = Uuid::now_v7();
        match &mut wrong.origin {
            ChannelIssuanceOrigin::Start { request } => {
                request.command_id = Uuid::now_v7()
            }
            _ => unreachable!(),
        }
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &wrong,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.rollback().await?;
        let mut wrong = request.clone();
        wrong.command_id = Uuid::now_v7();
        wrong.device_id = Uuid::now_v7();
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &wrong,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::InvalidRequest
        ));
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        let (_, p) = applied(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(p.is_none());
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, p) = applied(
            repo.retain_no_dispatch_channel_in_transaction(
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
        assert_eq!(receipt.outcome, DomainOutcome::Retained);
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        unchanged_progress(&before, &after);
        unchanged_protected(&before, &after, channel_of(&context));
        assert_eq!(
            after["state"]["mode"]["document"]["active_channel_id"],
            Value::Null
        );
        assert_eq!(
            protected(&after, channel_of(&context))["session"]["ticket"],
            Value::Null
        );
        assert_eq!(
            before["state"]["viewings"].as_array().unwrap().len(),
            after["state"]["viewings"].as_array().unwrap().len()
        );
        let reference = receipt.continuation.unwrap();
        let id: Uuid = serde_json::from_value(
            token(&after, reference)["payload"]["original_viewing"].clone(),
        )?;
        unchanged_history(&before, &after, id);
        assert_eq!(viewing(&after, id)["delivery_id"], Value::Null);
        assert_eq!(viewing(&after, id)["playback_closed"], false);
        let (resume_origin, resumed) = resume(&f, reference, device).await?;
        assert_eq!(occurrence_of(&resumed), occurrence_of(&context));
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            matches!(repo.retain_no_dispatch_channel_in_transaction(&mut tx,&f.corpus,&request,negotiation()).await?,DomainHookResult::Replayed {receipt:r} if r==receipt)
        );
        tx.rollback().await?;
        let current = domain_snapshot(&f).await?;
        assert_eq!(
            token(&current, reference)["consumed_command_id"],
            json!(match resume_origin {
                ChannelIssuanceOrigin::Resume { request } => request.command_id,
                _ => unreachable!(),
            })
        );

        // A valid earlier sample survives a later unused delivery of this viewer.
        let prior = held(&f, resumed, device).await?;
        let (origin, redelivered) = resume(&f, prior, device).await?;
        let request = retained_request(origin, redelivered.clone(), device);
        let before = domain_snapshot(&f).await?;
        assert_eq!(viewing(&before, id)["position_ms"], 123_000);
        assert_eq!(viewing(&before, id)["duration_ms"], 600_000);
        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, p) = applied(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(p.is_none());
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        unchanged_progress(&before, &after);
        unchanged_history(&before, &after, id);
        unchanged_protected(&before, &after, channel_of(&context));
        assert_eq!(token(&after, prior), token(&before, prior));
        let (origin, resumed) =
            resume(&f, receipt.continuation.unwrap(), device).await?;
        let changed = retained_request(origin, resumed.clone(), device);
        let reporter = progress(&resumed, device, false, 124_000);
        let mut tx = domain_tx(&f, &repo).await?;
        match reporter {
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
        tx.commit().await?;
        let before = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &changed,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
    }
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn no_dispatch_after_eof_resume_keeps_consumed_input_and_distinct_current_hold(
    pool: PgPool,
) -> Result<()> {
    for personal in [false, true] {
        let mut f = fixture(&pool).await?;
        let second = another_episode(&mut f, 2).await?;
        let device = Uuid::now_v7();
        let repo = PostgresChannelRepository::new(f.pool.clone());
        let (_, context) = start(&f, personal, device).await?;
        let finish = FinishRequest {
            command_id: Uuid::now_v7(),
            source_device_id: device,
            eof: progress(&context, device, true, 600_000),
            expected: context,
        };
        let mut tx = domain_tx(&f, &repo).await?;
        let (eof, p) = applied(
            repo.finish_and_retain_in_transaction(
                &mut tx,
                &f.corpus,
                &finish,
                negotiation(),
            )
            .await?,
        );
        assert!(p.is_none());
        tx.commit().await?;
        let reference = eof.continuation.unwrap();
        let (origin, current) = resume(&f, reference, device).await?;
        let before = domain_snapshot(&f).await?;
        let original = token(&before, reference).clone();
        assert_eq!(original["kind"], "after_eof");
        assert!(!original["consumed_command_id"].is_null());
        let request = retained_request(origin, current.clone(), device);
        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, p) = applied(
            repo.retain_no_dispatch_channel_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(p.is_none());
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        unchanged_progress(&before, &after);
        unchanged_protected(&before, &after, channel_of(&current));
        assert_eq!(token(&after, reference), &original);
        let held = receipt.continuation.unwrap();
        assert_ne!(held, reference);
        assert_eq!(token(&after, held)["kind"], "open_item");
        assert_eq!(
            token(&after, held)["created_command_id"],
            json!(request.command_id)
        );
        let (origin, resumed) = resume(&f, held, device).await?;
        assert_eq!(occurrence_of(&resumed), occurrence_of(&current));
        match &resumed {
            DomainContext::Finite { ticket, .. } => {
                assert_eq!(ticket.media_id, second)
            }
            DomainContext::Personal { ticket, .. } => {
                assert_eq!(ticket.ticket.media_id, second)
            }
            _ => unreachable!(),
        }
        let end = domain_snapshot(&f).await?;
        assert_eq!(token(&end, reference), &original);
        assert_eq!(
            token(&end, held)["consumed_command_id"],
            json!(match origin {
                ChannelIssuanceOrigin::Resume { request } => request.command_id,
                _ => unreachable!(),
            })
        );
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            matches!(repo.retain_no_dispatch_channel_in_transaction(&mut tx,&f.corpus,&request,negotiation()).await?,DomainHookResult::Replayed {receipt:r} if r==receipt)
        );
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, end);
    }
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn permanent_now_return_supersession_is_atomic_factual_and_precedes_overlap_close(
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
        let oneoff = ordinary(&f, device).await?;
        let binding = match &oneoff {
            DomainContext::Ordinary { binding, .. } => binding.clone(),
            _ => unreachable!(),
        };
        let stop = OrdinaryViewingObservationRequest {
            command_id: Uuid::now_v7(),
            binding: binding.clone(),
            expected_viewing_revision: row_revision(&f, binding.viewing_id)
                .await?,
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms: 124_000,
            duration_ms: Some(600_000),
            terminal: OrdinaryViewingTerminal::Stop,
        };
        let request = SupersedeChannelReturnRequest {
            command_id: Uuid::now_v7(),
            device_id: device,
            continuation: reference,
            expected_mode_revision: repo
                .mode_negotiated(f.owner, negotiation())
                .await?
                .mode
                .revision,
        };
        let before = domain_snapshot(&f).await?;
        for wrong in [
            SupersedeChannelReturnRequest {
                command_id: Uuid::now_v7(),
                device_id: Uuid::now_v7(),
                ..request.clone()
            },
            SupersedeChannelReturnRequest {
                command_id: Uuid::now_v7(),
                expected_mode_revision: request.expected_mode_revision + 1,
                ..request.clone()
            },
        ] {
            let mut tx = domain_tx(&f, &repo).await?;
            assert!(matches!(
                repo.supersede_channel_return_in_transaction(
                    &mut tx,
                    &f.corpus,
                    &wrong,
                    negotiation()
                )
                .await
                .unwrap_err(),
                DomainHookError::Superseded
            ));
            tx.rollback().await?;
        }
        // Real admitted ordinary progress changes the saved mutation fence. The
        // opposite ordering must refuse rather than relax the opaque return.
        let mut tx = domain_tx(&f, &repo).await?;
        repo.lock_connected_sources_in_transaction(
            &mut tx,
            &f.corpus,
            &[channel],
            &[reference],
        )
        .await?;
        ledger::observe_ordinary_viewing_in_transaction(
            &mut tx,
            &f.corpus,
            device,
            binding.viewing_id,
            &stop,
        )
        .await?;
        assert!(matches!(
            repo.supersede_channel_return_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
        let mut tx = domain_tx(&f, &repo).await?;
        let (_, p) = applied(
            repo.supersede_channel_return_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert!(p.is_none());
        ledger::observe_ordinary_viewing_in_transaction(
            &mut tx,
            &f.corpus,
            device,
            binding.viewing_id,
            &stop,
        )
        .await?;
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);

        let mut tx = domain_tx(&f, &repo).await?;
        let (receipt, p) = applied(
            repo.supersede_channel_return_in_transaction(
                &mut tx,
                &f.corpus,
                &request,
                negotiation(),
            )
            .await?,
        );
        assert_eq!(receipt.outcome, DomainOutcome::ReturnSuperseded);
        assert!(
            p.is_none()
                && receipt.observation_command_id.is_none()
                && receipt.continuation.is_none()
                && receipt.issued.is_none()
        );
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        for field in [
            "channels",
            "mode",
            "turns",
            "execution",
            "cursors",
            "items",
            "sources",
            "viewings",
            "events",
            "global",
            "ordinary",
            "completed",
            "episode",
            "mutations",
            "watch_fence",
            "channel_receipts",
        ] {
            assert_eq!(
                after["state"][field], before["state"][field],
                "supersession wrote {field}"
            );
        }
        for field in ["payload", "kind", "created_command_id", "created_at"] {
            assert_eq!(
                token(&after, reference)[field],
                token(&before, reference)[field]
            );
        }
        assert_eq!(
            token(&after, reference)["consumed_command_id"],
            json!(request.command_id)
        );
        let mut tx = domain_tx(&f, &repo).await?;
        ledger::observe_ordinary_viewing_in_transaction(
            &mut tx,
            &f.corpus,
            device,
            binding.viewing_id,
            &stop,
        )
        .await?;
        assert!(
            matches!(repo.supersede_channel_return_in_transaction(&mut tx,&f.corpus,&request,negotiation()).await?,DomainHookResult::Replayed {receipt:r} if r==receipt)
        );
        tx.commit().await?;
        let after = domain_snapshot(&f).await?;
        let fresh = SupersedeChannelReturnRequest {
            command_id: Uuid::now_v7(),
            ..request.clone()
        };
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.supersede_channel_return_in_transaction(
                &mut tx,
                &f.corpus,
                &fresh,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Consumed
        ));
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, after);
        // A second return made stale by an actual new channel Start cannot be
        // consumed by reconstructing a current mode around its old payload.
        let (_, context) =
            start_existing(&f, personal, channel, 1, device).await?;
        let second = held(&f, context, device).await?;
        let mode = repo
            .mode_negotiated(f.owner, negotiation())
            .await?
            .mode
            .revision;
        let (_, active) =
            start_existing(&f, personal, channel, 1, device).await?;
        let stale = SupersedeChannelReturnRequest {
            command_id: Uuid::now_v7(),
            device_id: device,
            continuation: second,
            expected_mode_revision: mode,
        };
        let before = domain_snapshot(&f).await?;
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.supersede_channel_return_in_transaction(
                &mut tx,
                &f.corpus,
                &stale,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.rollback().await?;
        let current = match active {
            DomainContext::Finite { mode_revision, .. }
            | DomainContext::Personal { mode_revision, .. } => mode_revision,
            _ => unreachable!(),
        };
        let stale = SupersedeChannelReturnRequest {
            command_id: Uuid::now_v7(),
            expected_mode_revision: current,
            ..stale
        };
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(matches!(
            repo.supersede_channel_return_in_transaction(
                &mut tx,
                &f.corpus,
                &stale,
                negotiation()
            )
            .await
            .unwrap_err(),
            DomainHookError::Superseded
        ));
        tx.rollback().await?;
        assert_eq!(domain_snapshot(&f).await?, before);
    }
    Ok(())
}
