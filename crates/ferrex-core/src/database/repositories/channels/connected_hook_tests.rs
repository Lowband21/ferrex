//! Caller-owned atomicity, receipt replay and source-negotiation checks.
mod connected_domain;
#[path = "../../../../tests/support/empty_schedule.rs"]
mod empty_schedule;
use super::*;
use crate::{
    database::{
        repositories::{
            collections::channel_source::corpus_on,
            watch_status::ledger::{
                begin_ordinary_viewing_in_transaction,
                observe_ordinary_viewing_in_transaction,
            },
        },
        repository_ports::watch_status::IdentifiedWatchStatusRepository,
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
};
use anyhow::Result;
use ferrex_model::{LibraryId, SeriesID};
use sqlx::{PgConnection, postgres::PgPoolOptions};

struct Fixture {
    pool: PgPool,
    owner: Uuid,
    corpus: AuthorizedCorpus,
    series: MediaID,
    episode: MediaID,
    collection: CollectionId,
}

async fn fixture(pool: &PgPool) -> Result<Fixture> {
    // A hook taking another pool transaction would stall while its caller owns
    // this sole connection, even without an additional account-lock deadlock.
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=ferrex,public")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let owner = Uuid::now_v7();
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    let episode = Uuid::now_v7();
    let file = Uuid::now_v7();
    let collection = CollectionId(Uuid::now_v7());
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Connected hook fixture')")
        .bind(owner).bind(format!("connected-{owner}")).execute(&pool).await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$2,'tvshows',ARRAY['/fixture/connected'],false,false)")
        .bind(library).bind(format!("Connected {library}")).execute(&pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,700051,'Connected series')")
        .bind(series).bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,700051,$3)")
        .bind(season).bind(series).bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'connected.mkv',100)")
        .bind(file).bind(library).bind(episode).bind(format!("/fixture/connected/{episode}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,700051)")
        .bind(episode).bind(series).bind(season).bind(file).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,runtime) VALUES($1,700051001,'Connected episode',10)")
        .bind(episode).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Connected source','user',$3,'manual','manual','private')")
        .bind(collection.0).bind(collection.stable_key()).bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,'series',$3,100)")
        .bind(collection.0).bind(format!("series:{series}")).bind(series).execute(&pool).await?;
    let corpus = corpus_on(&mut *pool.acquire().await?, owner).await?;
    assert!(corpus.permits_library(LibraryId(library)));
    Ok(Fixture {
        pool,
        owner,
        corpus,
        series: MediaID::Series(SeriesID(series)),
        episode: MediaID::Episode(EpisodeID(episode)),
        collection,
    })
}

async fn snapshot(connection: &mut PgConnection, owner: Uuid) -> Result<Value> {
    Ok(sqlx::query_scalar(r#"SELECT jsonb_build_object(
        'channels',(SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM channels t WHERE owner_id=$1),
        'mode',(SELECT to_jsonb(t) FROM channel_modes t WHERE owner_id=$1),
        'turns',(SELECT jsonb_agg(to_jsonb(t) ORDER BY turn_id) FROM channel_turns t WHERE owner_id=$1),
        'execution',(SELECT jsonb_agg(to_jsonb(t) ORDER BY turn_id,item_index) FROM channel_turn_item_states t WHERE owner_id=$1),
        'cursors',(SELECT jsonb_agg(to_jsonb(t) ORDER BY cursor_id) FROM channel_shared_cursors t WHERE owner_id=$1),
        'items',(SELECT jsonb_agg(to_jsonb(t) ORDER BY cursor_id,cycle,canonical_media_key) FROM channel_item_progress t WHERE owner_id=$1),
        'sources',(SELECT jsonb_agg(to_jsonb(t) ORDER BY source_id) FROM channel_source_states t WHERE owner_id=$1),
        'channel_receipts',(SELECT jsonb_agg(to_jsonb(t) ORDER BY command_id) FROM channel_receipts t WHERE owner_id=$1),
        'watch_receipts',(SELECT jsonb_agg(to_jsonb(t) ORDER BY command_id) FROM watch_command_receipts t WHERE owner_id=$1),
        'viewings',(SELECT jsonb_agg(to_jsonb(t) ORDER BY viewing_id) FROM watch_viewings t WHERE owner_id=$1),
        'events',(SELECT jsonb_agg(to_jsonb(t) ORDER BY event_order) FROM watch_events t WHERE owner_id=$1),
        'global',(SELECT jsonb_agg(to_jsonb(t) ORDER BY canonical_media_key) FROM user_global_watch_state t WHERE owner_id=$1),
        'ordinary',(SELECT jsonb_agg(to_jsonb(t) ORDER BY media_uuid) FROM user_watch_progress t WHERE user_id=$1),
        'completed',(SELECT jsonb_agg(to_jsonb(t) ORDER BY media_uuid) FROM user_completed_media t WHERE user_id=$1),
        'episode',(SELECT jsonb_agg(to_jsonb(t) ORDER BY tmdb_series_id,season_number,episode_number) FROM user_episode_state t WHERE user_id=$1),
        'mutations',(SELECT jsonb_agg(to_jsonb(t) ORDER BY canonical_media_key) FROM watch_ordinary_mutations t WHERE owner_id=$1),
        'watch_fence',(SELECT to_jsonb(t) FROM catalog_index_watch_sequence t WHERE account_id=$1))"#)
        .bind(owner).fetch_one(connection).await?)
}

async fn outer_owner_lock(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> Result<()> {
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(owner)
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

fn negotiation() -> ChannelNegotiation {
    ChannelNegotiation {
        personal_channels_version: Some(1),
        collection_source_version: Some(1),
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_hook_ordinary_effects_receipts_and_outer_failure_are_atomic(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let device = Uuid::now_v7();
    let begin = BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id: f.episode,
        intent: OrdinaryViewingStartIntent::Resume,
        resume_viewing_id: None,
    };
    let before = snapshot(&mut *f.pool.acquire().await?, f.owner).await?;
    let mut tx = f.pool.begin().await?;
    outer_owner_lock(&mut tx, f.owner).await?;
    corpus_on(&mut tx, f.owner).await?;
    PostgresWatchStatusRepository::lock_watch_account(&mut tx, f.owner).await?;
    let binding = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        begin_ordinary_viewing_in_transaction(
            &mut tx, &f.corpus, device, &begin,
        ),
    )
    .await??;
    let mut observation = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        expected_viewing_revision: binding.revision,
        local_engine_generation: 1,
        event_sequence: 1,
        position_ms: 575_000,
        duration_ms: Some(600_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
    };
    let receipt = observe_ordinary_viewing_in_transaction(
        &mut tx,
        &f.corpus,
        device,
        binding.viewing_id,
        &observation,
    )
    .await?;
    assert!(receipt.completion_applied && !receipt.playback_closed);
    let accepted = snapshot(&mut tx, f.owner).await?;
    assert_eq!(accepted["global"][0]["completion_count"], 1);
    assert_eq!(accepted["watch_receipts"].as_array().unwrap().len(), 2);
    assert_eq!(
        observe_ordinary_viewing_in_transaction(
            &mut tx,
            &f.corpus,
            device,
            binding.viewing_id,
            &observation
        )
        .await?,
        receipt
    );
    assert_eq!(snapshot(&mut tx, f.owner).await?, accepted);
    // A later companion-side failure must roll back all earlier domain writes,
    // even though both hooks already returned successful in-memory results.
    assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
    tx.rollback().await?;
    assert_eq!(
        snapshot(&mut *f.pool.acquire().await?, f.owner).await?,
        before
    );

    let watch = PostgresWatchStatusRepository::new(f.pool.clone());
    let binding = watch
        .begin_ordinary_viewing_authorized(&f.corpus, device, &begin)
        .await?;
    observation.binding = binding.clone();
    observation.expected_viewing_revision = binding.revision;
    let committed = watch
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            device,
            binding.viewing_id,
            &observation,
        )
        .await?;
    assert_eq!(
        watch
            .begin_ordinary_viewing_authorized(&f.corpus, device, &begin)
            .await?,
        binding
    );
    let before = snapshot(&mut *f.pool.acquire().await?, f.owner).await?;
    let mut tx = f.pool.begin().await?;
    outer_owner_lock(&mut tx, f.owner).await?;
    assert_eq!(
        observe_ordinary_viewing_in_transaction(
            &mut tx,
            &f.corpus,
            device,
            binding.viewing_id,
            &observation
        )
        .await?,
        committed
    );
    assert_eq!(snapshot(&mut tx, f.owner).await?, before);
    // Historical receipt replay must still recheck current corpus authority.
    sqlx::query("UPDATE account_content_policies SET revision=revision+1 WHERE account_id=$1")
        .bind(f.owner).execute(&mut *tx).await?;
    let denied = observe_ordinary_viewing_in_transaction(
        &mut tx,
        &f.corpus,
        device,
        binding.viewing_id,
        &observation,
    )
    .await
    .unwrap_err();
    assert!(denied.to_string().contains("content access changed"));
    tx.rollback().await?;
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_hook_personal_savepoints_do_not_commit_outer_effects(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Connected personal".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntry {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: f.series,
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
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: 0,
        expected_session_revision: Some(0),
        expected_definition_revision: Some(def.revision),
        device_id: Uuid::now_v7(),
        command: PersonalChannelCommand::Start { channel_id: def.id },
    };
    let before = snapshot(&mut *f.pool.acquire().await?, f.owner).await?;
    let mut tx = repo.source_command_transaction().await?;
    let isolation: String = sqlx::query_scalar("SHOW transaction_isolation")
        .fetch_one(&mut *tx)
        .await?;
    let timeout: String = sqlx::query_scalar("SHOW statement_timeout")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(isolation, "repeatable read");
    assert_eq!(timeout, "5s");
    outer_owner_lock(&mut tx, f.owner).await?;
    let started = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        repo.personal_command_in_transaction(
            &mut tx,
            f.owner,
            request.clone(),
            negotiation(),
        ),
    )
    .await??;
    let observation = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: started.mode.revision,
        expected_session_revision: started.receipt.session_revision,
        expected_definition_revision: Some(def.revision),
        device_id: request.device_id,
        command: PersonalChannelCommand::Checkpoint {
            observation: PersonalChannelPlaybackObservation {
                ticket: started.directive.unwrap(),
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 575_000,
                duration_ms: Some(600_000),
            },
        },
    };
    let response = repo
        .personal_command_in_transaction(
            &mut tx,
            f.owner,
            observation.clone(),
            negotiation(),
        )
        .await?;
    let accepted = snapshot(&mut tx, f.owner).await?;
    assert_eq!(accepted["global"][0]["completion_count"], 1);
    assert!(accepted["ordinary"].is_null() && accepted["completed"].is_null());
    let replay = repo
        .personal_command_in_transaction(
            &mut tx,
            f.owner,
            observation,
            negotiation(),
        )
        .await?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive, response.directive);
    assert_eq!(snapshot(&mut tx, f.owner).await?, accepted);
    let finite = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: response.mode.revision,
        expected_session_revision: response.receipt.session_revision,
        expected_definition_revision: Some(def.revision),
        device_id: request.device_id,
        command: ChannelCommand::Start { channel_id: def.id },
    };
    assert!(
        repo.command_in_transaction(&mut tx, f.owner, finite.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("channel_personal_companion_upgrade_required")
    );
    assert!(
        repo.command_with_source_in_transaction(
            &mut tx,
            f.owner,
            finite,
            Some(1)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("channel_personal_upgrade_required")
    );
    assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
    tx.rollback().await?;
    assert_eq!(
        snapshot(&mut *f.pool.acquire().await?, f.owner).await?,
        before
    );
    // The public wrapper still commits, and the hook reconciles that exact
    // immutable request before its now-stale mode/session CAS.
    let committed = repo
        .personal_command(f.owner, request.clone(), negotiation())
        .await?;
    let before = snapshot(&mut *f.pool.acquire().await?, f.owner).await?;
    let mut tx = repo.source_command_transaction().await?;
    let replay = repo
        .personal_command_in_transaction(
            &mut tx,
            f.owner,
            request,
            negotiation(),
        )
        .await?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive, committed.directive);
    assert_eq!(snapshot(&mut tx, f.owner).await?, before);
    tx.rollback().await?;
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_hook_finite_source_negotiation_and_receipt_stay_in_caller_tx(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let preview = repo
        .collection_preview(
            f.owner,
            CollectionChannelPreviewRequest {
                title: "Connected finite".into(),
                collection_id: f.collection,
                policy: ChannelPolicy::default(),
            },
            Some(1),
        )
        .await?;
    let def = repo
        .save_qualified(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?;
    let request = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: 0,
        expected_definition_revision: Some(def.revision),
        expected_session_revision: Some(0),
        device_id: Uuid::now_v7(),
        command: ChannelCommand::Start { channel_id: def.id },
    };
    let before = snapshot(&mut *f.pool.acquire().await?, f.owner).await?;
    let mut tx = repo.source_command_transaction().await?;
    outer_owner_lock(&mut tx, f.owner).await?;
    for version in [None, Some(99)] {
        let denied = repo
            .command_with_source_in_transaction(
                &mut tx,
                f.owner,
                request.clone(),
                version,
            )
            .await
            .unwrap_err();
        assert!(
            denied
                .to_string()
                .contains("channel_source_upgrade_required")
        );
    }
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        repo.command_with_source_in_transaction(
            &mut tx,
            f.owner,
            request.clone(),
            Some(1),
        ),
    )
    .await??;
    assert!(response.directive.is_some());
    let accepted = snapshot(&mut tx, f.owner).await?;
    assert_eq!(
        repo.command_with_source_in_transaction(
            &mut tx,
            f.owner,
            request.clone(),
            Some(1)
        )
        .await?,
        response
    );
    assert_eq!(snapshot(&mut tx, f.owner).await?, accepted);
    tx.rollback().await?;
    assert_eq!(
        snapshot(&mut *f.pool.acquire().await?, f.owner).await?,
        before
    );
    let committed = repo
        .command_qualified(f.owner, request.clone(), Some(1))
        .await?;
    assert_eq!(
        repo.command_qualified(f.owner, request, Some(1)).await?,
        committed
    );
    Ok(())
}
