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
    assert_eq!(repo.command(user, eof.clone()).await?, advanced);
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
