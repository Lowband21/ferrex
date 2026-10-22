use super::*;
use ferrex_core::database::repositories::channels::PostgresChannelRepository;

pub(super) struct Pair {
    pub(super) actor: CompanionActor,
    pub(super) incarnation: Uuid,
    pub(super) client: Uuid,
    pub(super) grant: ConnectedGrant,
    pub(super) snapshot: ReceiverSnapshot,
}

pub(super) async fn pair(f: &mut Fixture) -> Result<Pair> {
    f.repo = f
        .repo
        .clone()
        .with_connected_queue()
        .with_connected_transfers()
        .with_connected_idle_starts()
        .with_connected_ordinary_replacements();
    for action in [
        ActionKind::Transfer,
        ActionKind::PlaySelected,
        ActionKind::QueueMove,
        ActionKind::QueueRemove,
    ] {
        if !f.snapshot.capabilities.actions.contains(&action) {
            f.snapshot.capabilities.actions.push(action);
        }
    }
    for context in [
        ContextKind::Ordinary,
        ContextKind::FiniteChannel,
        ContextKind::PersonalChannel,
    ] {
        if !f.snapshot.capabilities.contexts.contains(&context) {
            f.snapshot.capabilities.contexts.push(context);
        }
    }
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let target = f
        .repo
        .register(
            f.sibling,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: None,
                platform: ReceiverPlatform::AndroidPhone,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    let mut snapshot = f.snapshot.clone();
    snapshot.fence = ReceiverFence {
        incarnation: target.incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    snapshot.sequence = 1;
    snapshot.context = None;
    snapshot.position = None;
    snapshot.state = RuntimeState::Idle;
    f.repo
        .publish_connected_state(
            f.sibling,
            target.incarnation,
            snapshot.clone(),
        )
        .await?;
    let selection = f
        .repo
        .select(
            f.controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: target.device_session_id,
                expected_incarnation: target.incarnation,
            },
        )
        .await?;
    let grant = f
        .repo
        .connect_selection(
            f.controller,
            ConnectSelection {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                selection_grant_id: selection.grant_id,
                expected_revision: selection.revision as u64,
            },
        )
        .await?;
    Ok(Pair {
        actor: f.sibling,
        incarnation: target.incarnation,
        client: target.client_device_id,
        grant,
        snapshot,
    })
}

pub(super) async fn transfer_request(
    f: &Fixture,
    pair: &Pair,
) -> Result<SubmitTransfer> {
    let source_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let destination_queue = f
        .repo
        .read_own_connected_queue(pair.actor, pair.incarnation)
        .await?;
    let now = Utc::now();
    Ok(SubmitTransfer {
        version: 1,
        operation_id: Uuid::now_v7(),
        issued_at: now,
        expires_at: now + Duration::seconds(30),
        source: TransferEndpoint {
            grant_id: f.grant.grant_id,
            grant_revision: f.grant.revision,
            expected: f.snapshot.expected(),
            expected_queue_revision: source_queue.revision,
        },
        destination: TransferEndpoint {
            grant_id: pair.grant.grant_id,
            grant_revision: pair.grant.revision,
            expected: pair.snapshot.expected(),
            expected_queue_revision: destination_queue.revision,
        },
        destination_placement: Placement::Now,
    })
}

pub(super) async fn delivered(
    f: &Fixture,
    pair: &Pair,
    request: &SubmitTransfer,
) -> Result<TransferReceipt> {
    for (actor, incarnation) in
        [(f.receiver, f.incarnation), (pair.actor, pair.incarnation)]
    {
        let page = f
            .repo
            .connected_transfer_events(actor, &f.corpus, incarnation, 0)
            .await?;
        let event = page
            .events
            .iter()
            .find(|e| e.delivery.receipt.operation_id == request.operation_id)
            .unwrap();
        f.repo
            .connected_transfer_delivered(
                actor,
                event.delivery.endpoint_operation_id,
                AcknowledgeDelivery {
                    payload_digest: event.delivery.payload_digest.clone(),
                },
            )
            .await?;
    }
    Ok(f.repo
        .connected_transfer_receipt(
            f.controller,
            &f.corpus,
            request.operation_id,
        )
        .await?)
}

pub(super) async fn heartbeat(
    pool: &PgPool,
    f: &Fixture,
    snapshot: &ReceiverSnapshot,
) -> Result<OrdinaryViewingObservationRequest> {
    let Some(PlaybackContext::Ordinary { binding }) = &snapshot.context else {
        unreachable!()
    };
    let revision: i64 = sqlx::query_scalar("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(pool).await?;
    let sample = snapshot.position.as_ref().unwrap();
    Ok(OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: 5,
        event_sequence: 70,
        position_ms: sample.position_ms,
        duration_ms: sample.duration_ms,
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: revision as u64,
    })
}

pub(super) async fn authorize_pair(
    pool: &PgPool,
    f: &Fixture,
    pair: &Pair,
) -> Result<(
    SubmitTransfer,
    QuiescedTransferSource,
    PrepareTransferDestination,
    TransferDestinationPermit,
)> {
    let request = transfer_request(f, pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    authorize_submitted_pair(pool, f, pair, request).await
}

pub(super) async fn authorize_submitted_pair(
    pool: &PgPool,
    f: &Fixture,
    pair: &Pair,
    request: SubmitTransfer,
) -> Result<(
    SubmitTransfer,
    QuiescedTransferSource,
    PrepareTransferDestination,
    TransferDestinationPermit,
)> {
    delivered(f, pair, &request).await?;
    if request.version == RELIABLE_TRANSFER_VERSION {
        let descriptor = f
            .repo
            .connected_transfer_preflight(
                pair.actor,
                &f.corpus,
                request.operation_id,
            )
            .await?;
        f.repo
            .ready_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                request.operation_id,
                ReadyTransferDestination {
                    request_id: Uuid::now_v7(),
                    issued_at: Utc::now(),
                    preparation_id: descriptor.preparation_id,
                    runtime: pair.snapshot.clone(),
                    replaced: None,
                },
            )
            .await?;
    }
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        unreachable!()
    };
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    if f.snapshot.native_observation_revision.is_none()
        || f.snapshot.state != RuntimeState::Paused
    {
        paused.native_observation_revision = paused
            .native_observation_revision
            .map(|revision| revision + 1);
        paused.position.as_mut().unwrap().event_sequence += 1;
    } // A closed/drained already-paused executor need not invent a native frame.
    let original = match paused.context.as_ref() {
        Some(PlaybackContext::Ordinary { .. }) => {
            IdentifiedObservation::Ordinary {
                request: heartbeat(pool, f, &paused).await?,
            }
        }
        _ => super::channel_source::channel_checkpoint(f, &paused).await?,
    };
    let source = QuiescedTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        execution_id: permit.execution_id,
        source_queue_revision: request.source.expected_queue_revision,
        snapshot: paused,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
        heartbeat: original,
    };
    f.repo
        .observe_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            source.clone(),
        )
        .await?;
    let mut runtime = pair.snapshot.clone();
    runtime.sequence += 1;
    runtime.fence.local_generation += 1;
    let destination = PrepareTransferDestination {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        runtime,
    };
    let TransferReply::Prepare { permit, .. } = f
        .repo
        .prepare_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            request.operation_id,
            destination.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    Ok((request, source, destination, permit))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_destination_no_dispatch_and_actual_full_retirement_preserve_committed_owner(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = pair(&mut f).await?;
    let (request, source, destination, permit) =
        authorize_pair(&pool, &f, &pair).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let unknown = f
        .repo
        .fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert!(
        unknown.ownership_committed
            && unknown.target_failed_before_effect.is_none()
    );
    let positive = f
        .repo
        .fail_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    assert!(
        positive.ownership_committed
            && positive.target_failed_before_effect.is_some()
    );
    assert_eq!(
        watch_snapshot(&pool, f.owner).await?,
        before,
        "this is a redelivery with prior observations; ordinary298 must not close it"
    );
    assert!(matches!(
        f.repo
            .cancel_connected_transfer(
                f.controller,
                &f.corpus,
                request.operation_id,
                CancelCommand {
                    expected_sequence: positive.sequence
                }
            )
            .await,
        Err(CompanionError::Conflict("transfer_recovery_required"))
    ));
    let mut started = destination.runtime;
    started.sequence += 1;
    started.state = RuntimeState::Playing;
    started.context = Some(permit.prepared.context());
    assert!(
        f.repo
            .observe_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                request.operation_id,
                ObservedCommand {
                    execution_id: permit.execution_id,
                    progress: None,
                    effect: ObservedEffect::Started {
                        context: permit.prepared.context(),
                        first_position: None
                    },
                    snapshot: started
                }
            )
            .await
            .is_err()
    );
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, pair.actor).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let locator = RecoverCommand {
        original_auth_session_id: pair.actor.auth_session_id,
    };
    assert!(
        f.repo
            .recover_connected_transfer(
                f.receiver,
                &f.corpus,
                request.operation_id,
                locator.clone()
            )
            .await
            .is_err()
    );
    let facts = f
        .repo
        .recover_connected_transfer(
            renewed,
            &f.corpus,
            request.operation_id,
            locator,
        )
        .await?;
    assert_eq!(facts.endpoint, TransferEndpointRole::Destination);
    assert!(
        facts.authority_retired
            && facts.requires_fresh_selection
            && !facts.destination_load_effect_unknown
    );
    assert_eq!(
        facts.receipt.target_failed_before_effect,
        positive.target_failed_before_effect
    );
    let retire = RetireTransferEndpoint {
        version: 1,
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        original_auth_session_id: pair.actor.auth_session_id,
        execution_id: Some(permit.execution_id),
        expected: permit.expected.fence,
        quiescence: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 2,
            drained_through: 2,
        },
    };
    let mut source_only = retire.clone();
    source_only.quiescence = source.closed_executor;
    assert!(
        f.repo
            .retire_connected_transfer_endpoint(
                renewed,
                &f.corpus,
                request.operation_id,
                source_only
            )
            .await
            .is_err()
    );
    let retired = f
        .repo
        .retire_connected_transfer_endpoint(
            renewed,
            &f.corpus,
            request.operation_id,
            retire.clone(),
        )
        .await?;
    assert!(
        retired.receipt.ownership_committed
            && !retired.destination_load_effect_unknown
    );
    assert_eq!(retired.receipt.state, TransferState::Superseded);
    assert_eq!(
        retired.receipt.target_failed_before_effect,
        positive.target_failed_before_effect
    );
    assert_eq!(
        f.repo
            .retire_connected_transfer_endpoint(
                renewed,
                &f.corpus,
                request.operation_id,
                retire
            )
            .await?,
        retired
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_source_unknown_cancel_and_positive_failure_never_move_or_resume_implicitly(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = pair(&mut f).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    // Pending intent has not authorized a native effect and remains cancellable.
    let pending = transfer_request(&f, &pair).await?;
    let accepted = f
        .repo
        .submit_connected_transfer(f.controller, &f.corpus, pending.clone())
        .await?;
    let cancelled = f
        .repo
        .cancel_connected_transfer(
            f.controller,
            &f.corpus,
            pending.operation_id,
            CancelCommand {
                expected_sequence: accepted.sequence,
            },
        )
        .await?;
    assert_eq!(cancelled.state, TransferState::Cancelled);
    assert!(cancelled.source_execution_id.is_none());
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let request = transfer_request(&f, &pair).await?;
    f.repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    delivered(&f, &pair, &request).await?;
    let TransferReply::Quiesce { permit, .. } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            AuthorizeTransferSource {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                snapshot: f.snapshot.clone(),
            },
        )
        .await?
    else {
        unreachable!()
    };
    let before = watch_snapshot(&pool, f.owner).await?;
    let unknown = f
        .repo
        .fail_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert!(
        !unknown.ownership_committed
            && unknown.destination_execution_id.is_none()
    );
    let reserved: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM companion_connected_operations o WHERE owner_id=$1"
    ).bind(f.owner).fetch_one(&pool).await?;
    assert!(matches!(
        f.repo
            .cancel_connected_transfer(
                f.controller,
                &f.corpus,
                request.operation_id,
                CancelCommand {
                    expected_sequence: unknown.sequence
                },
            )
            .await,
        Err(CompanionError::Conflict("source_quiescence_required"))
    ));
    // Closing the destination's real executor cannot drain the outstanding source.
    let crypto = recovery::crypto()?;
    let destination_token =
        recovery::refresh_token(&pool, &crypto, pair.actor).await?;
    let destination_renewed =
        recovery::rotate(&pool, crypto, &destination_token).await?;
    assert!(matches!(
        f.repo
            .retire_connected_transfer_endpoint(
                destination_renewed,
                &f.corpus,
                request.operation_id,
                RetireTransferEndpoint {
                    version: 1,
                    request_id: Uuid::now_v7(),
                    issued_at: Utc::now(),
                    original_auth_session_id: pair.actor.auth_session_id,
                    execution_id: None,
                    expected: pair.snapshot.fence.clone(),
                    quiescence: RetiredExecutorQuiescence {
                        witness_id: Uuid::now_v7(),
                        executor_instance_id: Uuid::now_v7(),
                        dispatch_barrier: 0,
                        drained_through: 0,
                    },
                },
            )
            .await,
        Err(CompanionError::Conflict("source_quiescence_required"))
    ));
    let unchanged: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM companion_connected_operations o WHERE owner_id=$1"
    ).bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(unchanged, reserved);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    // Same original fence: no synthetic generation bump can hide an early release.
    let competing = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: f.snapshot.context.as_ref().unwrap().media_id(),
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    assert!(matches!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                competing.clone()
            )
            .await,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
    let positive = f
        .repo
        .fail_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::BeforeEffect,
            },
        )
        .await?;
    assert_eq!(positive.state, TransferState::Cancelled);
    assert!(
        positive.source_failed_before_effect.is_some()
            && !positive.ownership_committed
    );
    // Only positive evidence from that original source execution releases it.
    f.repo
        .submit_connected_command(f.controller, &f.corpus, competing)
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let crypto = recovery::crypto()?;
    let token = recovery::refresh_token(&pool, &crypto, f.receiver).await?;
    let renewed = recovery::rotate(&pool, crypto, &token).await?;
    let facts = f
        .repo
        .recover_connected_transfer(
            renewed,
            &f.corpus,
            request.operation_id,
            RecoverCommand {
                original_auth_session_id: f.receiver.auth_session_id,
            },
        )
        .await?;
    assert!(
        !facts.source_pause_effect_unknown
            && !facts.destination_load_effect_unknown
    );
    assert_eq!(
        facts.receipt.source_failed_before_effect,
        positive.source_failed_before_effect
    );
    let retired = f
        .repo
        .retire_connected_transfer_endpoint(
            renewed,
            &f.corpus,
            request.operation_id,
            RetireTransferEndpoint {
                version: 1,
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                original_auth_session_id: f.receiver.auth_session_id,
                execution_id: Some(permit.execution_id),
                expected: permit.expected.fence,
                quiescence: RetiredExecutorQuiescence {
                    witness_id: Uuid::now_v7(),
                    executor_instance_id: Uuid::now_v7(),
                    dispatch_barrier: 0,
                    drained_through: 0,
                },
            },
        )
        .await?;
    assert!(
        !retired.receipt.ownership_committed
            && retired.receipt.source_ownership_verified_at_close
    );
    assert!(
        !retired.source_pause_effect_unknown
            && retired.receipt.source_failed_before_effect.is_some()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_idle_pair_reserves_both_rotates_once_moves_queue_and_keeps_original_progress(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let pair = pair(&mut f).await?;
    let queued = boundary::movie(&pool, &f, 557).await?;
    f.repo
        .submit_connected_command(
            f.controller,
            &f.corpus,
            command(
                &f,
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: queued,
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            ),
        )
        .await?;
    let source_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let request = transfer_request(&f, &pair).await?;
    let original_binding = match f.snapshot.context.as_ref().unwrap() {
        PlaybackContext::Ordinary { binding } => binding.clone(),
        _ => unreachable!(),
    };
    let accepted = f
        .repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    assert!(!accepted.ownership_committed);
    let original_grant_active: bool = sqlx::query_scalar("SELECT NOT revoked FROM companion_connected_grants WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(f.grant.grant_id).fetch_one(&pool).await?;
    assert!(original_grant_active);
    assert!(matches!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(
                    &f,
                    Action::PlaySelected {
                        target: StartTarget::OrdinaryMedia {
                            media_id: f
                                .snapshot
                                .context
                                .as_ref()
                                .unwrap()
                                .media_id(),
                            intent: OrdinaryViewingStartIntent::Resume
                        },
                        placement: Placement::Now
                    }
                )
            )
            .await,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
    let now = Utc::now();
    let competing = SubmitCommand {
        version: 1,
        operation_id: Uuid::now_v7(),
        issued_at: now,
        expires_at: now + Duration::seconds(30),
        grant_id: pair.grant.grant_id,
        grant_revision: pair.grant.revision,
        expected: pair.snapshot.expected(),
        action: Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: f.snapshot.context.as_ref().unwrap().media_id(),
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    };
    assert!(matches!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, competing)
            .await,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
    delivered(&f, &pair, &request).await?;
    let authorization = AuthorizeTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        snapshot: f.snapshot.clone(),
    };
    let TransferReply::Quiesce {
        permit: source_permit,
        ..
    } = f
        .repo
        .authorize_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            authorization.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    assert!(matches!(
        f.repo
            .authorize_connected_transfer_source(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorization
            )
            .await?,
        TransferReply::Facts { .. }
    ));
    let mut runtime = pair.snapshot.clone();
    runtime.fence.local_generation += 1;
    runtime.sequence += 1;
    let destination_packet = PrepareTransferDestination {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        runtime: runtime.clone(),
    };
    let before = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .prepare_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                request.operation_id,
                destination_packet.clone()
            )
            .await,
        Err(CompanionError::Conflict("source_quiescence_required"))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    let mut paused = f.snapshot.clone();
    paused.sequence += 1;
    paused.state = RuntimeState::Paused;
    paused.position.as_mut().unwrap().event_sequence += 1;
    let normal = heartbeat(&pool, &f, &paused).await?;
    let source_packet = QuiescedTransferSource {
        request_id: Uuid::now_v7(),
        issued_at: Utc::now(),
        execution_id: source_permit.execution_id,
        source_queue_revision: source_queue.revision,
        snapshot: paused,
        closed_executor: RetiredExecutorQuiescence {
            witness_id: Uuid::now_v7(),
            executor_instance_id: Uuid::now_v7(),
            dispatch_barrier: 1,
            drained_through: 1,
        },
        heartbeat: IdentifiedObservation::Ordinary {
            request: normal.clone(),
        },
    };
    f.repo
        .observe_connected_transfer_source(
            f.receiver,
            &f.corpus,
            request.operation_id,
            source_packet.clone(),
        )
        .await?;
    assert_eq!(
        watch_snapshot(&pool, f.owner).await?,
        before,
        "quiescence alone is not a terminal or progress writer"
    );
    sqlx::raw_sql("CREATE FUNCTION transfer_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.kind='transfer' AND NEW.execution='authorized' AND NEW.document#>>'{receipt,ownership_committed}'='true' THEN RAISE EXCEPTION 'fixture transfer destination final save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER transfer_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION transfer_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .prepare_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                request.operation_id,
                destination_packet.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    assert_eq!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .entries,
        source_queue.entries
    );
    assert!(
        f.repo
            .read_own_connected_queue(pair.actor, pair.incarnation)
            .await?
            .entries
            .is_empty()
    );
    sqlx::raw_sql("DROP TRIGGER transfer_test_abort ON companion_connected_operations; DROP FUNCTION transfer_test_abort();").execute(&pool).await?;
    let TransferReply::Prepare { permit, receipt } = f
        .repo
        .prepare_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            request.operation_id,
            destination_packet.clone(),
        )
        .await?
    else {
        panic!("first destination authorization")
    };
    assert!(receipt.ownership_committed);
    let PreparedPlayback::Ordinary {
        binding,
        initial_viewing_revision,
        resume_position_ms,
    } = &permit.prepared
    else {
        unreachable!()
    };
    assert_eq!(binding.viewing_id, original_binding.viewing_id);
    assert_eq!(binding.media_id, original_binding.media_id);
    assert_eq!(binding.device_id, pair.client);
    assert_ne!(binding.delivery_id, original_binding.delivery_id);
    assert!(binding.server_generation > original_binding.server_generation);
    assert_eq!(*resume_position_ms, normal.position_ms);
    assert!(
        f.repo
            .read_own_connected_queue(f.receiver, f.incarnation)
            .await?
            .entries
            .is_empty()
    );
    assert_eq!(
        f.repo
            .read_own_connected_queue(pair.actor, pair.incarnation)
            .await?
            .entries,
        source_queue.entries
    );
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .prepare_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                request.operation_id,
                destination_packet
            )
            .await?,
        TransferReply::Facts { .. }
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            original_binding.device_id,
            original_binding.viewing_id,
            &normal,
        )
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let mut old_writer = normal.clone();
    old_writer.command_id = Uuid::now_v7();
    old_writer.event_sequence += 1;
    assert!(
        PostgresWatchStatusRepository::new(pool.clone())
            .observe_ordinary_viewing_authorized(
                &f.corpus,
                original_binding.device_id,
                original_binding.viewing_id,
                &old_writer
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let mut started = runtime;
    started.sequence += 1;
    started.context = Some(permit.prepared.context());
    started.state = RuntimeState::Playing;
    started.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: normal.position_ms,
        duration_ms: normal.duration_ms,
    });
    let target_progress = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: 8,
        event_sequence: 100,
        position_ms: normal.position_ms,
        duration_ms: normal.duration_ms,
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: *initial_viewing_revision,
    };
    let report = ObservedCommand {
        execution_id: permit.execution_id,
        progress: Some(IdentifiedObservation::Ordinary {
            request: target_progress.clone(),
        }),
        effect: ObservedEffect::Started {
            context: permit.prepared.context(),
            first_position: started.position.clone(),
        },
        snapshot: started.clone(),
    };
    let observed = f
        .repo
        .observe_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            request.operation_id,
            report.clone(),
        )
        .await?;
    assert_eq!(observed.state, TransferState::DestinationStarted);
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert_eq!(
        f.repo
            .observe_connected_transfer_destination(
                pair.actor,
                &f.corpus,
                request.operation_id,
                report
            )
            .await?,
        observed
    );
    PostgresWatchStatusRepository::new(pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            pair.client,
            binding.viewing_id,
            &target_progress,
        )
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    let completions: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'").bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(completions, 0);
    // An eligible old pair is pruned as a pair, after its completed phases.
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 day' WHERE owner_id=$1 AND kind='transfer'").bind(f.owner).execute(&pool).await?;
    let now = Utc::now();
    f.repo
        .submit_connected_command(
            f.controller,
            &f.corpus,
            SubmitCommand {
                version: 1,
                operation_id: Uuid::now_v7(),
                issued_at: now,
                expires_at: now + Duration::seconds(30),
                grant_id: pair.grant.grant_id,
                grant_revision: pair.grant.revision,
                expected: started.expected(),
                action: Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia {
                        media_id: f
                            .snapshot
                            .context
                            .as_ref()
                            .unwrap()
                            .media_id(),
                        intent: OrdinaryViewingStartIntent::Resume,
                    },
                    placement: Placement::Next,
                },
            },
        )
        .await?;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1 AND kind='transfer'").bind(f.owner).fetch_one(&pool).await?;
    assert_eq!(remaining, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_retained_channel_return_rotates_opaque_ref_and_resumes_on_destination(
    pool: PgPool,
) -> Result<()> {
    let (mut f, next, oneoff, channel) =
        boundary::finite_oneoff_fixture(&pool).await?;
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    let pair = pair(&mut f).await?;
    let before = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert_eq!(before.continuation, Some(ContextKind::FiniteChannel));
    let original: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    let session_before = PostgresChannelRepository::new(pool.clone())
        .session(f.owner, channel)
        .await?;
    let (request, _, destination, permit) =
        authorize_pair(&pool, &f, &pair).await?;
    assert_eq!(permit.prepared.context().media_id(), oneoff);
    let source_queue = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    let destination_queue = f
        .repo
        .read_own_connected_queue(pair.actor, pair.incarnation)
        .await?;
    assert!(
        source_queue.entries.is_empty() && source_queue.continuation.is_none()
    );
    assert_eq!(
        destination_queue.continuation,
        Some(ContextKind::FiniteChannel)
    );
    assert_eq!(destination_queue.entries, before.entries);
    let successor: Uuid = sqlx::query_scalar("SELECT continuation_token_id FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(pair.incarnation).fetch_one(&pool).await?;
    assert_ne!(successor, original);
    let (input, output): (Uuid, Uuid) = sqlx::query_as("SELECT input_token_id,output_token_id FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='transfer'")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(input, original);
    assert_eq!(output, successor);
    assert!(sqlx::query_scalar::<_,bool>("SELECT consumed_at IS NOT NULL FROM playback_continuations WHERE owner_id=$1 AND token_id=$2")
        .bind(f.owner).bind(original).fetch_one(&pool).await?);
    let mut started = destination.runtime;
    started.sequence += 1;
    started.context = Some(permit.prepared.context());
    started.state = RuntimeState::Playing;
    f.repo
        .observe_connected_transfer_destination(
            pair.actor,
            &f.corpus,
            request.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: started.context.clone().unwrap(),
                    first_position: None,
                },
                snapshot: started.clone(),
            },
        )
        .await?;
    // Continue through the real destination's own EOF/return ingress.
    f.receiver = pair.actor;
    f.incarnation = pair.incarnation;
    f.grant = pair.grant;
    f.snapshot = started;
    let eof = boundary::eof(&pool, &f).await?;
    f.repo
        .submit_connected_queue_boundary(
            f.receiver,
            &f.corpus,
            f.incarnation,
            eof.clone(),
        )
        .await?;
    let (runtime, reply) = boundary::prepare(&f, &eof).await?;
    let QueueBoundaryReply::Prepare { permit, .. } = reply else {
        panic!("retained channel return")
    };
    let PlaybackContext::FiniteChannel { ticket, .. } =
        permit.prepared.context()
    else {
        panic!("finite return")
    };
    assert_eq!(ticket.media_id, next);
    assert_eq!(ticket.session_id, session_before.id);
    boundary::started(&mut f, permit, runtime.runtime).await?;
    let returned = f
        .repo
        .read_own_connected_queue(f.receiver, f.incarnation)
        .await?;
    assert!(
        returned.entries.is_empty()
            && returned.continuation.is_none()
            && !returned.boundary_pending
    );
    let session = PostgresChannelRepository::new(pool.clone())
        .session(f.owner, channel)
        .await?;
    assert_eq!(session.id, session_before.id);
    assert_eq!(session.cursor, session_before.cursor);
    assert_eq!(session.cursor, 1);
    let device: Uuid = sqlx::query_scalar::<_, String>(
        "SELECT document->>'device_id' FROM channel_modes WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?
    .parse()?;
    assert_eq!(device, pair.client);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_transfer_to_restarted_idle_target_retires_old_delivery_without_fabricating_watch_facts(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let mut destination = pair(&mut f).await?;
    let Some(PlaybackContext::Ordinary { binding: source }) =
        &f.snapshot.context
    else {
        unreachable!()
    };
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let old = watch
        .begin_ordinary_viewing_authorized(
            &f.corpus,
            destination.client,
            &BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: source.media_id,
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            },
        )
        .await?;
    let progress = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: old.clone(),
        local_engine_generation: 2,
        event_sequence: 1,
        position_ms: 17_000,
        duration_ms: Some(100_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: old.revision,
    };
    let observed = watch
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            destination.client,
            old.viewing_id,
            &progress,
        )
        .await?;
    destination.snapshot.sequence += 1;
    destination.snapshot.fence.local_generation += 1;
    destination.snapshot.state = RuntimeState::Playing;
    destination.snapshot.context = Some(PlaybackContext::Ordinary {
        binding: old.clone(),
    });
    destination.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 17_000,
        duration_ms: Some(100_000),
    });
    f.repo
        .publish_connected_state(
            destination.actor,
            destination.incarnation,
            destination.snapshot.clone(),
        )
        .await?;
    let playing = watch_snapshot(&pool, f.owner).await?;
    assert!(
        f.repo
            .submit_connected_transfer(
                f.controller,
                &f.corpus,
                transfer_request(&f, &destination).await?
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, playing);
    let old_facts: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(v)-ARRAY['delivery_id','server_generation','revision','local_engine_generation','event_sequence','playback_closed'] FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(old.viewing_id).fetch_one(&pool).await?;
    // The desktop process restarts without a final Stop. Its new native runtime
    // is idle, while the last real observation and delivery remain in history.
    let registered = f
        .repo
        .register(
            destination.actor,
            RegisterReceiver {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                expected_incarnation: Some(destination.incarnation),
                platform: ReceiverPlatform::Iced,
                protocol_version: 1,
                supported_actions: vec![],
            },
        )
        .await?;
    destination.incarnation = registered.incarnation;
    destination.snapshot.fence = ReceiverFence {
        incarnation: registered.incarnation,
        control_epoch: 0,
        local_generation: 1,
    };
    destination.snapshot.sequence = 1;
    destination.snapshot.state = RuntimeState::Idle;
    destination.snapshot.context = None;
    destination.snapshot.position = None;
    f.repo
        .publish_connected_state(
            destination.actor,
            destination.incarnation,
            destination.snapshot.clone(),
        )
        .await?;
    let selection = f
        .repo
        .select(
            f.controller,
            SelectTarget {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                target_device_session_id: registered.device_session_id,
                expected_incarnation: registered.incarnation,
            },
        )
        .await?;
    destination.grant = f
        .repo
        .connect_selection(
            f.controller,
            ConnectSelection {
                request_id: Uuid::now_v7(),
                issued_at: Utc::now(),
                selection_grant_id: selection.grant_id,
                expected_revision: selection.revision as u64,
            },
        )
        .await?;
    let before = selected_start::retained_watch_facts(&pool, f.owner).await?;
    let request = transfer_request(&f, &destination).await?;
    let accepted = f
        .repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    assert_eq!(accepted.state, TransferState::Accepted);
    assert_eq!(
        selected_start::retained_watch_facts(&pool, f.owner).await?,
        before
    );
    let retired: (Option<Uuid>, bool, i64) = sqlx::query_as("SELECT delivery_id,playback_closed,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(old.viewing_id).fetch_one(&pool).await?;
    assert_eq!(retired, (None, false, 17_000));
    let late = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        event_sequence: 2,
        position_ms: 18_000,
        expected_viewing_revision: observed.viewing_revision,
        ..progress.clone()
    };
    let suspended = watch_snapshot(&pool, f.owner).await?;
    assert!(
        watch
            .observe_ordinary_viewing_authorized(
                &f.corpus,
                destination.client,
                old.viewing_id,
                &late
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, suspended);
    // Continue through actual source quiescence and destination preparation;
    // reconciliation must not mistake this newly admitted transfer for an old
    // ownership conflict on its second idle-authority check.
    let (_, _, _, permit) =
        authorize_submitted_pair(&pool, &f, &destination, request).await?;
    assert_eq!(permit.prepared.context().kind(), ContextKind::Ordinary);
    assert!(
        watch
            .observe_ordinary_viewing_authorized(
                &f.corpus,
                destination.client,
                old.viewing_id,
                &late
            )
            .await
            .is_err()
    );
    let retired: (Option<Uuid>, bool, i64) = sqlx::query_as("SELECT delivery_id,playback_closed,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(old.viewing_id).fetch_one(&pool).await?;
    assert_eq!(retired, (None, true, 17_000));
    let retained_facts: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(v)-ARRAY['delivery_id','server_generation','revision','local_engine_generation','event_sequence','playback_closed'] FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(old.viewing_id).fetch_one(&pool).await?;
    assert_eq!(retained_facts, old_facts);
    assert_eq!(
        watch
            .observe_ordinary_viewing_authorized(
                &f.corpus,
                destination.client,
                old.viewing_id,
                &progress
            )
            .await?,
        observed
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_idle_restart_cannot_retire_delivery_reserved_by_nonterminal_transfer(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let destination = pair(&mut f).await?;
    let Some(PlaybackContext::Ordinary { binding }) =
        f.snapshot.context.clone()
    else {
        unreachable!()
    };
    let request = transfer_request(&f, &destination).await?;
    let accepted = f
        .repo
        .submit_connected_transfer(f.controller, &f.corpus, request.clone())
        .await?;
    selected_start::restart_idle_receiver(&mut f).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    let start = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: binding.media_id,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    assert!(matches!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, start.clone())
            .await,
        Err(CompanionError::Conflict("receiver_busy"))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    // Cancelling the still-undispatched transfer releases its claim. Historical
    // terminal receipts must not become a permanent device availability gate.
    let cancelled = f
        .repo
        .cancel_connected_transfer(
            f.controller,
            &f.corpus,
            request.operation_id,
            CancelCommand {
                expected_sequence: accepted.sequence,
            },
        )
        .await?;
    assert_eq!(cancelled.state, TransferState::Cancelled);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, start)
        .await?;
    let delivery: Option<Uuid> = sqlx::query_scalar("SELECT delivery_id FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(f.owner).bind(binding.viewing_id).fetch_one(&pool).await?;
    assert!(delivery.is_none());
    Ok(())
}
