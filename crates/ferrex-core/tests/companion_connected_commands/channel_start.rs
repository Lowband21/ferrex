use super::*;
use ferrex_core::api::types::channels::*;
use ferrex_core::database::repositories::channels::PostgresChannelRepository;

async fn finite(
    pool: &PgPool,
) -> Result<(
    Fixture,
    PostgresChannelRepository,
    ChannelDefinition,
    ChannelPreviewRequest,
)> {
    let (mut f, media) = selected_start::idle_fixture(pool).await?;
    f.repo = f.repo.clone().with_connected_channel_starts();
    f.snapshot
        .capabilities
        .contexts
        .push(ContextKind::FiniteChannel);
    f.snapshot.sequence += 1;
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(media.as_uuid())
    .fetch_one(pool)
    .await?;
    sqlx::query("UPDATE libraries SET name=$2 WHERE id=$1")
        .bind(library)
        .bind(format!("Channel Start fixture {}", f.owner))
        .execute(pool)
        .await?;
    let draft = ChannelPreviewRequest {
        title: "Connected canonical Start".into(),
        library_id: ferrex_model::LibraryId(library),
        additional_library_ids: vec![],
        source: ChannelSource::Manual {
            media_ids: vec![media],
        },
        policy: ChannelPolicy::default(),
    };
    let channels = PostgresChannelRepository::new(pool.clone());
    let preview = channels.preview(f.owner, draft.clone()).await?;
    let definition = channels
        .save(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    Ok((f, channels, definition, draft))
}

async fn packet(
    f: &Fixture,
    request: &SubmitCommand,
) -> Result<AuthorizeCommand> {
    let page = f
        .repo
        .connected_command_events(f.receiver, f.incarnation, 0)
        .await?;
    let digest = page
        .events
        .iter()
        .find(|e| e.receipt.operation_id == request.operation_id)
        .unwrap()
        .payload_digest
        .clone();
    f.repo
        .connected_command_delivered(
            f.receiver,
            request.operation_id,
            AcknowledgeDelivery {
                payload_digest: digest.clone(),
            },
        )
        .await?;
    let mut snapshot = f.snapshot.clone();
    snapshot.fence.local_generation += 1;
    snapshot.sequence += 1;
    Ok(AuthorizeCommand {
        payload_digest: digest,
        snapshot,
    })
}

async fn domain_state(pool: &PgPool, owner: Uuid) -> Result<serde_json::Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('watch',$2::jsonb,'mode',(SELECT document FROM channel_modes WHERE owner_id=$1),'channels',(SELECT jsonb_agg(document ORDER BY id) FROM channels WHERE owner_id=$1),'receipts',(SELECT jsonb_agg(to_jsonb(r) ORDER BY command_id) FROM channel_receipts r WHERE owner_id=$1),'phases',(SELECT jsonb_agg(to_jsonb(p) ORDER BY operation_id,phase) FROM companion_connected_domain_attempts p WHERE owner_id=$1))")
        .bind(owner).bind(watch_snapshot(pool, owner).await?).fetch_one(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_channel_start_preserves_selection_cas_atomic_first_only_load_and_no_load_facts(
    pool: PgPool,
) -> Result<()> {
    let (f, _, definition, _) = finite(&pool).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: definition.id,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let authorize = packet(&f, &request).await?;
    let before = domain_state(&pool, f.owner).await?;
    sqlx::raw_sql("CREATE FUNCTION channel_start_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' THEN RAISE EXCEPTION 'fixture channel Start save failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER channel_start_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION channel_start_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    sqlx::raw_sql("DROP TRIGGER channel_start_test_abort ON companion_connected_operations; DROP FUNCTION channel_start_test_abort();").execute(&pool).await?;
    let ChannelStartReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            authorize.clone(),
        )
        .await?
    else {
        panic!("first load")
    };
    let prepared = permit.prepared.as_ref().unwrap();
    let PreparedPlayback::FiniteChannel {
        ticket,
        resume_position_ms,
        initial_viewing_revision,
        ..
    } = prepared
    else {
        panic!("finite preparation")
    };
    assert_eq!(ticket.channel_id, definition.id);
    assert_eq!(*resume_position_ms, ticket.resume_position_ms);
    assert!(*initial_viewing_revision > 0);
    let committed = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize.clone()
            )
            .await?,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::Prepared),
            ..
        }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);
    let mut started = authorize.snapshot.clone();
    started.sequence += 1;
    started.context = Some(prepared.context());
    started.state = RuntimeState::Playing;
    let observed = f
        .repo
        .observe_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            ObservedCommand {
                execution_id: permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: prepared.context(),
                    first_position: None,
                },
                snapshot: started,
            },
        )
        .await?;
    assert_eq!(observed.execution, Execution::Observed);
    assert_eq!(
        domain_state(&pool, f.owner).await?,
        committed,
        "Started without a normal SDK observation creates no progress"
    );

    // Availability changes produce a canonical factual result, never an empty
    // PlaySelected execution permit or a manufactured playback observation.
    let (f, _, definition, _) = finite(&pool).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: definition.id,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let authorize = packet(&f, &request).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE library_id=ANY($1::uuid[])").bind(f.corpus.library_ids().iter().map(|i| i.0).collect::<Vec<_>>()).execute(&pool).await?;
    let before = domain_state(&pool, f.owner).await?;
    let mut unsupported = authorize.clone();
    unsupported
        .snapshot
        .capabilities
        .actions
        .retain(|a| *a != ActionKind::PlaySelected);
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                unsupported
            )
            .await,
        Err(CompanionError::Conflict("unsupported_action"))
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    let reply = f
        .repo
        .authorize_connected_channel_start(
            f.receiver,
            &f.corpus,
            request.operation_id,
            authorize.clone(),
        )
        .await?;
    assert!(matches!(
        reply,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::NeedsAttention),
            receipt: CommandReceipt {
                execution_id: None,
                observed: None,
                ..
            },
            ..
        }
    ));
    let committed = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize
            )
            .await?,
        ChannelStartReply::Facts {
            outcome: Some(ChannelStartOutcome::NeedsAttention),
            ..
        }
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, committed);

    // Definition CAS is the original accepted selection, not the latest GET.
    let (f, channels, definition, mut draft) = finite(&pool).await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: definition.id,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let authorize = packet(&f, &request).await?;
    draft.title = "Changed after selection".into();
    let preview = channels.preview(f.owner, draft).await?;
    channels
        .update(
            f.owner,
            definition.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: definition.revision,
            },
        )
        .await?;
    let before = domain_state(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_channel_start(
                f.receiver,
                &f.corpus,
                request.operation_id,
                authorize
            )
            .await,
        Err(CompanionError::Conflict("domain_phase_superseded"))
    ));
    assert_eq!(domain_state(&pool, f.owner).await?, before);
    Ok(())
}
