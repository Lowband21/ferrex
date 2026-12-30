//! Consequential persistence semantics, using only generated fixture media/users.
use anyhow::Result;
use ferrex_core::{
    api::types::channels::*,
    database::repositories::channels::PostgresChannelRepository,
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID};
use sqlx::PgPool;
use uuid::Uuid;
fn library() -> LibraryId {
    LibraryId(Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap())
}
async fn owner(pool: &PgPool) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Channel fixture')").bind(id).bind(format!("channel-{id}")).execute(pool).await?;
    Ok(id)
}
async fn media(pool: &PgPool, episode: bool) -> Result<MediaID> {
    let id = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,$4::media_type,$5,'fixture.mkv',100)")
        .bind(file).bind(library().to_uuid()).bind(id).bind(if episode {"episode"}else{"movie"}).bind(format!("/fixture/channels/{id}.mkv")).execute(pool).await?;
    if episode {
        let series = Uuid::now_v7();
        let season = Uuid::now_v7();
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,999,'Fixture series')").bind(series).bind(library().to_uuid()).execute(pool).await?;
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,999,$3)").bind(season).bind(series).bind(library().to_uuid()).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,999)").bind(id).bind(series).bind(season).bind(file).execute(pool).await?;
        Ok(MediaID::Episode(EpisodeID(id)))
    } else {
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,'Fixture movie',1)").bind(id).bind(library().to_uuid()).bind(file).bind((id.as_u128()%100000000) as i64).execute(pool).await?;
        Ok(MediaID::Movie(MovieID(id)))
    }
}
async fn create(
    repo: &PostgresChannelRepository,
    user: Uuid,
    ids: Vec<MediaID>,
) -> Result<ChannelDefinition> {
    let preview = repo
        .preview(
            user,
            ChannelPreviewRequest {
                title: "Fixture channel".into(),
                library_id: library(),
                additional_library_ids: Vec::new(),
                source: ChannelSource::Manual { media_ids: ids },
                policy: Default::default(),
            },
        )
        .await?;
    Ok(repo
        .save(
            user,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?)
}
fn command(
    mode: &ChannelMode,
    session: &ChannelSession,
    device: Uuid,
    command: ChannelCommand,
) -> ChannelCommandRequest {
    ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.revision,
        expected_definition_revision: None,
        expected_session_revision: Some(session.revision),
        device_id: device,
        command,
    }
}
fn observed(
    ticket: ChannelPlaybackTicket,
    position: u64,
    sequence: u64,
) -> ChannelPlaybackObservation {
    ChannelPlaybackObservation {
        ticket,
        local_engine_generation: 1,
        event_sequence: sequence,
        position_ms: position,
        duration_ms: Some(600_000),
    }
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn immutable_preview_owner_and_save_receipt(pool: PgPool) -> Result<()> {
    let user = owner(&pool).await?;
    let other = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .preview(
            user,
            ChannelPreviewRequest {
                title: "Mixed".into(),
                library_id: library(),
                additional_library_ids: Vec::new(),
                source: ChannelSource::Manual {
                    media_ids: vec![movie],
                },
                policy: Default::default(),
            },
        )
        .await?;
    assert_eq!(repo.mode(user).await?.mode, ChannelMode::default());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_watch_progress WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 0);
    let save = SaveChannelRequest {
        preview_id: preview.preview_id,
        command_id: Uuid::now_v7(),
    };
    assert!(repo.save(other, save.clone()).await.is_err());
    let definition = repo.save(user, save.clone()).await?;
    assert_eq!(definition.preview.entries, preview.entries);
    assert_eq!(repo.save(user, save.clone()).await?, definition);
    assert_eq!(repo.list(user).await?.len(), 1);
    assert!(repo.get(other, definition.id).await.is_err());
    let mut altered = save;
    altered.preview_id = Uuid::now_v7();
    assert!(repo.save(user, altered).await.is_err());
    assert_eq!(
        repo.session(user, definition.id).await?.status,
        ChannelSessionStatus::Paused
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn mixed_switch_resume_duplicate_eof_and_atomic_watch(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let episode = media(&pool, true).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let a = create(&repo, user, vec![movie, episode]).await?;
    let b = create(&repo, user, vec![episode, movie]).await?;
    let state = repo.mode(user).await?;
    let start = repo
        .command(
            user,
            command(
                &state.mode,
                &repo.session(user, a.id).await?,
                device,
                ChannelCommand::Start { channel_id: a.id },
            ),
        )
        .await?;
    let ticket_a = start.directive.clone().unwrap();
    // A direct position exists independently of the channel's cursor.
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,91,600,10000,10000)")
        .bind(user).bind(movie.as_uuid()).execute(&pool).await?;
    assert!(
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT last_watched_ms FROM channels WHERE id=$1"
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await?
        .is_none()
    );
    let switched = repo
        .command(
            user,
            command(
                &start.mode,
                start.session.as_ref().unwrap(),
                device,
                ChannelCommand::Switch {
                    channel_id: b.id,
                    observation: Some(observed(ticket_a.clone(), 123_000, 1)),
                },
            ),
        )
        .await?;
    let ticket_b = switched.directive.clone().unwrap();
    assert_eq!(ticket_b.media_id, episode);
    let resumed = repo
        .command(
            user,
            command(
                &switched.mode,
                switched.session.as_ref().unwrap(),
                device,
                ChannelCommand::Switch {
                    channel_id: a.id,
                    observation: Some(observed(ticket_b, 60_000, 1)),
                },
            ),
        )
        .await?;
    assert_eq!(
        resumed.directive.as_ref().unwrap().resume_position_ms,
        123_000
    );
    assert_eq!(repo.session(user, b.id).await?.position_ms, 60_000);
    let saved: (f32, i64) = sqlx::query_as("SELECT position,last_watched FROM user_resume_movies WHERE user_id=$1 AND media_uuid=$2")
        .bind(user).bind(movie.as_uuid()).fetch_one(&pool).await?;
    assert_eq!(saved, (91.0, 10_000));
    assert_eq!(sqlx::query_scalar::<_,f32>("SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2")
        .bind(user).bind(movie.as_uuid()).fetch_one(&pool).await?,123.0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_resume_episodes WHERE user_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    // Queued old A EOF cannot advance the resumed A generation.
    let stale = command(
        &resumed.mode,
        resumed.session.as_ref().unwrap(),
        device,
        ChannelCommand::Advance {
            ticket: ticket_a.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observed(ticket_a, 600_000, 2)),
        },
    );
    assert!(repo.command(user, stale).await.is_err());
    let eof_ticket = resumed.directive.clone().unwrap();
    let eof = command(
        &resumed.mode,
        resumed.session.as_ref().unwrap(),
        device,
        ChannelCommand::Advance {
            ticket: eof_ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observed(eof_ticket, 600_000, 1)),
        },
    );
    let advanced = repo.command(user, eof.clone()).await?;
    assert_eq!(advanced.directive.as_ref().unwrap().media_id, episode);
    let observed_at: i64 =
        sqlx::query_scalar("SELECT last_watched_ms FROM channels WHERE id=$1")
            .bind(a.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(repo.command(user, eof.clone()).await?, advanced);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT last_watched_ms FROM channels WHERE id=$1"
        )
        .bind(a.id)
        .fetch_one(&pool)
        .await?,
        observed_at
    );
    let after: (f32, i64) = sqlx::query_as("SELECT position,last_watched FROM user_resume_movies WHERE user_id=$1 AND media_uuid=$2")
        .bind(user).bind(movie.as_uuid()).fetch_one(&pool).await?;
    assert_eq!(after, saved);
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM user_completed_media WHERE user_id=$1 AND media_uuid=$2").bind(user).bind(movie.as_uuid()).fetch_one(&pool).await?;
    assert_eq!(count, 1);
    // A failed write after reduction must roll back cursor, watch and receipt together.
    sqlx::query("CREATE FUNCTION reject_channel_receipt() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture receipt failure'; END $$").execute(&pool).await?;
    sqlx::query("CREATE TRIGGER reject_channel_receipt BEFORE INSERT ON channel_receipts FOR EACH ROW EXECUTE FUNCTION reject_channel_receipt()").execute(&pool).await?;
    let ticket = advanced.directive.clone().unwrap();
    let next = command(
        &advanced.mode,
        advanced.session.as_ref().unwrap(),
        device,
        ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(observed(ticket, 600_000, 1)),
        },
    );
    assert!(repo.command(user, next).await.is_err());
    assert_eq!(repo.session(user, a.id).await?, advanced.session.unwrap());
    let completed:i64=sqlx::query_scalar("SELECT count(*) FROM user_completed_media WHERE user_id=$1 AND media_uuid=$2").bind(user).bind(episode.as_uuid()).fetch_one(&pool).await?;
    assert_eq!(completed, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn unavailable_tail_has_no_false_watch_and_requires_explicit_skip(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let first = media(&pool, false).await?;
    let missing = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let definition = create(&repo, user, vec![first, missing]).await?;
    let state = repo.mode(user).await?;
    let device = Uuid::now_v7();
    let start = repo
        .command(
            user,
            command(
                &state.mode,
                &repo.session(user, definition.id).await?,
                device,
                ChannelCommand::Start {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    sqlx::query("UPDATE media_files SET is_available=false,tombstoned_at=now() WHERE media_id=$1").bind(missing.as_uuid()).execute(&pool).await?;
    let skipped = repo
        .command(
            user,
            command(
                &start.mode,
                start.session.as_ref().unwrap(),
                device,
                ChannelCommand::Advance {
                    ticket: start.directive.unwrap(),
                    reason: ChannelAdvanceReason::UserSkip,
                    observation: None,
                },
            ),
        )
        .await?;
    assert!(skipped.directive.is_none());
    assert_eq!(
        skipped.session.as_ref().unwrap().status,
        ChannelSessionStatus::NeedsAttention
    );
    let ended = repo
        .command(
            user,
            command(
                &skipped.mode,
                skipped.session.as_ref().unwrap(),
                device,
                ChannelCommand::Advance {
                    ticket: skipped
                        .session
                        .as_ref()
                        .unwrap()
                        .ticket
                        .clone()
                        .unwrap(),
                    reason: ChannelAdvanceReason::Unavailable,
                    observation: None,
                },
            ),
        )
        .await?;
    assert_eq!(
        ended.session.unwrap().status,
        ChannelSessionStatus::Exhausted
    );
    let completed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_completed_media WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(completed, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn tail_versions_and_logout_fence_survive_repository_recreation(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let first = media(&pool, false).await?;
    let second = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let definition = create(&repo, user, vec![first, second]).await?;
    let original = repo.session(user, definition.id).await?;
    let state = repo.mode(user).await?;
    let device = Uuid::now_v7();
    let edit = repo
        .command(
            user,
            command(
                &state.mode,
                &original,
                device,
                ChannelCommand::ApplyUpcoming {
                    channel_id: definition.id,
                    occurrence_ids: vec![
                        original.lineup.entries[1].occurrence_id,
                    ],
                },
            ),
        )
        .await?;
    let old: serde_json::Value =
        sqlx::query_scalar("SELECT document FROM channel_lineups WHERE id=$1")
            .bind(original.lineup.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(old, serde_json::to_value(&original.lineup)?);
    let edited = edit.session.as_ref().unwrap();
    assert_ne!(edited.lineup.id, original.lineup.id);
    let start_command = command(
        &edit.mode,
        edited,
        device,
        ChannelCommand::Start {
            channel_id: definition.id,
        },
    );
    let start = repo.command(user, start_command.clone()).await?;
    let ticket = start.directive.unwrap();
    assert_eq!(ticket.media_id, second);
    let before_release = repo.mode(user).await?;
    let mut tx = pool.begin().await?;
    repo.release_device_in_transaction(&mut tx, user, Uuid::now_v7())
        .await?;
    tx.commit().await?;
    assert_eq!(repo.mode(user).await?, before_release);
    let mut tx = pool.begin().await?;
    repo.release_device_in_transaction(&mut tx, user, device)
        .await?;
    tx.commit().await?;
    let reopened = PostgresChannelRepository::new(pool.clone());
    assert!(reopened.command(user, start_command).await.is_err());
    let recovered = reopened.mode(user).await?;
    assert!(recovered.mode.active_channel_id.is_none());
    assert!(recovered.mode.device_id.is_none());
    let session = reopened.session(user, definition.id).await?;
    assert_eq!(session.status, ChannelSessionStatus::Paused);
    assert!(session.ticket.is_none());
    assert!(
        reopened
            .command(
                user,
                command(
                    &recovered.mode,
                    &session,
                    device,
                    ChannelCommand::Advance {
                        ticket: ticket.clone(),
                        reason: ChannelAdvanceReason::Eof,
                        observation: Some(observed(ticket, 600_000, 1))
                    }
                )
            )
            .await
            .is_err()
    );
    reopened.release_user(user).await?;
    assert!(reopened.mode(user).await?.mode.revision > recovered.mode.revision);
    // Account logout fences even an inactive mode's already-authorized Start.
    let inactive_user = owner(&pool).await?;
    let inactive = create(&reopened, inactive_user, vec![first]).await?;
    let old_mode = reopened.mode(inactive_user).await?;
    let old_session = reopened.session(inactive_user, inactive.id).await?;
    reopened.release_user(inactive_user).await?;
    assert!(
        reopened
            .command(
                inactive_user,
                command(
                    &old_mode.mode,
                    &old_session,
                    device,
                    ChannelCommand::Start {
                        channel_id: inactive.id
                    }
                )
            )
            .await
            .is_err()
    );
    let new_user = owner(&pool).await?;
    reopened.release_user(new_user).await?;
    assert!(reopened.mode(new_user).await?.mode.revision > 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn cross_library_series_interleave_and_locked_proposal_provenance(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let episode = media(&pool, true).await?;
    let (series, season): (Uuid, Uuid) = sqlx::query_as(
        "SELECT series_id,season_id FROM episode_references WHERE id=$1",
    )
    .bind(episode.as_uuid())
    .fetch_one(&pool)
    .await?;
    let tv = Uuid::parse_str("cccccccc-cccc-cccc-cccc-cccccccccccc")?;
    sqlx::query("UPDATE series SET library_id=$2 WHERE id=$1")
        .bind(series)
        .bind(tv)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE season_references SET library_id=$2 WHERE id=$1")
        .bind(season)
        .bind(tv)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_files SET library_id=$2 WHERE media_id=$1")
        .bind(episode.as_uuid())
        .bind(tv)
        .execute(&pool)
        .await?;
    let second = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'second.mkv',100)").bind(file).bind(tv).bind(second).bind(format!("/fixture/channels/{second}.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,2,999)").bind(second).bind(series).bind(season).bind(file).execute(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let series_id = MediaID::Series(ferrex_model::SeriesID(series));
    let request = ChannelPreviewRequest {
        title: "Cross library".into(),
        library_id: library(),
        additional_library_ids: vec![LibraryId(tv)],
        source: ChannelSource::Manual {
            media_ids: vec![series_id, movie],
        },
        policy: Default::default(),
    };
    let preview = repo.preview(user, request.clone()).await?;
    assert_eq!(
        preview
            .entries
            .iter()
            .map(|e| e.media_id)
            .collect::<Vec<_>>(),
        vec![episode, movie, MediaID::Episode(EpisodeID(second))]
    );
    let mut out_of_scope = request;
    out_of_scope.additional_library_ids.clear();
    assert!(repo.preview(user, out_of_scope).await.is_err());
    let provenance = serde_json::json!({"recipe_revision":3,"candidate_hash":"fixture-grounded"});
    let accepted = repo
        .preview_resolved(
            user,
            ChannelPreviewRequest {
                title: "Locked series".into(),
                library_id: LibraryId(tv),
                additional_library_ids: Vec::new(),
                source: ChannelSource::Proposal {
                    proposal_id: Uuid::now_v7(),
                },
                policy: Default::default(),
            },
            vec![series_id],
            vec![series_id],
            Some(provenance.clone()),
        )
        .await?;
    assert!(accepted.entries.iter().all(|e| e.locked));
    assert_eq!(accepted.authoring_provenance, Some(provenance));
    let definition = repo
        .save(
            user,
            SaveChannelRequest {
                preview_id: accepted.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    let replacement = repo
        .preview(
            user,
            ChannelPreviewRequest {
                title: "Edited manually".into(),
                library_id: LibraryId(tv),
                additional_library_ids: Vec::new(),
                source: ChannelSource::Manual {
                    media_ids: vec![episode],
                },
                policy: Default::default(),
            },
        )
        .await?;
    repo.update(
        user,
        definition.id,
        UpdateChannelRequest {
            preview_id: replacement.preview_id,
            command_id: Uuid::now_v7(),
            expected_revision: definition.revision,
        },
    )
    .await?;
    let old: serde_json::Value = sqlx::query_scalar("SELECT document FROM channel_definition_versions WHERE channel_id=$1 AND revision=$2 AND owner_id=$3")
        .bind(definition.id).bind(definition.revision as i64).bind(user).fetch_one(&pool).await?;
    assert_eq!(old, serde_json::to_value(&definition)?);
    assert_eq!(
        old["preview"]["authoring_provenance"]["candidate_hash"],
        "fixture-grounded"
    );
    let session = repo.session(user, definition.id).await?;
    let state = repo.mode(user).await?;
    assert!(
        repo.command(
            user,
            command(
                &state.mode,
                &session,
                Uuid::now_v7(),
                ChannelCommand::ApplyUpcoming {
                    channel_id: definition.id,
                    occurrence_ids: Vec::new()
                }
            )
        )
        .await
        .is_err()
    );
    Ok(())
}

async fn collection_source(
    pool: &PgPool,
    user: Uuid,
    ids: &[MediaID],
) -> Result<ferrex_core::api::types::collections::CollectionId> {
    use ferrex_core::{
        api::types::collections::*,
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::CollectionRepository,
        },
    };
    let repo = PostgresCollectionRepository::new(pool.clone());
    let request: CreateCollectionRequest = serde_json::from_value(
        serde_json::json!({"title":"Shared source","owner":{"owner_type":"user","user_id":user}}),
    )?;
    let collection = repo.create_collection(request).await?;
    let id = collection.summary.identity.id;
    if !ids.is_empty() {
        repo.manual_add_collection_items(
            id,
            ManualAddCollectionItemsRequest {
                items: ids
                    .iter()
                    .map(|id| CollectionManualAddItem {
                        media_id: *id,
                        title_override: None,
                        position: None,
                    })
                    .collect(),
                expected_revision: None,
                duplicate_policy: None,
            },
            Some(user),
        )
        .await?;
    }
    Ok(id)
}
fn collection_request(
    id: ferrex_core::api::types::collections::CollectionId,
    limit: u16,
) -> CollectionChannelPreviewRequest {
    CollectionChannelPreviewRequest {
        title: "Collection channel".into(),
        collection_id: id,
        policy: ChannelPolicy {
            max_entries: limit,
            ..Default::default()
        },
    }
}
async fn accept_collection(
    repo: &PostgresChannelRepository,
    user: Uuid,
    preview: &ChannelPreview,
) -> Result<ChannelDefinition> {
    Ok(repo
        .save_qualified(
            user,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?)
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_complete_evidence_detects_late_window_changes_and_shared_identity(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::home::*,
        database::{
            repositories::{
                content_access::PostgresContentAccessRepository,
                home::HomeRepository,
            },
            repository_ports::content_access::ContentAccessRepository,
        },
        domain::home::{HomeCatalog, collection_row_key},
    };
    let user = owner(&pool).await?;
    let mut ids = vec![];
    for _ in 0..61 {
        ids.push(media(&pool, false).await?);
    }
    let source = collection_source(&pool, user, &ids).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let started = std::time::Instant::now();
    let a = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    let b = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    eprintln!(
        "H3B_MEASUREMENT logical=61 expansion=61 window=2 two_previews_ms={}",
        started.elapsed().as_millis()
    );
    assert_eq!(a.entries.len(), 2);
    let evidence = a.collection_source.as_ref().unwrap();
    assert!(evidence.complete);
    assert_eq!(evidence.logical_count, 61);
    assert_eq!(evidence.expanded_count, 61);
    assert!(evidence.same_observation(b.collection_source.as_ref().unwrap()));
    assert_ne!(a.entries[0].occurrence_id, b.entries[0].occurrence_id);
    sqlx::query(
        "UPDATE movie_references SET title='Late source edit' WHERE id=$1",
    )
    .bind(ids[60].as_uuid())
    .execute(&pool)
    .await?;
    let rejected = repo
        .save_qualified(
            user,
            SaveChannelRequest {
                preview_id: a.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await;
    assert!(
        rejected
            .unwrap_err()
            .to_string()
            .contains("channel_source_changed")
    );
    assert!(repo.list_qualified(user, Some(1)).await?.is_empty());
    let c = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(
        evidence.definition_revision,
        c.collection_source.as_ref().unwrap().definition_revision
    );
    assert_ne!(
        evidence.logical_hash,
        c.collection_source.as_ref().unwrap().logical_hash
    );
    let first = accept_collection(&repo, user, &c).await?;
    let d = repo
        .collection_preview(user, collection_request(source, 3), Some(1))
        .await?;
    let second = accept_collection(&repo, user, &d).await?;
    for channel in [&first, &second] {
        assert_eq!(
            channel.preview.request.source,
            ChannelSource::Collection {
                collection_id: source
            }
        );
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    let home = HomeRepository::new(
        pool.clone(),
        std::sync::Arc::new(HomeCatalog::production()),
    );
    let (revision, mut rows, _) = home.snapshot(&corpus).await?;
    rows.push(HomePreference {
        row_key: collection_row_key(source),
        position: rows.len() as u32,
        pinned: false,
        hidden: false,
    });
    home.attach(
        &corpus,
        HomeAttachRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: revision,
            expected_catalog_revision: home.catalog().revision().into(),
            collection_id: source,
            rows,
        },
    )
    .await?;
    assert_eq!(
        home.collection_snapshot(&corpus, source, Some(2))
            .await?
            .unwrap()
            .collection_id,
        source
    );
    assert!(
        repo.list(user)
            .await
            .unwrap_err()
            .to_string()
            .contains("upgrade_required")
    );
    assert_eq!(repo.list_qualified(user, Some(1)).await?.len(), 2);
    // A one-off watch update changes no collection membership or channel definition.
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,5,100,100,100)").bind(user).bind(ids[0].as_uuid()).execute(&pool).await?;
    assert_eq!(
        repo.get_qualified(user, first.id, Some(1)).await?.revision,
        first.revision
    );
    assert_eq!(
        repo.get_qualified(user, second.id, Some(1)).await?.revision,
        second.revision
    );
    assert_eq!(
        home.collection_snapshot(&corpus, source, Some(2))
            .await?
            .unwrap()
            .definition_revision,
        evidence.definition_revision
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_updates_preserve_playback_until_explicit_inactive_start(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::collections::*,
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::CollectionRepository,
        },
    };
    let user = owner(&pool).await?;
    let ids = vec![media(&pool, false).await?, media(&pool, false).await?];
    let source = collection_source(&pool, user, &ids).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    let definition = accept_collection(&repo, user, &preview).await?;
    let device = Uuid::now_v7();
    let initial = repo.mode(user).await?;
    let session = repo.session(user, definition.id).await?;
    let start = command(
        &initial.mode,
        &session,
        device,
        ChannelCommand::Start {
            channel_id: definition.id,
        },
    );
    assert!(
        repo.command(user, start.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("upgrade_required")
    );
    let playing = repo.command_qualified(user, start, Some(1)).await?;
    let before = playing.session.as_ref().unwrap().clone();
    let collections = PostgresCollectionRepository::new(pool.clone());
    collections
        .manual_remove_collection_items(
            source,
            ManualRemoveCollectionItemsRequest {
                item_keys: vec![CollectionMemberKey::for_media(&ids[1])],
                expected_revision: None,
            },
        )
        .await?;
    let revised = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    let updated = repo
        .update_qualified(
            user,
            definition.id,
            UpdateChannelRequest {
                preview_id: revised.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: definition.revision,
            },
            Some(1),
        )
        .await?;
    assert_eq!(repo.session(user, definition.id).await?, before);
    let exit = repo
        .command(
            user,
            command(
                &playing.mode,
                &before,
                device,
                ChannelCommand::Exit { observation: None },
            ),
        )
        .await?;
    let paused = exit.session.as_ref().unwrap();
    let mut adopt = command(
        &exit.mode,
        paused,
        device,
        ChannelCommand::Start {
            channel_id: definition.id,
        },
    );
    assert!(
        repo.command_qualified(user, adopt.clone(), Some(1))
            .await
            .is_err()
    );
    adopt.expected_definition_revision = Some(updated.revision);
    let adopted = repo.command_qualified(user, adopt, Some(1)).await?;
    let active = adopted.session.as_ref().unwrap();
    assert_eq!(active.lineup.definition_revision, updated.revision);
    assert_eq!(active.lineup.entries.len(), 1);
    assert_ne!(active.lineup.id, before.lineup.id);
    sqlx::query("UPDATE collection_definitions SET archived_at=now(),revision=revision+1 WHERE id=$1").bind(source.0).execute(&pool).await?;
    assert_eq!(
        repo.get_qualified(user, definition.id, Some(1))
            .await?
            .collection_source_state,
        Some(CollectionSourceState::Unavailable)
    );
    let paused = repo
        .command(
            user,
            command(
                &adopted.mode,
                active,
                device,
                ChannelCommand::Pause {
                    observation: observed(active.ticket.clone().unwrap(), 0, 1),
                },
            ),
        )
        .await?;
    assert_eq!(paused.session.as_ref().unwrap().lineup, active.lineup);
    let exited = repo
        .command(
            user,
            command(
                &paused.mode,
                paused.session.as_ref().unwrap(),
                device,
                ChannelCommand::Exit { observation: None },
            ),
        )
        .await?;
    assert!(exited.mode.active_channel_id.is_none());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_one_connection_empty_authority_and_replay_fences(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::content_access::UpdateContentAccessRequest,
        database::{
            repositories::content_access::PostgresContentAccessRepository,
            repository_ports::content_access::ContentAccessRepository,
        },
    };
    let user = owner(&pool).await?;
    let source = collection_source(&pool, user, &[]).await?;
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let repo = PostgresChannelRepository::new(single.clone());
    assert!(repo.list_qualified(user, Some(2)).await.is_err());
    let started = std::time::Instant::now();
    let empty = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert!(empty.entries.is_empty());
    assert_eq!(empty.collection_source.as_ref().unwrap().logical_count, 0);
    assert!(empty.request.additional_library_ids.is_empty());
    let request = SaveChannelRequest {
        preview_id: empty.preview_id,
        command_id: Uuid::now_v7(),
    };
    let saved = repo.save_qualified(user, request.clone(), Some(1)).await?;
    assert_eq!(
        repo.save_qualified(user, request.clone(), Some(1))
            .await?
            .id,
        saved.id
    );
    assert!(
        repo.save(user, request.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("upgrade_required")
    );
    assert_eq!(
        repo.get_qualified(user, saved.id, Some(1)).await?.id,
        saved.id
    );
    eprintln!(
        "H3B_MEASUREMENT one_connection_empty_preview_save_replay_read_ms={}",
        started.elapsed().as_millis()
    );
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(user).await?;
    access
        .update_policy(
            user,
            user,
            UpdateContentAccessRequest {
                expected_revision: corpus.policy_revision(),
                all_libraries: false,
                library_ids: vec![],
            },
        )
        .await?;
    assert!(
        repo.collection_preview(user, collection_request(source, 2), Some(1))
            .await
            .is_err()
    );
    assert!(repo.save_qualified(user, request, Some(1)).await.is_err());
    let ack = repo
        .archive_qualified(
            user,
            saved.id,
            ArchiveChannelRequest {
                expected_revision: saved.revision,
                archived: true,
            },
            Some(1),
        )
        .await?;
    assert!(ack.archived);
    single.close().await;
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_dynamic_watch_changes_and_foreign_owner_are_fenced(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::CollectionRepository,
        },
        domain::home::HomeCatalog,
    };
    let user = owner(&pool).await?;
    let outsider = owner(&pool).await?;
    let first = media(&pool, false).await?;
    let second = media(&pool, false).await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,50,100,100,100)").bind(user).bind(first.as_uuid()).execute(&pool).await?;
    let cat = HomeCatalog::production();
    let request = cat.definition("resume_progress").unwrap().copy_request(
        user,
        "Resume source".into(),
        cat.revision(),
    )?;
    let collections = PostgresCollectionRepository::new(pool.clone());
    let source = collections
        .create_collection(request)
        .await?
        .summary
        .identity
        .id;
    let repo = PostgresChannelRepository::new(pool.clone());
    assert!(
        repo.collection_preview(
            outsider,
            collection_request(source, 2),
            Some(1)
        )
        .await
        .is_err()
    );
    let preview = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(preview.entries[0].media_id, first);
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,50,100,200,200)").bind(user).bind(second.as_uuid()).execute(&pool).await?;
    assert!(
        accept_collection(&repo, user, &preview)
            .await
            .unwrap_err()
            .to_string()
            .contains("channel_source_changed")
    );
    let fresh = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(
        fresh
            .collection_source
            .as_ref()
            .unwrap()
            .definition_revision,
        preview
            .collection_source
            .as_ref()
            .unwrap()
            .definition_revision
    );
    assert_eq!(fresh.entries[0].media_id, second);
    // The shared resume rule contains both a user-bound predicate and a
    // sort. Both must use the reader, without rewriting the saved rule.
    let sharing =
        ferrex_core::database::repositories::sharing::SharingRepository::new(
            &pool,
            &ferrex_core::domain::users::rbac::UserPermissions {
                user_id: user,
                ..Default::default()
            },
        );
    let settings = sharing.collection(source.0).await?;
    sharing
        .set_collection(
            source.0,
            ferrex_core::api::types::sharing::SetVisibilityRequest {
                record_listens: None,
                music_assistant: None,
                channel_progress: None,
                expected_revision: settings.revision,
                visibility:
                    ferrex_core::api::types::sharing::SharingVisibility::Public,
                shared_user_ids: vec![],
            },
        )
        .await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,20,100,300,300)").bind(outsider).bind(first.as_uuid()).execute(&pool).await?;
    let theirs = repo
        .collection_preview(outsider, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(theirs.entries.len(), 1);
    assert_eq!(theirs.entries[0].media_id, first);
    assert_eq!(theirs.entries[0].resume_position_ms, 20_000);
    let current = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(current.entries[0].media_id, second);
    let saved = accept_collection(&repo, user, &current).await?;
    sqlx::query("UPDATE user_watch_progress SET position=80 WHERE user_id=$1 AND media_uuid=$2").bind(user).bind(second.as_uuid()).execute(&pool).await?;
    let mode = repo.mode(user).await?;
    let session = repo.session(user, saved.id).await?;
    let start = command(
        &mode.mode,
        &session,
        Uuid::now_v7(),
        ChannelCommand::Start {
            channel_id: saved.id,
        },
    );
    assert!(
        repo.command_qualified(user, start, Some(1))
            .await
            .unwrap_err()
            .to_string()
            .contains("channel_source_changed")
    );
    assert!(repo.mode(user).await?.mode.active_channel_id.is_none());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_series_expansion_is_complete_and_cross_library_ordered(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let episode = media(&pool, true).await?;
    let series: Uuid = sqlx::query_scalar(
        "SELECT series_id FROM episode_references WHERE id=$1",
    )
    .bind(episode.as_uuid())
    .fetch_one(&pool)
    .await?;
    let season: Uuid = sqlx::query_scalar(
        "SELECT season_id FROM episode_references WHERE id=$1",
    )
    .bind(episode.as_uuid())
    .fetch_one(&pool)
    .await?;
    sqlx::query(r#"WITH ids AS MATERIALIZED (SELECT uuidv7() mid,uuidv7() fid,n FROM generate_series(2,61)n),
        files AS(INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
          SELECT fid,$1,mid,'episode','/fixture/'||fid::text,fid::text,10 FROM ids RETURNING id)
        INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
          SELECT mid,$2,$3,fid,1,n,999 FROM ids JOIN files ON files.id=ids.fid"#).bind(library().0).bind(series).bind(season).execute(&pool).await?;
    let movie = media(&pool, false).await?;
    let other = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Other movies','movies',ARRAY['/other'])").bind(other).execute(&pool).await?;
    sqlx::query("UPDATE movie_references SET library_id=$2 WHERE id=$1")
        .bind(movie.as_uuid())
        .bind(other)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE media_files SET library_id=$2 WHERE media_id=$1")
        .bind(movie.as_uuid())
        .bind(other)
        .execute(&pool)
        .await?;
    let source = collection_source(
        &pool,
        user,
        &[MediaID::Series(ferrex_model::SeriesID(series)), movie],
    )
    .await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let p = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(p.collection_source.as_ref().unwrap().logical_count, 2);
    assert_eq!(p.collection_source.as_ref().unwrap().expanded_count, 62);
    assert_eq!(p.collection_source.as_ref().unwrap().libraries.len(), 2);
    assert_eq!(
        p.entries.iter().map(|e| e.media_id).collect::<Vec<_>>(),
        vec![episode, movie]
    );
    let last:Uuid=sqlx::query_scalar("SELECT id FROM episode_references WHERE series_id=$1 AND episode_number=61").bind(series).fetch_one(&pool).await?;
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,3,100)").bind(user).bind(last).execute(&pool).await?;
    assert!(
        accept_collection(&repo, user, &p)
            .await
            .unwrap_err()
            .to_string()
            .contains("channel_source_changed")
    );
    let fresh = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(
        fresh.collection_source.as_ref().unwrap().logical_hash,
        p.collection_source.as_ref().unwrap().logical_hash
    );
    assert_ne!(
        fresh.collection_source.as_ref().unwrap().expansion_hash,
        p.collection_source.as_ref().unwrap().expansion_hash
    );
    let season_source = collection_source(
        &pool,
        user,
        &[MediaID::Season(ferrex_model::SeasonID(season))],
    )
    .await?;
    assert!(
        repo.collection_preview(
            user,
            collection_request(season_source, 2),
            Some(1)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("season_unsupported")
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_coherent_snapshot_and_concurrent_acceptance_use_one_connection(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        database::{
            repositories::collections::PostgresCollectionRepository,
            repository_ports::collections::CollectionRepository,
        },
        domain::home::HomeCatalog,
    };
    let user = owner(&pool).await?;
    let first = media(&pool, false).await?;
    let second = media(&pool, false).await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,50,100,100,100)").bind(user).bind(first.as_uuid()).execute(&pool).await?;
    let cat = HomeCatalog::production();
    let source = PostgresCollectionRepository::new(pool.clone())
        .create_collection(
            cat.definition("resume_progress").unwrap().copy_request(
                user,
                "Coherent source".into(),
                cat.revision(),
            )?,
        )
        .await?
        .summary
        .identity
        .id;
    let name = format!("h3b-coherent-{user}");
    let options = (*pool.connect_options()).clone().application_name(&name);
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let repo = PostgresChannelRepository::new(single.clone());
    let mut lock = pool.begin().await?;
    sqlx::query("SELECT id FROM collection_definitions WHERE id=$1 FOR UPDATE")
        .bind(source.0)
        .fetch_one(&mut *lock)
        .await?;
    let worker = repo.clone();
    let task = tokio::spawn(async move {
        worker
            .collection_preview(user, collection_request(source, 2), Some(1))
            .await
    });
    // Synchronize on the actual database row-lock wait, not a guessed delay.
    tokio::time::timeout(std::time::Duration::from_secs(3),async {
        loop {
            let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name=$1 AND wait_event_type='Lock')").bind(&name).fetch_one(&pool).await?;
            if waiting {return Ok::<_,sqlx::Error>(());}
            tokio::task::yield_now().await;
        }
    }).await??;
    // A preview now locks the watch account before the collection. The
    // competing change must wait behind the preview, so drive it on another
    // connection and observe the lock before releasing the collection.
    let mut writer = pool.begin().await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *writer)
        .await?;
    let change = tokio::spawn(async move {
        sqlx::query("DELETE FROM user_watch_progress WHERE user_id=$1")
            .bind(user)
            .execute(&mut *writer)
            .await?;
        sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,50,100,200,200)").bind(user).bind(second.as_uuid()).execute(&mut *writer).await?;
        writer.commit().await
    });
    tokio::time::timeout(std::time::Duration::from_secs(3),async {
        loop {
            let waiting:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock')").bind(pid).fetch_one(&pool).await?;
            if waiting {return Ok::<_,sqlx::Error>(());}
            tokio::task::yield_now().await;
        }
    }).await??;
    lock.commit().await?;
    let old = task.await??;
    change.await??;
    assert_eq!(
        old.entries.iter().map(|e| e.media_id).collect::<Vec<_>>(),
        vec![first]
    );
    assert!(
        accept_collection(&repo, user, &old)
            .await
            .unwrap_err()
            .to_string()
            .contains("channel_source_changed")
    );
    let current = repo
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    assert_eq!(current.entries[0].media_id, second);
    let saved = accept_collection(&repo, user, &current).await?;
    // Separate actors race on the same owner/definition. Exactly one update can
    // win; the other must report CAS/serialization conflict without another write.
    let actor = PostgresChannelRepository::new(pool.clone());
    let a = actor
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    let b = actor
        .collection_preview(user, collection_request(source, 2), Some(1))
        .await?;
    let ra = UpdateChannelRequest {
        preview_id: a.preview_id,
        command_id: Uuid::now_v7(),
        expected_revision: saved.revision,
    };
    let rb = UpdateChannelRequest {
        preview_id: b.preview_id,
        command_id: Uuid::now_v7(),
        expected_revision: saved.revision,
    };
    let (a, b) = tokio::join!(
        actor.update_qualified(user, saved.id, ra.clone(), Some(1)),
        actor.update_qualified(user, saved.id, rb.clone(), Some(1))
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let winning = if a.is_ok() { ra } else { rb };
    let replay = actor
        .update_qualified(user, saved.id, winning, Some(1))
        .await?;
    assert_eq!(replay.revision, saved.revision + 1);
    assert_eq!(
        repo.session(user, saved.id)
            .await?
            .lineup
            .definition_revision,
        saved.revision
    );
    single.close().await;
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_expansion_ceiling_and_timeout_leave_no_preview_or_receipt(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let episode = media(&pool, true).await?;
    let series: Uuid = sqlx::query_scalar(
        "SELECT series_id FROM episode_references WHERE id=$1",
    )
    .bind(episode.as_uuid())
    .fetch_one(&pool)
    .await?;
    for number in 2_i32..=6 {
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,$3,999,$4)").bind(Uuid::now_v7()).bind(series).bind(number).bind(library().0).execute(&pool).await?;
    }
    // Each row invalidates the same series archive. Commit small batches
    // so PostgreSQL can prune old versions of that row during setup.
    // The preview below still expands all 100,001 episodes at once.
    for first in (2_i32..=100_001).step_by(1_000) {
        let inserted = sqlx::query(
            r#"WITH ids AS MATERIALIZED (
                SELECT uuidv7() mid, uuidv7() fid, n
                FROM generate_series($3::integer, $3::integer + 999) n
            ), files AS (
                INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size)
                SELECT fid,$1,mid,'episode','/fixture/'||fid::text,fid::text,10 FROM ids RETURNING id
            )
            INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id)
            SELECT mid,$2,s.id,fid,((n-1)/20000)+1,((n-1)%20000)+1,999
            FROM ids JOIN files ON files.id=ids.fid
            JOIN season_references s ON s.series_id=$2 AND s.season_number=((n-1)/20000)+1"#,
        )
        .bind(library().0)
        .bind(series)
        .bind(first)
        .execute(&pool)
        .await?;
        assert_eq!(inserted.rows_affected(), 1_000);
    }
    let source = collection_source(
        &pool,
        user,
        &[MediaID::Series(ferrex_model::SeriesID(series))],
    )
    .await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let started = std::time::Instant::now();
    let error = repo
        .collection_preview(user, collection_request(source, 1), Some(1))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("channel_source_too_large"),
        "{error}"
    );
    eprintln!(
        "H3B_MEASUREMENT expansion_candidates=100001 overflow_ms={}",
        started.elapsed().as_millis()
    );
    let mut lock = pool.begin().await?;
    sqlx::query("SELECT id FROM collection_definitions WHERE id=$1 FOR UPDATE")
        .bind(source.0)
        .fetch_one(&mut *lock)
        .await?;
    let started = std::time::Instant::now();
    let error = repo
        .collection_preview(user, collection_request(source, 1), Some(1))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("channel_source_timeout"),
        "{error}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(7));
    lock.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM channel_previews WHERE owner_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM channel_receipts WHERE owner_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM channels WHERE owner_id=$1"
        )
        .bind(user)
        .fetch_one(&pool)
        .await?,
        0
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn collection_media_revocation_allows_fenced_exit_without_disclosure(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::content_access::UpdateContentAccessRequest,
        database::{
            repositories::content_access::PostgresContentAccessRepository,
            repository_ports::content_access::ContentAccessRepository,
        },
    };
    let user = owner(&pool).await?;
    let item = media(&pool, false).await?;
    let source = collection_source(&pool, user, &[item]).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .collection_preview(user, collection_request(source, 1), Some(1))
        .await?;
    let saved = accept_collection(&repo, user, &preview).await?;
    let session = repo.session(user, saved.id).await?;
    let mode = repo.mode(user).await?;
    let device = Uuid::now_v7();
    let start = command(
        &mode.mode,
        &session,
        device,
        ChannelCommand::Start {
            channel_id: saved.id,
        },
    );
    let active = repo.command_qualified(user, start.clone(), Some(1)).await?;
    let session = active.session.as_ref().unwrap();
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(user).await?;
    access
        .update_policy(
            user,
            user,
            UpdateContentAccessRequest {
                expected_revision: corpus.policy_revision(),
                all_libraries: false,
                library_ids: vec![],
            },
        )
        .await?;
    assert!(repo.get_qualified(user, saved.id, Some(1)).await.is_err());
    assert!(repo.command_qualified(user, start, Some(1)).await.is_err());
    let exit = command(
        &active.mode,
        session,
        device,
        ChannelCommand::Exit { observation: None },
    );
    let mut stale = exit.clone();
    stale.expected_session_revision =
        stale.expected_session_revision.map(|v| v + 1);
    assert!(repo.command_qualified(user, stale, Some(1)).await.is_err());
    let persisted_mode: serde_json::Value = sqlx::query_scalar(
        "SELECT document FROM channel_modes WHERE owner_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        persisted_mode["active_channel_id"],
        serde_json::to_value(saved.id)?
    );
    let result = repo.command_qualified(user, exit.clone(), Some(1)).await?;
    assert!(result.mode.active_channel_id.is_none());
    assert!(result.session.is_none());
    assert!(result.directive.is_none());
    let replay = repo.command_qualified(user, exit, Some(1)).await?;
    assert_eq!(replay, result);
    let document: serde_json::Value =
        sqlx::query_scalar("SELECT document FROM channels WHERE id=$1")
            .bind(saved.id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        document["session"]["lineup"],
        serde_json::to_value(&session.lineup)?
    );
    assert!(document["session"]["ticket"].is_null());
    let watches: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_watch_progress WHERE user_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(watches, 0);
    assert!(
        repo.archive_qualified(
            user,
            saved.id,
            ArchiveChannelRequest {
                expected_revision: saved.revision,
                archived: true
            },
            Some(1)
        )
        .await?
        .archived
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn m2_finite_deliberate_restart_counts_new_lineup_but_retry_exit_and_resume_keep_viewing_identity(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        database::{
            repositories::{
                content_access::PostgresContentAccessRepository,
                watch_status::PostgresWatchStatusRepository,
            },
            repository_ports::{
                content_access::ContentAccessRepository,
                watch_status::IdentifiedWatchStatusRepository,
            },
        },
        domain::watch::GlobalWatchQuery,
    };
    let user = owner(&pool).await?;
    let item = media(&pool, true).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(user)
        .await?;
    let definition = create(&repo, user, vec![item]).await?;
    let device = Uuid::now_v7();
    let mut response = repo
        .command(
            user,
            command(
                &ChannelMode::default(),
                &repo.session(user, definition.id).await?,
                device,
                ChannelCommand::Start {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    let first_lineup = response.session.as_ref().unwrap().lineup.id;
    let first_ticket = response.directive.clone().unwrap();
    response = repo
        .command(
            user,
            command(
                &response.mode,
                response.session.as_ref().unwrap(),
                device,
                ChannelCommand::Checkpoint {
                    observation: observed(first_ticket.clone(), 575_000, 1),
                },
            ),
        )
        .await?;
    let count = watch
        .query_global_watch_authorized(
            &corpus,
            &GlobalWatchQuery {
                version: 2,
                media_ids: vec![item],
            },
        )
        .await?
        .items[0]
        .completion_count;
    assert_eq!(count, 1);
    response = repo
        .command(
            user,
            command(
                &response.mode,
                response.session.as_ref().unwrap(),
                device,
                ChannelCommand::Resume {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    let ticket = response.directive.clone().unwrap();
    response = repo
        .command(
            user,
            command(
                &response.mode,
                response.session.as_ref().unwrap(),
                device,
                ChannelCommand::Advance {
                    ticket: ticket.clone(),
                    reason: ChannelAdvanceReason::Eof,
                    observation: Some(observed(ticket, 600_000, 1)),
                },
            ),
        )
        .await?;
    assert_eq!(
        response.session.as_ref().unwrap().status,
        ChannelSessionStatus::Exhausted
    );
    let restart = command(
        &response.mode,
        response.session.as_ref().unwrap(),
        device,
        ChannelCommand::Start {
            channel_id: definition.id,
        },
    );
    response = repo.command(user, restart.clone()).await?;
    assert_ne!(response.session.as_ref().unwrap().lineup.id, first_lineup);
    assert_eq!(repo.command(user, restart.clone()).await?, response);
    let second_lineup = response.session.as_ref().unwrap().lineup.id;
    response = repo
        .command(
            user,
            command(
                &response.mode,
                response.session.as_ref().unwrap(),
                device,
                ChannelCommand::Exit { observation: None },
            ),
        )
        .await?;
    let session = repo.session(user, definition.id).await?;
    response = repo
        .command(
            user,
            command(
                &response.mode,
                &session,
                device,
                ChannelCommand::Resume {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    assert_eq!(response.session.as_ref().unwrap().lineup.id, second_lineup);
    let viewings:i64=sqlx::query_scalar("SELECT count(*) FROM watch_viewings WHERE owner_id=$1 AND finite_session_id IS NOT NULL").bind(user).fetch_one(&pool).await?;
    assert_eq!(viewings, 2);
    assert!(
        repo.command(user, restart).await.is_err(),
        "obsolete restart receipt cannot issue a fresh permit"
    );
    let ticket = response.directive.clone().unwrap();
    let _ = repo
        .command(
            user,
            command(
                &response.mode,
                response.session.as_ref().unwrap(),
                device,
                ChannelCommand::Advance {
                    ticket: ticket.clone(),
                    reason: ChannelAdvanceReason::Eof,
                    observation: Some(observed(ticket, 600_000, 1)),
                },
            ),
        )
        .await?;
    let count = watch
        .query_global_watch_authorized(
            &corpus,
            &GlobalWatchQuery {
                version: 2,
                media_ids: vec![item],
            },
        )
        .await?
        .items[0]
        .completion_count;
    assert_eq!(count, 2);
    Ok(())
}

#[cfg(unix)]
#[path = "fixtures/delayed_commit.rs"]
mod delayed_commit;

#[cfg(unix)]
async fn assert_commit_waits_for_reply(
    pool: &PgPool,
    proxy: &delayed_commit::CommitProxy,
    command: Uuid,
    mut task: tokio::task::JoinHandle<
        ferrex_core::error::Result<ChannelDefinition>,
    >,
) -> Result<ChannelDefinition> {
    use std::{sync::atomic::Ordering, time::Duration};
    tokio::time::timeout(Duration::from_secs(3), proxy.committed.notified())
        .await?;
    let receipt: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_receipts WHERE command_id=$1)",
    )
    .bind(command)
    .fetch_one(pool)
    .await?;
    assert!(
        receipt,
        "the actual database already committed before the reply is delayed"
    );
    tokio::time::sleep(Duration::from_millis(SOURCE_TIMEOUT_SECS * 1000 + 100))
        .await;
    let source_deadline_cancelled_commit = task.is_finished();
    proxy.release.notify_one();
    let outcome =
        tokio::time::timeout(Duration::from_secs(3), &mut task).await??;
    proxy.close().await;
    assert!(
        !source_deadline_cancelled_commit,
        "source work timeout must never reject an in-flight COMMIT"
    );
    assert_eq!(
        proxy.commits.load(Ordering::SeqCst),
        1,
        "must not replay a committed write"
    );
    Ok(outcome?)
}

#[cfg(unix)]
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn finite_save_and_update_keep_commit_outside_the_source_timeout(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let draft = ChannelPreviewRequest {
        title: "Delayed commit".into(),
        library_id: library(),
        additional_library_ids: vec![],
        source: ChannelSource::Manual {
            media_ids: vec![movie],
        },
        policy: Default::default(),
    };
    let preview = repo.preview(user, draft.clone()).await?;
    let save = SaveChannelRequest {
        preview_id: preview.preview_id,
        command_id: Uuid::now_v7(),
    };
    let proxy = delayed_commit::CommitProxy::start(
        &pool,
        delayed_commit::CommitReply::Hold,
    )
    .await?;
    let guarded = PostgresChannelRepository::new(proxy.pool.clone());
    let command = save.command_id;
    let task =
        tokio::spawn(
            async move { guarded.save_qualified(user, save, None).await },
        );
    let saved =
        assert_commit_waits_for_reply(&pool, &proxy, command, task).await?;
    let mut draft = draft;
    draft.title = "Updated after delayed commit".into();
    let preview = repo.preview(user, draft).await?;
    let update = UpdateChannelRequest {
        preview_id: preview.preview_id,
        command_id: Uuid::now_v7(),
        expected_revision: saved.revision,
    };
    let proxy = delayed_commit::CommitProxy::start(
        &pool,
        delayed_commit::CommitReply::Hold,
    )
    .await?;
    let guarded = PostgresChannelRepository::new(proxy.pool.clone());
    let command = update.command_id;
    let id = saved.id;
    let task = tokio::spawn(async move {
        guarded.update_qualified(user, id, update, None).await
    });
    let updated =
        assert_commit_waits_for_reply(&pool, &proxy, command, task).await?;
    assert_eq!(updated.revision, saved.revision + 1);
    assert_eq!(
        updated.preview.request.title,
        "Updated after delayed commit"
    );
    Ok(())
}

#[cfg(unix)]
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn finite_lost_commit_reply_remains_uncertain_and_same_id_reconciles(
    pool: PgPool,
) -> Result<()> {
    use std::{sync::atomic::Ordering, time::Duration};
    let user = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .preview(
            user,
            ChannelPreviewRequest {
                title: "Lost commit reply".into(),
                library_id: library(),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![movie],
                },
                policy: Default::default(),
            },
        )
        .await?;
    let save = SaveChannelRequest {
        preview_id: preview.preview_id,
        command_id: Uuid::now_v7(),
    };
    let proxy = delayed_commit::CommitProxy::start(
        &pool,
        delayed_commit::CommitReply::Drop,
    )
    .await?;
    let guarded = PostgresChannelRepository::new(proxy.pool.clone());
    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        guarded.save_qualified(user, save.clone(), None),
    )
    .await?;
    assert!(
        matches!(outcome, Err(ferrex_core::error::MediaError::Database(_))),
        "lost COMMIT cannot be reclassified as rejected: {outcome:?}"
    );
    assert_eq!(proxy.commits.load(Ordering::SeqCst), 1);
    proxy.close().await;
    let saved = repo.save_qualified(user, save.clone(), None).await?;
    assert_eq!(repo.save_qualified(user, save, None).await?, saved);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM channels WHERE owner_id=$1")
            .bind(user)
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        count, 1,
        "explicit same-ID retry returns the original result"
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn finite_item_navigation_versions_immutable_lineups_and_preserves_completed_viewings(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::application::channels::channel_lineup_hash;
    let user = owner(&pool).await?;
    let first_media = media(&pool, false).await?;
    let second_media = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let definition =
        create(&repo, user, vec![first_media, second_media]).await?;
    let device = Uuid::now_v7();
    let mut response = repo
        .command(
            user,
            command(
                &ChannelMode::default(),
                &repo.session(user, definition.id).await?,
                device,
                ChannelCommand::Start {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    let first_ticket = response.directive.clone().unwrap();
    let original_lineup = response.session.as_ref().unwrap().lineup.clone();
    let original_document: serde_json::Value = sqlx::query_scalar(
        "SELECT document FROM channel_lineups WHERE owner_id=$1 AND id=$2",
    )
    .bind(user)
    .bind(original_lineup.id)
    .fetch_one(&pool)
    .await?;
    response = repo
        .command(
            user,
            command(
                &response.mode,
                response.session.as_ref().unwrap(),
                device,
                ChannelCommand::Advance {
                    ticket: first_ticket.clone(),
                    reason: ChannelAdvanceReason::Eof,
                    observation: Some(observed(
                        first_ticket.clone(),
                        600_000,
                        1,
                    )),
                },
            ),
        )
        .await?;
    let original_second_ticket = response.directive.clone().unwrap();
    let original_viewing: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(v) FROM watch_viewings v WHERE owner_id=$1 AND finite_session_id=$2 AND finite_lineup_id=$3 AND finite_occurrence_id=$4")
        .bind(user).bind(first_ticket.session_id).bind(original_lineup.id)
        .bind(first_ticket.occurrence_id).fetch_one(&pool).await?;
    assert_eq!(original_viewing["completion_recorded"], true);
    assert_eq!(original_viewing["playback_closed"], true);

    // First return to the already completed title, then exercise Next -> Previous -> Next
    // through the real repository, immutable-lineup store and watch-ledger bindings.
    let mut documents = vec![(original_lineup.id, original_document)];
    for previous in [true, false, true, false] {
        let old_ticket = response.directive.clone().unwrap();
        let navigation = if previous {
            ChannelCommand::PreviousItem {
                ticket: old_ticket.clone(),
                observation: None,
            }
        } else {
            ChannelCommand::NextItem {
                ticket: old_ticket.clone(),
                observation: None,
            }
        };
        let request = command(
            &response.mode,
            response.session.as_ref().unwrap(),
            device,
            navigation,
        );
        let changed = repo.command(user, request.clone()).await?;
        assert_eq!(
            repo.command(user, request).await?,
            changed,
            "same command ID must not navigate again"
        );
        let current = changed.directive.as_ref().unwrap();
        let session = changed.session.as_ref().unwrap();
        assert_eq!(
            current.media_id,
            if previous { first_media } else { second_media }
        );
        assert_eq!(current.resume_position_ms, 0);
        assert_eq!(current.channel_id, definition.id);
        assert_eq!(current.session_id, first_ticket.session_id);
        assert_ne!(current.directive_id, old_ticket.directive_id);
        assert_ne!(current.occurrence_id, old_ticket.occurrence_id);
        assert!(documents.iter().all(|(id, _)| *id != session.lineup.id));
        assert_eq!(
            session.lineup.content_hash,
            channel_lineup_hash(&session.lineup.entries)?
        );
        let document: serde_json::Value = sqlx::query_scalar(
            "SELECT document FROM channel_lineups WHERE owner_id=$1 AND id=$2",
        )
        .bind(user)
        .bind(session.lineup.id)
        .fetch_one(&pool)
        .await?;
        assert_eq!(document, serde_json::to_value(&session.lineup)?);
        documents.push((session.lineup.id, document));
        // A predecessor ticket is observation authority for neither this fresh lineup
        // nor its replay viewing, even if the media title is the same.
        assert!(
            repo.command(
                user,
                command(
                    &changed.mode,
                    session,
                    device,
                    ChannelCommand::Checkpoint {
                        observation: observed(old_ticket, 30_000, 2)
                    },
                )
            )
            .await
            .is_err()
        );
        assert_eq!(repo.mode(user).await?.mode, changed.mode);
        response = changed;
    }
    for (id, original) in documents {
        let retained: serde_json::Value = sqlx::query_scalar(
            "SELECT document FROM channel_lineups WHERE owner_id=$1 AND id=$2",
        )
        .bind(user)
        .bind(id)
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            retained, original,
            "earlier immutable snapshots must retain exact contents"
        );
    }
    let retained_viewing: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(v) FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2")
        .bind(user).bind(original_viewing["viewing_id"].as_str().unwrap().parse::<Uuid>()?)
        .fetch_one(&pool).await?;
    assert_eq!(
        retained_viewing, original_viewing,
        "completed original viewing must never reopen or change"
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'")
        .bind(user).fetch_one(&pool).await?;
    assert_eq!(
        count, 1,
        "navigation and receipt reconciliation cannot manufacture completion"
    );
    let stale = command(
        &response.mode,
        response.session.as_ref().unwrap(),
        device,
        ChannelCommand::NextItem {
            ticket: original_second_ticket,
            observation: None,
        },
    );
    let reconciled = repo.command(user, stale).await?;
    assert_eq!(
        reconciled, response,
        "a consumed old ticket reconciles without a second advance"
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn finite_retained_resume_keeps_near_end_occurrence_viewing_and_pause_authority(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let first = media(&pool, false).await?;
    let second = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let definition = create(&repo, user, vec![first, second]).await?;
    let device = Uuid::now_v7();
    let started = repo
        .command(
            user,
            command(
                &ChannelMode::default(),
                &repo.session(user, definition.id).await?,
                device,
                ChannelCommand::Start {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    let original = started.directive.clone().unwrap();
    assert!(
        repo.command(
            user,
            command(
                &started.mode,
                started.session.as_ref().unwrap(),
                device,
                ChannelCommand::ResumeRetained {
                    ticket: original.clone()
                }
            )
        )
        .await
        .is_err()
    );
    let paused = repo
        .command(
            user,
            command(
                &started.mode,
                started.session.as_ref().unwrap(),
                device,
                ChannelCommand::Pause {
                    observation: observed(original.clone(), 590_000, 1),
                },
            ),
        )
        .await?;
    let original_lineup = paused.session.as_ref().unwrap().lineup.clone();
    let viewing: Uuid = sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_session_id=$2 AND finite_lineup_id=$3 AND finite_occurrence_id=$4")
        .bind(user).bind(original.session_id).bind(original_lineup.id).bind(original.occurrence_id)
        .fetch_one(&pool).await?;
    let request = command(
        &paused.mode,
        paused.session.as_ref().unwrap(),
        device,
        ChannelCommand::ResumeRetained {
            ticket: original.clone(),
        },
    );
    let resumed = repo.command(user, request.clone()).await?;
    let ticket = resumed.directive.clone().unwrap();
    assert_eq!(repo.command(user, request).await?, resumed);
    assert_eq!(ticket.session_id, original.session_id);
    assert_eq!(ticket.occurrence_id, original.occurrence_id);
    assert_eq!(ticket.media_id, first);
    assert_eq!(ticket.resume_position_ms, 590_000);
    assert_ne!(ticket.directive_id, original.directive_id);
    assert!(ticket.server_generation > original.server_generation);
    assert_eq!(resumed.session.as_ref().unwrap().cursor, 0);
    assert_eq!(resumed.session.as_ref().unwrap().lineup, original_lineup);
    let bound: (Uuid, bool, bool) = sqlx::query_as("SELECT delivery_id,completion_recorded,playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(user).bind(viewing).fetch_one(&pool).await?;
    assert_eq!(bound, (ticket.directive_id, true, false));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_viewings WHERE owner_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(count, 1);
    assert!(
        repo.command(
            user,
            command(
                &resumed.mode,
                resumed.session.as_ref().unwrap(),
                device,
                ChannelCommand::ResumeRetained { ticket: original }
            )
        )
        .await
        .is_err()
    );
    let paused_again = repo
        .command(
            user,
            command(
                &resumed.mode,
                resumed.session.as_ref().unwrap(),
                device,
                ChannelCommand::Pause {
                    observation: observed(ticket.clone(), 590_000, 1),
                },
            ),
        )
        .await?;
    let other_device = Uuid::now_v7();
    let taken = repo
        .command(
            user,
            command(
                &paused_again.mode,
                paused_again.session.as_ref().unwrap(),
                other_device,
                ChannelCommand::TakeOver {
                    channel_id: definition.id,
                },
            ),
        )
        .await?;
    assert!(
        repo.command(
            user,
            command(
                &taken.mode,
                taken.session.as_ref().unwrap(),
                device,
                ChannelCommand::ResumeRetained { ticket }
            )
        )
        .await
        .is_err()
    );
    assert_eq!(repo.mode(user).await?.mode, taken.mode);
    let completions: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'")
        .bind(user).fetch_one(&pool).await?;
    assert_eq!(completions, 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn published_channels_isolate_playback_and_revoke_access_including_replays(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::sharing::{SetVisibilityRequest, SharingVisibility::*},
        database::repositories::sharing::SharingRepository,
        domain::users::rbac::{UserPermissions, permissions::USERS_SHARE_WITH},
    };
    let author = owner(&pool).await?;
    let reader = owner(&pool).await?;
    let other = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let second = media(&pool, false).await?;
    let channels = PostgresChannelRepository::new(pool.clone());
    let sharing = |user_id| {
        SharingRepository::new(
            &pool,
            &UserPermissions {
                user_id,
                permissions: [(USERS_SHARE_WITH.to_string(), true)].into(),
                ..Default::default()
            },
        )
    };
    let set =
        |visibility, expected_revision, shared_user_ids| SetVisibilityRequest {
            record_listens: None,
            music_assistant: None,
            channel_progress: None,
            visibility,
            expected_revision,
            shared_user_ids,
        };
    let publication = sharing(author);
    let def = create(&channels, author, vec![movie, second]).await?;
    let id = def.id;
    let start = ChannelCommand::Start { channel_id: id };
    let playing = channels
        .command(
            author,
            command(
                &ChannelMode::default(),
                &channels.session(author, id).await?,
                Uuid::now_v7(),
                start.clone(),
            ),
        )
        .await?;
    let owner_session = playing.session.unwrap();
    assert!(owner_session.ticket.is_some());
    assert_eq!(publication.channel(id).await?.visibility, Private);
    assert!(sharing(reader).channel(id).await.is_err());
    assert!(channels.directory(reader).await?.entries.is_empty());
    let saved = publication
        .set_channel(id, set(Shared, 1, vec![reader]))
        .await?;
    assert_eq!(saved.revision, 2);
    assert!(
        publication
            .set_channel(id, set(Public, 1, vec![]))
            .await
            .is_err()
    );
    let access = sharing(reader).channel(id).await?;
    assert!(
        !access.is_owner
            && !access.can_share_with_users
            && access.shared_user_ids.is_empty()
    );
    assert!(
        sharing(reader)
            .set_channel(id, set(Public, 2, vec![]))
            .await
            .is_err()
    );
    assert!(channels.session(other, id).await.is_err());
    assert_eq!(channels.directory(reader).await?.entries[0].id, id);
    let clean = channels.session(reader, id).await?;
    assert_eq!(channels.session(reader, id).await?, clean);
    assert!(clean.ticket.is_none() && !clean.has_started);
    assert_eq!(clean.position_ms, 0);
    assert_ne!(clean.id, owner_session.id);
    assert_ne!(clean.lineup.id, owner_session.lineup.id);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM channels WHERE id=$1"
        )
        .bind(id)
        .fetch_one(&pool)
        .await?,
        1
    );
    let reader_device = Uuid::now_v7();
    let request =
        command(&ChannelMode::default(), &clean, reader_device, start);
    let watching = channels.command(reader, request.clone()).await?;
    assert_eq!(watching.mode.device_id, Some(reader_device));
    assert_ne!(watching.directive, playing.directive);
    assert_eq!(channels.session(author, id).await?, owner_session);
    assert_eq!(channels.mode(author).await?.mode, playing.mode);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(DISTINCT owner_id) FROM watch_viewings WHERE channel_id=$1").bind(id).fetch_one(&pool).await?,2);
    let mut revised = def.preview.request.clone();
    revised.title = "A new title".into();
    let edit = |preview_id| UpdateChannelRequest {
        preview_id,
        command_id: Uuid::now_v7(),
        expected_revision: 1,
    };
    let preview = channels.preview(reader, revised.clone()).await?;
    assert!(
        channels
            .update(reader, id, edit(preview.preview_id))
            .await
            .is_err()
    );
    assert!(
        channels
            .archive(
                reader,
                id,
                ArchiveChannelRequest {
                    expected_revision: 1,
                    archived: true
                }
            )
            .await
            .is_err()
    );
    let preview = channels.preview(author, revised).await?;
    channels
        .update(author, id, edit(preview.preview_id))
        .await?;
    assert_eq!(
        channels.get(reader, id).await?.preview.request.title,
        "A new title"
    );
    assert_eq!(
        channels.session(reader, id).await?,
        watching.session.unwrap()
    );
    publication
        .set_channel(id, set(Shared, 2, vec![other]))
        .await?;
    assert!(channels.get(reader, id).await.is_err());
    assert!(channels.session(reader, id).await.is_err());
    assert!(channels.command(reader, request).await.is_err());
    let mode = channels.mode(reader).await?;
    assert_eq!(mode.mode.active_channel_id, None);
    assert!(mode.mode.generation > watching.mode.generation);
    assert!(mode.sessions.is_empty());
    assert_eq!(channels.list(other).await?.len(), 1);
    publication.set_channel(id, set(Public, 3, vec![])).await?;
    let late = owner(&pool).await?;
    assert_eq!(channels.get(late, id).await?.id, id);
    assert!(channels.session(reader, id).await?.ticket.is_none());
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(late).execute(&pool).await?;
    assert!(channels.list(late).await?.is_empty());
    assert!(sharing(late).channel(id).await.is_err());
    publication.set_channel(id, set(Private, 4, vec![])).await?;
    assert!(channels.directory(other).await?.entries.is_empty());
    assert_eq!(channels.list(author).await?.len(), 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn group_position_and_individual_device_authority_do_not_leak_across_modes(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::sharing::{
            ChannelProgress, SetVisibilityRequest, SharingVisibility::*,
        },
        database::{
            repositories::{
                channels::SharedChannelChange::*,
                content_access::PostgresContentAccessRepository,
                sharing::SharingRepository,
            },
            repository_ports::content_access::ContentAccessRepository,
        },
        domain::users::rbac::{UserPermissions, permissions::USERS_SHARE_WITH},
    };
    let author = owner(&pool).await?;
    let guest = owner(&pool).await?;
    let stranger = owner(&pool).await?;
    let movie = media(&pool, false).await?;
    let second = media(&pool, false).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let id = create(&repo, author, vec![movie, second]).await?.id;
    let sharing = SharingRepository::new(
        &pool,
        &UserPermissions {
            user_id: author,
            permissions: [(USERS_SHARE_WITH.to_string(), true)].into(),
            ..Default::default()
        },
    );
    let set = |visibility, expected_revision, channel_progress| {
        SetVisibilityRequest {
            record_listens: None,
            music_assistant: None,
            channel_progress,
            visibility,
            expected_revision,
            shared_user_ids: if visibility == Shared {
                vec![guest]
            } else {
                vec![]
            },
        }
    };
    let source = PostgresContentAccessRepository::new(pool.clone());
    let host = source.resolve_corpus(author).await?;
    let reader = source.resolve_corpus(guest).await?;
    let other = source.resolve_corpus(stranger).await?;
    let device = Uuid::now_v7();
    let local = repo
        .command(
            author,
            command(
                &ChannelMode::default(),
                &repo.session(author, id).await?,
                device,
                ChannelCommand::Start { channel_id: id },
            ),
        )
        .await?;
    let saved = local.session.unwrap();
    assert!(
        repo.channel_programme_for(&host, device, id, &reader)
            .await?
            .is_none()
    );
    assert_eq!(
        repo.channel_programme_for(&host, device, id, &host)
            .await?
            .unwrap()
            .media_id,
        movie
    );
    assert_eq!(
        sharing
            .set_channel(id, set(Shared, 1, None))
            .await?
            .channel_progress,
        Some(ChannelProgress::Shared)
    );
    assert_eq!(
        repo.channel_progress_for(&reader, id).await?,
        ChannelProgress::Shared
    );
    assert!(
        repo.channel_programme_for(&host, device, id, &reader)
            .await?
            .is_none()
    );
    assert!(repo.plan_shared_channel(&other, id, Start).await.is_err());
    let first = repo.plan_shared_channel(&reader, id, Start).await?;
    let simultaneous = repo.plan_shared_channel(&host, id, Start).await?;
    let scene = first.current.as_ref().unwrap();
    assert_eq!(scene.media_id, movie);
    assert!(scene.record_history && !first.previous && first.next);
    assert!(repo.commit_shared_channel(&first).await?);
    assert!(!repo.commit_shared_channel(&simultaneous).await?);
    let metadata = repo.access_for(guest, &[id]).await?;
    let bookmark = metadata[&id].shared_bookmark.as_ref().unwrap();
    assert_eq!(bookmark.position_ms, 0);
    assert!(!bookmark.title.is_empty());
    assert!(repo.access_for(stranger, &[id]).await?.is_empty());
    assert_eq!(
        repo.plan_shared_channel(&host, id, Start).await?.current,
        first.current
    );
    let next = repo
        .plan_shared_channel(&host, id, Next(scene.occurrence_id))
        .await?;
    let duplicate = repo
        .plan_shared_channel(&reader, id, Next(scene.occurrence_id))
        .await?;
    assert!(repo.commit_shared_channel(&next).await?);
    assert!(!repo.commit_shared_channel(&duplicate).await?);
    assert!(
        repo.plan_shared_channel(&host, id, Current(scene.occurrence_id))
            .await
            .is_err()
    );
    let later = next.current.unwrap();
    assert_eq!(later.media_id, second);
    assert!(next.previous && !next.next);
    let previous = repo
        .plan_shared_channel(&reader, id, Previous(later.occurrence_id))
        .await?;
    assert_eq!(previous.current.as_ref().unwrap().media_id, movie);
    assert_ne!(
        previous.current.as_ref().unwrap().occurrence_id,
        scene.occurrence_id
    );
    assert_eq!(
        sharing
            .set_channel(id, set(Public, 2, Some(ChannelProgress::Individual)))
            .await?
            .channel_progress,
        Some(ChannelProgress::Individual)
    );
    assert!(!repo.commit_shared_channel(&previous).await?);
    assert!(
        repo.access_for(guest, &[id]).await?[&id]
            .shared_bookmark
            .is_none()
    );
    assert_eq!(repo.session(author, id).await?, saved);
    assert!(!repo.session(guest, id).await?.has_started);
    assert!(
        repo.channel_programme_for(&host, Uuid::now_v7(), id, &reader)
            .await?
            .is_none()
    );
    assert_eq!(
        repo.channel_programme_for(&host, device, id, &other)
            .await?
            .unwrap()
            .media_id,
        movie
    );
    assert_eq!(
        sharing
            .set_channel(id, set(Shared, 3, None))
            .await?
            .channel_progress,
        Some(ChannelProgress::Individual)
    );
    assert!(
        repo.channel_programme_for(&host, device, id, &other)
            .await?
            .is_none()
    );
    assert!(
        repo.channel_programme_for(&host, device, id, &reader)
            .await?
            .is_some()
    );
    sharing
        .set_channel(id, set(Shared, 4, Some(ChannelProgress::Shared)))
        .await?;
    assert_eq!(
        repo.plan_shared_channel(&reader, id, Start)
            .await?
            .current
            .unwrap(),
        later
    );
    sharing.set_channel(id, set(Private, 5, None)).await?;
    assert!(repo.plan_shared_channel(&reader, id, Start).await.is_err());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn idle_lineup_claim_requires_expired_player_and_serializes_competing_starts(
    pool: PgPool,
) -> Result<()> {
    let user = owner(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let id = create(&repo, user, vec![media(&pool, false).await?])
        .await?
        .id;
    let device = Uuid::now_v7();
    let start = repo
        .command(
            user,
            command(
                &ChannelMode::default(),
                &repo.session(user, id).await?,
                device,
                ChannelCommand::Start { channel_id: id },
            ),
        )
        .await?;
    assert!(
        repo.channel_presence(user).await?.is_some(),
        "reserve the opening player"
    );
    let old = start.directive.unwrap();
    let paused = repo
        .command(
            user,
            command(
                &start.mode,
                start.session.as_ref().unwrap(),
                device,
                ChannelCommand::Pause {
                    observation: observed(old.clone(), 87_000, 1),
                },
            ),
        )
        .await?;
    let claim = || {
        command(
            &paused.mode,
            paused.session.as_ref().unwrap(),
            Uuid::now_v7(),
            ChannelCommand::AcquireIdle { channel_id: id },
        )
    };
    let expire = async || -> Result<()> {
        sqlx::query("UPDATE channel_modes SET document=jsonb_set(document,'{renderer,until}','0') WHERE owner_id=$1")
            .bind(user).execute(&pool).await?;
        Ok(())
    };
    // An advisory reading of idle is invalidated by a returning paused player.
    expire().await?;
    assert!(repo.channel_presence(user).await?.is_none());
    assert!(
        !repo
            .channel_rendering(user, Uuid::now_v7(), id, old.directive_id)
            .await?
    );
    assert!(
        !repo
            .channel_rendering(user, device, id, Uuid::now_v7())
            .await?
    );
    assert!(
        !repo
            .channel_rendering(user, device, Uuid::now_v7(), old.directive_id)
            .await?
    );
    assert!(repo.channel_presence(user).await?.is_none());
    assert!(
        repo.channel_rendering(user, device, id, old.directive_id)
            .await?
    );
    assert!(repo.channel_presence(user).await?.is_some());
    assert!(repo.command(user, claim()).await.is_err());
    expire().await?;
    let a = claim();
    let b = claim();
    let (left, right) = tokio::join!(
        repo.command(user, a.clone()),
        repo.command(user, b.clone())
    );
    let (winner, request) = match (left, right) {
        (Ok(winner), Err(_)) => (winner, a),
        (Err(_), Ok(winner)) => (winner, b),
        replies => panic!("expected one active player, got {replies:?}"),
    };
    let active = winner.directive.as_ref().unwrap();
    assert_eq!(winner.mode.device_id, Some(request.device_id));
    assert_eq!(active.resume_position_ms, 87_000);
    assert_eq!(active.occurrence_id, old.occurrence_id);
    assert_eq!(winner.mode.generation, paused.mode.generation + 1);
    assert!(
        !repo
            .channel_rendering(user, device, id, old.directive_id)
            .await?
    );
    let replay = repo.command(user, request.clone()).await?;
    assert_eq!(replay.directive, winner.directive);
    assert_eq!(replay.mode, winner.mode);
    let reused = ChannelCommandRequest {
        command: ChannelCommand::TakeOver { channel_id: id },
        ..request
    };
    assert!(repo.command(user, reused).await.is_err());
    let closed = repo
        .command(
            user,
            command(
                &winner.mode,
                winner.session.as_ref().unwrap(),
                winner.mode.device_id.unwrap(),
                ChannelCommand::Exit { observation: None },
            ),
        )
        .await?;
    assert!(closed.mode.active_channel_id.is_none());
    assert!(repo.channel_presence(user).await?.is_none());
    assert!(
        !repo
            .channel_rendering(
                user,
                winner.mode.device_id.unwrap(),
                id,
                active.directive_id
            )
            .await?
    );
    Ok(())
}
