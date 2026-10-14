//! First-only canonical Start; Services owns outer phase and native permits.
use super::*;
use crate::database::repository_ports::watch_status::WatchStatusRepository;

async fn personal_definition(
    f: &Fixture,
    policy: ChannelProgressPolicy,
) -> Result<PersonalChannelDefinitionV2> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Canonical start".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: f.series,
                        },
                        collection_processing: CollectionProcessing::AfterTurn,
                        progress_policy: policy,
                        independent_start: (policy
                            == ChannelProgressPolicy::Independent)
                            .then_some(IndependentStart::Beginning),
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            negotiation(),
        )
        .await?;
    Ok(repo
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?)
}

async fn finite_definition(f: &Fixture) -> Result<ChannelDefinition> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let preview = repo
        .preview(
            f.owner,
            ChannelPreviewRequest {
                title: "Canonical finite start".into(),
                library_id: f.corpus.library_ids()[0],
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![f.episode],
                },
                policy: ChannelPolicy::default(),
            },
        )
        .await?;
    Ok(repo
        .save_qualified(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?)
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn channel_start_first_only_receipts_rollback_replay_and_canonical_no_load(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let device = Uuid::now_v7();
    let personal =
        personal_definition(&f, ChannelProgressPolicy::Independent).await?;
    let session = repo
        .personal_session(f.owner, personal.id, negotiation())
        .await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let mode = repo
        .lock_connected_sources_in_transaction(
            &mut tx,
            &f.corpus,
            &[personal.id],
            &[],
        )
        .await?;
    let request = StartChannelRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: device,
        target: StartChannelTarget::Personal {
            channel_id: personal.id,
        },
        expected_mode_revision: mode.revision,
        expected_session_revision: session.revision,
        expected_definition_revision: personal.revision,
    };
    let (personal_fact, prepared) = applied(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &request,
            negotiation(),
        )
        .await?,
    );
    let (ticket, mode_revision, session_revision, initial_viewing_revision) =
        match prepared.unwrap() {
            PreparedDomainPlayback::Personal {
                ticket,
                mode_revision,
                session_revision,
                initial_viewing_revision,
                resume_position_ms,
            } => {
                assert_eq!(
                    resume_position_ms,
                    ticket.ticket.resume_position_ms
                );
                (
                    ticket,
                    mode_revision,
                    session_revision,
                    initial_viewing_revision,
                )
            }
            _ => unreachable!(),
        };
    let row =
        ledger::viewing_on(&mut tx, f.owner, ticket.viewing_binding.viewing_id)
            .await?;
    assert_eq!(initial_viewing_revision, row.revision as u64);
    assert_eq!(
        personal_fact
            .issued
            .as_ref()
            .unwrap()
            .initial_viewing_revision,
        initial_viewing_revision
    );
    assert_eq!(personal_fact.outcome, DomainOutcome::Prepared);
    tx.commit().await?;
    let after_start = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == personal_fact)
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, after_start);
    let exited = repo
        .personal_command(
            f.owner,
            PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: mode_revision,
                expected_session_revision: Some(session_revision),
                expected_definition_revision: Some(personal.revision),
                command: PersonalChannelCommand::Exit { observation: None },
            },
            negotiation(),
        )
        .await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == personal_fact)
    );
    tx.rollback().await?;

    // Canonical ordinary source caught up: no viewing/turn/permit is fabricated.
    PostgresWatchStatusRepository::new(f.pool.clone())
        .update_watch_progress(
            f.owner,
            &UpdateProgressRequest {
                media_id: *f.episode.as_uuid(),
                media_type: VideoMediaType::Episode,
                position: 600.0,
                duration: 600.0,
                episode: None,
                last_media_uuid: None,
            },
        )
        .await?;
    let waiting =
        personal_definition(&f, ChannelProgressPolicy::Ordinary).await?;
    let waiting_session = repo
        .personal_session(f.owner, waiting.id, negotiation())
        .await?;
    let before_wait = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let mode = repo
        .lock_connected_sources_in_transaction(
            &mut tx,
            &f.corpus,
            &[waiting.id],
            &[],
        )
        .await?;
    assert_eq!(mode, exited.mode);
    let wait_request = StartChannelRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: device,
        target: StartChannelTarget::Personal {
            channel_id: waiting.id,
        },
        expected_mode_revision: mode.revision,
        expected_session_revision: waiting_session.revision,
        expected_definition_revision: waiting.revision,
    };
    let (wait_fact, prepared) = applied(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &wait_request,
            negotiation(),
        )
        .await?,
    );
    assert_eq!(wait_fact.outcome, DomainOutcome::Waiting);
    assert!(
        prepared.is_none()
            && wait_fact.issued.is_none()
            && wait_fact.continuation.is_none()
    );
    tx.commit().await?;
    let after_wait = domain_snapshot(&f).await?;
    for field in [
        "viewings",
        "turns",
        "cursors",
        "items",
        "events",
        "global",
        "ordinary",
        "episode",
        "mutations",
    ] {
        assert_eq!(
            after_wait["state"][field], before_wait["state"][field],
            "Waiting changed {field}"
        );
    }
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &wait_request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == wait_fact)
    );
    tx.rollback().await?;
    let mode = repo.mode_negotiated(f.owner, negotiation()).await?.mode;
    let waiting_session = repo
        .personal_session(f.owner, waiting.id, negotiation())
        .await?;
    let exited = repo
        .personal_command(
            f.owner,
            PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: mode.revision,
                expected_session_revision: Some(waiting_session.revision),
                expected_definition_revision: Some(waiting.revision),
                command: PersonalChannelCommand::Exit { observation: None },
            },
            negotiation(),
        )
        .await?;

    let finite = finite_definition(&f).await?;
    let finite_session = repo.session(f.owner, finite.id).await?;
    let finite_request = StartChannelRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: device,
        target: StartChannelTarget::Finite {
            channel_id: finite.id,
        },
        expected_mode_revision: exited.mode.revision,
        expected_session_revision: finite_session.revision,
        expected_definition_revision: finite.revision,
    };
    let before_finite = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let (fact, prepared) = applied(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &finite_request,
            negotiation(),
        )
        .await?,
    );
    assert_eq!(fact.outcome, DomainOutcome::Prepared);
    assert!(matches!(
        prepared,
        Some(PreparedDomainPlayback::Finite { .. })
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before_finite);
    let mut tx = domain_tx(&f, &repo).await?;
    let (finite_fact, prepared) = applied(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &finite_request,
            negotiation(),
        )
        .await?,
    );
    let (ticket, mode_revision, session_revision, initial_viewing_revision) =
        match prepared.unwrap() {
            PreparedDomainPlayback::Finite {
                ticket,
                mode_revision,
                session_revision,
                initial_viewing_revision,
                resume_position_ms,
            } => {
                assert_eq!(resume_position_ms, ticket.resume_position_ms);
                (
                    ticket,
                    mode_revision,
                    session_revision,
                    initial_viewing_revision,
                )
            }
            _ => unreachable!(),
        };
    let current = repo
        .connected_finite_on(&mut tx, f.owner, finite.id)
        .await?;
    let row = ledger::open_finite_viewing_on(
        &mut tx,
        f.owner,
        &current.session,
        &ticket,
        device,
    )
    .await?;
    assert_eq!(row.revision as u64, initial_viewing_revision);
    assert_eq!(
        finite_fact
            .issued
            .as_ref()
            .unwrap()
            .initial_viewing_revision,
        initial_viewing_revision
    );
    let namespaces: (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM channel_receipts WHERE owner_id=$1 AND command_id=$2),(SELECT count(*) FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2)")
        .bind(f.owner).bind(finite_request.command_id).fetch_one(&mut *tx).await?;
    assert_eq!(namespaces, (1, 1));
    tx.commit().await?;
    let after_finite = domain_snapshot(&f).await?;
    for field in [
        "events",
        "global",
        "ordinary",
        "episode",
        "mutations",
        "watch_fence",
    ] {
        assert_eq!(
            after_finite["state"][field], before_finite["state"][field],
            "issuance changed {field}"
        );
    }
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &finite_request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == finite_fact)
    );
    let mut changed = finite_request.clone();
    changed.expected_session_revision += 1;
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &changed, negotiation()).await, Err(DomainHookError::Domain(MediaError::Conflict(code))) if code == "watch_command_id_reused")
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, after_finite);

    // Existing raw receipt must never be relabeled as first-only Prepared.
    let raw_id = Uuid::now_v7();
    let raw = repo
        .command_qualified(
            f.owner,
            ChannelCommandRequest {
                command_id: raw_id,
                device_id: device,
                expected_mode_revision: mode_revision,
                expected_session_revision: Some(session_revision),
                expected_definition_revision: Some(finite.revision),
                command: ChannelCommand::Start {
                    channel_id: finite.id,
                },
            },
            Some(1),
        )
        .await?;
    let raw_request = StartChannelRequest {
        command_id: raw_id,
        expected_mode_revision: raw.mode.revision,
        expected_session_revision: raw.session.as_ref().unwrap().revision,
        ..finite_request.clone()
    };
    let before_refusal = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(matches!(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &raw_request,
            negotiation()
        )
        .await,
        Err(DomainHookError::Superseded)
    ));
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &finite_request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == finite_fact)
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before_refusal);
    let exited = repo
        .command_qualified(
            f.owner,
            ChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id: device,
                expected_mode_revision: raw.mode.revision,
                expected_session_revision: Some(raw.session.unwrap().revision),
                expected_definition_revision: Some(finite.revision),
                command: ChannelCommand::Exit { observation: None },
            },
            Some(1),
        )
        .await?;

    // Canonical unavailable target remains NeedsAttention without native load.
    let attention = finite_definition(&f).await?;
    let attention_session = repo.session(f.owner, attention.id).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(f.episode.as_uuid())
        .execute(&f.pool)
        .await?;
    f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
    let before_attention = domain_snapshot(&f).await?;
    let attention_request = StartChannelRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: device,
        target: StartChannelTarget::Finite {
            channel_id: attention.id,
        },
        expected_mode_revision: exited.mode.revision,
        expected_session_revision: attention_session.revision,
        expected_definition_revision: attention.revision,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (attention_fact, prepared) = applied(
        repo.start_channel_in_transaction(
            &mut tx,
            &f.corpus,
            &attention_request,
            negotiation(),
        )
        .await?,
    );
    assert_eq!(attention_fact.outcome, DomainOutcome::NeedsAttention);
    assert!(
        prepared.is_none()
            && attention_fact.issued.is_none()
            && attention_fact.continuation.is_none()
    );
    assert_eq!(
        repo.connected_finite_on(&mut tx, f.owner, attention.id)
            .await?
            .session
            .status,
        ChannelSessionStatus::NeedsAttention
    );
    tx.commit().await?;
    let after_attention = domain_snapshot(&f).await?;
    for field in [
        "viewings",
        "events",
        "global",
        "ordinary",
        "episode",
        "mutations",
        "watch_fence",
    ] {
        assert_eq!(
            after_attention["state"][field], before_attention["state"][field],
            "NeedsAttention changed {field}"
        );
    }
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.start_channel_in_transaction(&mut tx, &f.corpus, &attention_request, negotiation()).await?, DomainHookResult::Replayed { receipt } if receipt == attention_fact)
    );
    tx.rollback().await?;
    Ok(())
}
