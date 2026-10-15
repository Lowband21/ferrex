use super::*;
use ferrex_model::EpisodeID;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_review_typed_collision_denies_enqueue_and_marks_retained_episode_unavailable(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let current = f.snapshot.context.as_ref().unwrap().media_id();
    let movie_library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(current.as_uuid())
    .fetch_one(&pool)
    .await?;
    let movie_id = Uuid::now_v7();
    let movie_file = Uuid::now_v7();
    let movie = MediaID::Movie(MovieID(movie_id));
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'allowed.mkv',100)")
        .bind(movie_file).bind(movie_library).bind(movie_id).bind(format!("/fixture/controls/{movie_id}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,551,'Allowed typed collision',1)")
        .bind(movie_id).bind(movie_library).bind(movie_file).execute(&pool).await?;
    let denied_library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Typed denied episodes','tvshows',ARRAY['/fixture/typed-denied'],false,false)").bind(denied_library).execute(&pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,999,'Typed collision series')").bind(series).bind(denied_library).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,999,$3)").bind(season).bind(series).bind(denied_library).execute(&pool).await?;
    for (index, id) in [movie_id, movie_file].into_iter().enumerate() {
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'typed.mkv',100)")
            .bind(file).bind(denied_library).bind(id).bind(format!("/fixture/typed-denied/{id}.mkv")).execute(&pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,999)")
            .bind(id).bind(series).bind(season).bind(file).bind(index as i16+1).execute(&pool).await?;
    }
    f.corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await?;
    f.repo = f.repo.clone().with_connected_queue_for_tests();
    f.snapshot.sequence += 1;
    f.snapshot.capabilities.actions.extend([
        ActionKind::PlaySelected,
        ActionKind::QueueRemove,
        ActionKind::QueueMove,
    ]);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let mut episode_entries = Vec::new();
    for id in [movie_id, movie_file] {
        let initially_allowed = command(
            &f,
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia {
                    media_id: MediaID::Episode(EpisodeID(id)),
                    intent: OrdinaryViewingStartIntent::Resume,
                },
                placement: Placement::Next,
            },
        );
        let accepted = f
            .repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                initially_allowed,
            )
            .await?;
        let Some(ObservedEffect::QueueChanged { entry_id, .. }) =
            accepted.observed
        else {
            unreachable!()
        };
        episode_entries.push(entry_id);
    }
    assert!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?
            .unavailable_entry_ids
            .is_empty()
    );
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(f.owner).bind(movie_library).execute(&pool).await?;
    f.corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await?;
    let before = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(before.unavailable_entry_ids, episode_entries);
    let watch_before = watch_snapshot(&pool, f.owner).await?;
    for id in [movie_id, movie_file] {
        let uuid_only_allows: bool =
            sqlx::query_scalar("SELECT content_account_can_read_media($1,$2)")
                .bind(f.owner)
                .bind(id)
                .fetch_one(&pool)
                .await?;
        assert!(
            uuid_only_allows,
            "the allowed Movie/logical-file alias must exercise the original collision"
        );
        let denied = command(
            &f,
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia {
                    media_id: MediaID::Episode(EpisodeID(id)),
                    intent: OrdinaryViewingStartIntent::Resume,
                },
                placement: Placement::Next,
            },
        );
        let denied_id = denied.operation_id;
        assert!(
            f.repo
                .submit_connected_command(f.controller, &f.corpus, denied)
                .await
                .is_err()
        );
        assert_eq!(
            f.repo
                .read_connected_queue(f.controller, f.grant.grant_id)
                .await?,
            before
        );
        let rows:i64=sqlx::query_scalar("SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(denied_id).fetch_one(&pool).await?;
        assert_eq!(rows, 0);
    }
    let allowed_movie = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: movie,
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Next,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, allowed_movie)
        .await?;
    let final_queue = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(final_queue.entries.len(), 3);
    assert_eq!(final_queue.unavailable_entry_ids, episode_entries);
    assert_eq!(watch_snapshot(&pool, f.owner).await?, watch_before);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_storage_successor_graph_pins_predecessors_until_last_consumption(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let mut operations = Vec::new();
    for _ in 0..3 {
        let request = command(&f, Action::Pause);
        let permit = seed_historical_control(&pool, &f, &request, true)
            .await?
            .unwrap();
        let report = observed(&f, &permit);
        f.repo
            .observe_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                report.clone(),
            )
            .await?;
        f.snapshot = report.snapshot;
        operations.push(request.operation_id);
    }
    // Controlled reference-only rows exercise055's cleanup graph, not domain
    // request admission/token construction. aa1191db's six actual hook checks
    // remain that separate evidence; no native effect is inferred here.
    let commands = [
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    ];
    let tokens = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
    for id in commands {
        sqlx::query("INSERT INTO watch_command_receipts(owner_id,command_id,request,request_hash,response,policy_revision,corpus_revision) VALUES($1,$2,$3,$4,$3,$5,$6)")
            .bind(f.owner).bind(id).bind(serde_json::json!({"storage_reference_fixture":id})).bind("0".repeat(64))
            .bind(f.corpus.policy_revision()).bind(f.corpus.corpus_revision()).execute(&pool).await?;
    }
    for index in 0..3 {
        sqlx::query("INSERT INTO playback_continuations(owner_id,token_id,kind,payload,created_command_id) VALUES($1,$2,'open_item','{}'::jsonb,$3)")
            .bind(f.owner).bind(tokens[index]).bind(commands[index]).execute(&pool).await?;
    }
    for index in 0..2 {
        sqlx::query("UPDATE playback_continuations SET consumed_command_id=$3,consumed_at=clock_timestamp() WHERE owner_id=$1 AND token_id=$2")
            .bind(f.owner).bind(tokens[index]).bind(commands[index+1]).execute(&pool).await?;
    }
    for index in 0..3 {
        sqlx::query("INSERT INTO companion_connected_domain_attempts(owner_id,operation_id,phase,domain_command_id,request,input_token_id,first_fact,receipt_command_id,output_token_id) VALUES($1,$2,'resume',$3,$4,$5,$4,$3,$6)")
            .bind(f.owner).bind(operations[index]).bind(commands[index]).bind(serde_json::json!({"storage_reference_fixture":commands[index]}))
            .bind(if index==0 { None } else { Some(tokens[index-1]) }).bind(tokens[index]).execute(&pool).await?;
    }
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 day' WHERE owner_id=$1")
        .bind(f.owner).execute(&pool).await?;
    for token in tokens {
        let live: bool =
            sqlx::query_scalar("SELECT companion_connected_token_live($1,$2)")
                .bind(f.owner)
                .bind(token)
                .fetch_one(&pool)
                .await?;
        assert!(
            live,
            "Waiting/transfer successor must pin every predecessor"
        );
    }
    assert!(sqlx::query("DELETE FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(operations[0]).execute(&pool).await.is_err());
    assert!(sqlx::query("DELETE FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(operations[0]).execute(&pool).await.is_err());
    sqlx::query("UPDATE playback_continuations SET consumed_command_id=$3,consumed_at=clock_timestamp() WHERE owner_id=$1 AND token_id=$2")
        .bind(f.owner).bind(tokens[2]).bind(commands[3]).execute(&pool).await?;
    for token in tokens {
        let live: bool =
            sqlx::query_scalar("SELECT companion_connected_token_live($1,$2)")
                .bind(f.owner)
                .bind(token)
                .fetch_one(&pool)
                .await?;
        assert!(!live);
    }
    let deleted = sqlx::query(
        "DELETE FROM companion_connected_domain_attempts WHERE owner_id=$1",
    )
    .bind(f.owner)
    .execute(&pool)
    .await?;
    assert_eq!(deleted.rows_affected(), 3);
    let retained_tokens: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM playback_continuations WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        retained_tokens, 3,
        "phase pruning never forgets domain consumption tombstones"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_storage_commands_are_atomic_facts_and_replay_cannot_reinsert(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let target = StartTarget::OrdinaryMedia {
        media_id: f.snapshot.context.as_ref().unwrap().media_id(),
        intent: OrdinaryViewingStartIntent::Resume,
    };
    let first = command(
        &f,
        Action::PlaySelected {
            target: target.clone(),
            placement: Placement::Next,
        },
    );
    assert!(matches!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, first)
            .await,
        Err(CompanionError::Conflict("unsupported_action"))
    ));
    f.repo = f.repo.clone().with_connected_queue_for_tests();
    f.snapshot.sequence += 1;
    f.snapshot.capabilities.actions.extend([
        ActionKind::PlaySelected,
        ActionKind::QueueRemove,
        ActionKind::QueueMove,
    ]);
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    let before_watch = watch_snapshot(&pool, f.owner).await?;
    let first = command(
        &f,
        Action::PlaySelected {
            target: target.clone(),
            placement: Placement::Next,
        },
    );
    let accepted = f
        .repo
        .submit_connected_command(f.controller, &f.corpus, first.clone())
        .await?;
    assert_eq!(accepted.execution, Execution::Observed);
    assert_eq!(accepted.execution_id, None);
    let Some(ObservedEffect::QueueChanged {
        entry_id: first_id,
        revision: 2,
    }) = accepted.observed
    else {
        panic!("enqueue needs a server queue fact, not Started")
    };
    let second = command(
        &f,
        Action::PlaySelected {
            target,
            placement: Placement::Next,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, second.clone())
        .await?;
    let queue = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(queue.entries.len(), 2);
    assert_eq!(queue.entries[0].entry_id, first_id);
    let second_id = queue.entries[1].entry_id;
    let replay = f
        .repo
        .submit_connected_command(f.controller, &f.corpus, first.clone())
        .await?;
    assert_eq!(
        replay.observed,
        Some(ObservedEffect::QueueChanged {
            entry_id: first_id,
            revision: 2
        })
    );
    assert_eq!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?,
        queue
    );
    assert!(
        authorize(&f, &first).await.is_err(),
        "enqueue cannot mint a native load permit"
    );
    assert!(sqlx::query("DELETE FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(first.operation_id).execute(&pool).await.is_err());
    let move_request = command(
        &f,
        Action::QueueMove {
            entry_id: first_id,
            before_entry_id: None,
            expected_queue_revision: queue.revision,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, move_request)
        .await?;
    let moved = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(
        moved.entries.iter().map(|e| e.entry_id).collect::<Vec<_>>(),
        vec![second_id, first_id]
    );
    let stale_remove = command(
        &f,
        Action::QueueRemove {
            entry_id: first_id,
            expected_queue_revision: queue.revision,
        },
    );
    assert!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, stale_remove)
            .await
            .is_err()
    );
    assert_eq!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?,
        moved
    );
    let remove = command(
        &f,
        Action::QueueRemove {
            entry_id: first_id,
            expected_queue_revision: moved.revision,
        },
    );
    sqlx::raw_sql("CREATE FUNCTION connected_queue_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.request#>>'{action,kind}'='queue_remove' THEN RAISE EXCEPTION 'controlled late receipt insert failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER connected_queue_abort BEFORE INSERT ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION connected_queue_abort();")
        .execute(&pool).await?;
    assert!(
        f.repo
            .submit_connected_command(f.controller, &f.corpus, remove.clone())
            .await
            .is_err()
    );
    assert_eq!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?,
        moved,
        "queue update must roll back with receipt insertion"
    );
    sqlx::raw_sql("DROP TRIGGER connected_queue_abort ON companion_connected_operations; DROP FUNCTION connected_queue_abort();").execute(&pool).await?;
    f.repo
        .submit_connected_command(f.controller, &f.corpus, remove)
        .await?;
    let removed = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(
        removed
            .entries
            .iter()
            .map(|e| e.entry_id)
            .collect::<Vec<_>>(),
        vec![second_id]
    );
    // Replaying the original enqueue after removal returns its original fact;
    // it does not create a replacement entry under the retained operation ID.
    f.repo
        .submit_connected_command(f.controller, &f.corpus, first)
        .await?;
    assert_eq!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await?,
        removed
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before_watch);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await?;
    let denied = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(denied.unavailable_entry_ids, vec![second_id]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_storage_readback_is_session_scoped_and_missing_is_not_recreated(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let queue = f
        .repo
        .read_connected_queue(f.controller, f.grant.grant_id)
        .await?;
    assert_eq!(queue.version, 1);
    assert_eq!(queue.revision, 1);
    assert!(
        queue.entries.is_empty()
            && queue.continuation.is_none()
            && !queue.boundary_pending
    );
    assert!(
        f.repo
            .read_connected_queue(f.sibling, f.grant.grant_id)
            .await
            .is_err()
    );
    sqlx::query("DELETE FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).execute(&pool).await?;
    // An untouched lazy queue is reconstructible; historical operation evidence
    // makes a subsequently missing queue an actual loss, never an empty queue.
    let historical = command(&f, Action::Pause);
    seed_historical_control(&pool, &f, &historical, false).await?;
    sqlx::query("DELETE FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).execute(&pool).await?;
    assert!(matches!(
        f.repo
            .read_connected_queue(f.controller, f.grant.grant_id)
            .await,
        Err(CompanionError::Conflict("queue_evidence_unavailable"))
    ));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_queues WHERE owner_id=$1 AND incarnation=$2")
        .bind(f.owner).bind(f.incarnation).fetch_one(&pool).await?;
    assert_eq!(count, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_queue_storage_pending_and_unknown_phase_records_cannot_be_pruned(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let request = command(&f, Action::Pause);
    let permit = seed_historical_control(&pool, &f, &request, true)
        .await?
        .unwrap();
    let Some(PlaybackContext::Ordinary { binding }) = &f.snapshot.context
    else {
        unreachable!()
    };
    let progress = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: f.snapshot.fence.local_generation,
        event_sequence: 2,
        position_ms: 45_000,
        duration_ms: Some(100_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: 1,
    };
    // Controlled storage fixture: a captured phase which has not invoked its
    // hook. It creates no watch receipt/progress and is not domain acceptance.
    sqlx::query("INSERT INTO companion_connected_domain_attempts(owner_id,operation_id,phase,domain_command_id,request) VALUES($1,$2,'observe',$3,$4)")
        .bind(f.owner).bind(request.operation_id).bind(progress.command_id).bind(serde_json::json!({"kind":"observe","request":progress})).execute(&pool).await?;
    let receipt = f
        .repo
        .fail_connected_command(
            f.receiver,
            request.operation_id,
            ReportFailure {
                execution_id: permit.execution_id,
                kind: FailureKind::Unknown,
            },
        )
        .await?;
    assert_eq!(receipt.execution, Execution::Unknown);
    sqlx::query("UPDATE companion_connected_operations SET retained_until=clock_timestamp()-interval '1 day' WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).execute(&pool).await?;
    assert!(sqlx::query("DELETE FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2")
        .bind(f.owner).bind(request.operation_id).execute(&pool).await.is_err());
    assert!(sqlx::query("DELETE FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).execute(&pool).await.is_err());
    let retained: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND first_fact IS NULL")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(retained, 1);
    Ok(())
}
