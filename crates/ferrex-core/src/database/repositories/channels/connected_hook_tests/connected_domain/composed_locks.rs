use super::*;
use sqlx::Connection;

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn composed_source_union_follows_watch_and_keeps_retained_only_source(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let oneoff = another_episode(&mut f, 2).await?;
    let device = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Retained collection".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Collection {
                            collection_id: f.collection,
                        },
                        collection_processing: CollectionProcessing::AfterTurn,
                        progress_policy: ChannelProgressPolicy::Independent,
                        independent_start: Some(IndependentStart::Beginning),
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            negotiation(),
        )
        .await?;
    let def = repo
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?;
    let started = repo
        .personal_command(
            f.owner,
            PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                expected_mode_revision: 0,
                expected_session_revision: Some(0),
                expected_definition_revision: Some(def.revision),
                device_id: device,
                command: PersonalChannelCommand::Start { channel_id: def.id },
            },
            negotiation(),
        )
        .await?;
    let ticket = started.directive.unwrap();
    let current = DomainContext::Personal {
        viewing_revision: row_revision(&f, ticket.viewing_binding.viewing_id)
            .await?,
        ticket: ticket.clone(),
        mode_revision: started.mode.revision,
        session_revision: started.receipt.session_revision.unwrap(),
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &SuspendRequest {
                command_id: Uuid::now_v7(),
                source_device_id: device,
                heartbeat: progress(&current, device, false, 100_000),
                expected: current,
            },
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let retained = held.continuation.unwrap();
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(def.revision),
                draft: PersonalChannelDraft {
                    title: def.title.clone(),
                    source_order: def.source_order,
                    turn_length: def.turn_length,
                    sources: vec![],
                },
            },
            negotiation(),
        )
        .await?;
    repo.update_personal(
        f.owner,
        def.id,
        UpdateChannelRequest {
            preview_id: preview.preview_id,
            command_id: Uuid::now_v7(),
            expected_revision: def.revision,
        },
        negotiation(),
    )
    .await?;
    let selected = CollectionId(Uuid::now_v7());
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Selected source','user',$3,'manual','manual','private')")
        .bind(selected.0).bind(selected.stable_key()).bind(f.owner).execute(&f.pool).await?;
    sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,'series',$3,100)")
        .bind(selected.0).bind(format!("series:{}",f.series.as_uuid())).bind(f.series.as_uuid()).execute(&f.pool).await?;
    let preview = repo
        .collection_preview(
            f.owner,
            CollectionChannelPreviewRequest {
                title: "Selected target".into(),
                collection_id: selected,
                policy: ChannelPolicy::default(),
            },
            Some(1),
        )
        .await?;
    let target = repo
        .save_qualified(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?;
    f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
    let binding = PostgresWatchStatusRepository::new(f.pool.clone())
        .begin_ordinary_viewing_authorized(
            &f.corpus,
            device,
            &BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: oneoff,
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            },
        )
        .await?;
    let ordinary = DomainContext::Ordinary {
        viewing_revision: row_revision(&f, binding.viewing_id).await?,
        binding,
    };
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let caller_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await?;
    let mut blocker =
        PgConnection::connect_with(&*f.pool.connect_options()).await?;
    let mut witness =
        PgConnection::connect_with(&*f.pool.connect_options()).await?;
    sqlx::query("SET search_path=ferrex,public")
        .execute(&mut blocker)
        .await?;
    sqlx::query("SET search_path=ferrex,public")
        .execute(&mut witness)
        .await?;
    let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut blocker)
        .await?;
    let mut blocked = blocker.begin().await?;
    sqlx::query("SELECT id FROM collection_definitions WHERE id=$1 FOR UPDATE")
        .bind(selected.0)
        .fetch_one(&mut *blocked)
        .await?;
    let (mode, ()) = tokio::try_join!(
        async {
            repo.lock_connected_sources_in_transaction(
                &mut tx,
                &f.corpus,
                &[target.id, target.id],
                &[retained, retained],
            )
            .await
            .map_err(anyhow::Error::from)
        },
        async {
            let deadline =
                tokio::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                let waiting: bool =
                    sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1))")
                        .bind(caller_pid)
                        .bind(blocker_pid)
                        .fetch_one(&mut witness)
                        .await?;
                if waiting {
                    break;
                }
                anyhow::ensure!(
                    tokio::time::Instant::now() < deadline,
                    "helper did not reach the held source"
                );
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            // Every channel writer locks the watch account first.
            let mut probe = witness.begin().await?;
            let error=sqlx::query("SELECT account_id FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE NOWAIT").bind(f.owner).fetch_one(&mut *probe).await.unwrap_err();
            assert!(
                matches!(error,sqlx::Error::Database(ref e) if e.code().as_deref()==Some("55P03"))
            );
            probe.rollback().await?;
            blocked.commit().await?;
            Ok::<(), anyhow::Error>(())
        }
    )?;
    assert!(mode.active_channel_id.is_none());
    // The removed mutable source is still held via the opaque committed token.
    for id in [f.collection.0, selected.0] {
        let mut probe = witness.begin().await?;
        let error=sqlx::query("SELECT id FROM collection_definitions WHERE id=$1 FOR UPDATE NOWAIT").bind(id).fetch_one(&mut *probe).await.unwrap_err();
        assert!(
            matches!(error,sqlx::Error::Database(ref e) if e.code().as_deref()==Some("55P03"))
        );
        probe.rollback().await?;
    }
    let snapshot = snapshot(&mut tx, f.owner).await?;
    assert_eq!(snapshot, before["state"]);
    let result = repo
        .finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &FinishRequest {
                command_id: Uuid::now_v7(),
                source_device_id: device,
                eof: progress(&ordinary, device, true, 600_000),
                expected: ordinary,
            },
            negotiation(),
        )
        .await?;
    assert!(applied(result).0.continuation.is_none());
    let (_, prepared) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: device,
                continuation: retained,
            },
            negotiation(),
        )
        .await?,
    );
    let resumed = match prepared.unwrap() {
        PreparedDomainPlayback::Personal { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(resumed.viewing_binding, ticket.viewing_binding);
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    Ok(())
}
