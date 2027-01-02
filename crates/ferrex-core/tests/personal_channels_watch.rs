//! Disposable PostgreSQL proof of ordinary/independent separation, retained
//! viewing identity, atomic Skip/EOF receipts and compensating manual Undo.
use anyhow::Result;
use ferrex_core::{
    api::types::{channels::*, collections::CollectionId},
    database::{
        repositories::{
            channels::PostgresChannelRepository,
            content_access::PostgresContentAccessRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository,
            watch_status::{
                IdentifiedWatchStatusRepository, WatchStatusRepository,
            },
        },
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, SeriesID, VideoMediaType};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;
fn lib() -> LibraryId {
    LibraryId(Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap())
}
fn negotiation() -> ChannelNegotiation {
    ChannelNegotiation {
        personal_channels_version: Some(1),
        collection_source_version: Some(1),
    }
}
async fn user(pool: &PgPool) -> Result<(Uuid, AuthorizedCorpus)> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Personal channel fixture')").bind(id).bind(format!("personal-{id}")).execute(pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(id)
        .await?;
    Ok((id, corpus))
}
struct Series {
    media: MediaID,
    episodes: Vec<MediaID>,
}
async fn series(pool: &PgPool, count: u16) -> Result<Series> {
    let id = Uuid::now_v7();
    let season = Uuid::now_v7();
    let tmdb = (id.as_u128() % 1_000_000_000 + 1) as i64;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Personal series')").bind(id).bind(lib().0).bind(tmdb).execute(pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(season).bind(id).bind(tmdb).bind(lib().0).execute(pool).await?;
    let mut episodes = Vec::new();
    for number in 1..=count {
        let media = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'personal.mkv',100)").bind(file).bind(lib().0).bind(media).bind(format!("/fixture/personal/{media}.mkv")).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,$6)").bind(media).bind(id).bind(season).bind(file).bind(number as i16).bind(tmdb).execute(pool).await?;
        sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,runtime) VALUES($1,$2,$3,10)").bind(media).bind(tmdb*1000+number as i64).bind(format!("Episode {number}")).execute(pool).await?;
        episodes.push(MediaID::Episode(EpisodeID(media)));
    }
    Ok(Series {
        media: MediaID::Series(SeriesID(id)),
        episodes,
    })
}
async fn collection(
    pool: &PgPool,
    user: Uuid,
    series: MediaID,
) -> Result<CollectionId> {
    let id = CollectionId(Uuid::now_v7());
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility) VALUES($1,$2,'Personal fixture','user',$3,'manual','manual','private')").bind(id.0).bind(id.stable_key()).bind(user).execute(pool).await?;
    sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,'series',$3,100)").bind(id.0).bind(format!("series:{}",series.as_uuid())).bind(series.as_uuid()).execute(pool).await?;
    Ok(id)
}
fn entry(
    source: PersonalChannelSource,
    policy: ChannelProgressPolicy,
    start: Option<IndependentStart>,
) -> SourceEntry {
    SourceEntry {
        source_id: Uuid::now_v7(),
        source,
        collection_processing: CollectionProcessing::AfterEpisode,
        progress_policy: policy,
        independent_start: start,
        caught_up: CaughtUpBehavior::Wait,
    }
}
fn standalone(
    series: MediaID,
    policy: ChannelProgressPolicy,
    start: Option<IndependentStart>,
) -> SourceEntry {
    entry(
        PersonalChannelSource::Series { media_id: series },
        policy,
        start,
    )
}
async fn create(
    repo: &PostgresChannelRepository,
    user: Uuid,
    sources: Vec<SourceEntry>,
    length: TurnLength,
) -> Result<PersonalChannelDefinitionV2> {
    let preview = repo
        .personal_preview(
            user,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Personal fixture".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: length,
                    sources,
                },
            },
            negotiation(),
        )
        .await?;
    Ok(repo
        .save_personal(
            user,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?)
}
async fn cmd(
    repo: &PostgresChannelRepository,
    user: Uuid,
    device: Uuid,
    def: &PersonalChannelDefinitionV2,
    command: PersonalChannelCommand,
) -> Result<PersonalChannelCommandResponse> {
    let mode = repo.mode_negotiated(user, negotiation()).await?.mode;
    let session = repo.personal_session(user, def.id, negotiation()).await?;
    Ok(repo
        .personal_command(
            user,
            PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                expected_mode_revision: mode.revision,
                expected_session_revision: Some(session.revision),
                expected_definition_revision: Some(def.revision),
                device_id: device,
                command,
            },
            negotiation(),
        )
        .await?)
}
fn observation(
    ticket: PersonalChannelPlaybackTicket,
    position: u64,
    seq: u64,
) -> PersonalChannelPlaybackObservation {
    PersonalChannelPlaybackObservation {
        ticket,
        local_engine_generation: 1,
        event_sequence: seq,
        position_ms: position,
        duration_ms: Some(600_000),
    }
}
async fn ordinary(pool: &PgPool, user: Uuid) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('progress',(SELECT jsonb_agg(to_jsonb(p) ORDER BY media_uuid) FROM user_watch_progress p WHERE user_id=$1),'completed',(SELECT jsonb_agg(to_jsonb(c) ORDER BY media_uuid) FROM user_completed_media c WHERE user_id=$1),'episode',(SELECT jsonb_agg(to_jsonb(e) ORDER BY tmdb_series_id,season_number,episode_number) FROM user_episode_state e WHERE user_id=$1),'mutations',(SELECT jsonb_agg(to_jsonb(m) ORDER BY canonical_media_key) FROM watch_ordinary_mutations m WHERE owner_id=$1))").bind(user).fetch_one(pool).await?)
}
async fn partial(
    watch: &PostgresWatchStatusRepository,
    corpus: &AuthorizedCorpus,
    media: MediaID,
    position: f32,
) -> Result<()> {
    watch
        .update_watch_progress_authorized(
            corpus,
            &WatchProgressInput {
                media_id: *media.as_uuid(),
                media_type: Some(VideoMediaType::Episode),
                position,
                duration: 600.,
                last_media_uuid: None,
                validation: WatchProgressValidation::JsonBounds,
            },
        )
        .await?;
    Ok(())
}
async fn global(
    watch: &PostgresWatchStatusRepository,
    corpus: &AuthorizedCorpus,
    media: MediaID,
) -> Result<GlobalWatchItem> {
    Ok(watch
        .query_global_watch_authorized(
            corpus,
            &GlobalWatchQuery {
                version: 2,
                media_ids: vec![media],
            },
        )
        .await?
        .items
        .remove(0))
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn independent_overlap_retains_holes_resume_count_identity_and_ordinary_projection(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 4).await?;
    let collection = collection(&pool, user, show.media).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    for index in [0, 2] {
        watch
            .mark_media_watched(
                user,
                *show.episodes[index].as_uuid(),
                VideoMediaType::Episode,
                None,
            )
            .await?;
    }
    partial(&watch, &corpus, show.episodes[1], 180.).await?;
    let before = ordinary(&pool, user).await?;
    let sources = vec![
        entry(
            PersonalChannelSource::Collection {
                collection_id: collection,
            },
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::FromOrdinary),
        ),
        standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        ),
    ];
    let def = create(&repo, user, sources, TurnLength::OneItem).await?;
    let cursor_count:i64=sqlx::query_scalar("SELECT count(*) FROM channel_shared_cursors WHERE owner_id=$1 AND channel_id=$2").bind(user).bind(def.id).fetch_one(&pool).await?;
    assert_eq!(cursor_count, 1);
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let ticket = started.directive.unwrap();
    assert_eq!(ticket.ticket.media_id, show.episodes[1]);
    assert_eq!(ticket.ticket.resume_position_ms, 180_000);
    let heartbeat = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Checkpoint {
            observation: observation(ticket.clone(), 575_000, 1),
        },
    )
    .await?;
    assert!(heartbeat.directive.is_none());
    assert_eq!(heartbeat.session.as_ref().unwrap().item_index, 0);
    assert_eq!(
        heartbeat
            .session
            .as_ref()
            .unwrap()
            .ticket
            .as_ref()
            .unwrap()
            .viewing_binding
            .viewing_id,
        ticket.viewing_binding.viewing_id
    );
    assert_eq!(
        global(&watch, &corpus, show.episodes[1])
            .await?
            .completion_count,
        1
    );
    assert_eq!(ordinary(&pool, user).await?, before);
    let retried = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::RetryCurrent {
            ticket: ticket.clone(),
        },
    )
    .await?;
    let retry = retried.directive.unwrap();
    assert_eq!(
        retry.viewing_binding.viewing_id,
        ticket.viewing_binding.viewing_id
    );
    let finished = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: retry.clone(),
            observation: observation(retry, 600_000, 1),
            reason: PersonalCompletionReason::Eof,
        },
    )
    .await?;
    assert_eq!(
        finished.directive.unwrap().ticket.media_id,
        show.episodes[3]
    );
    assert_eq!(
        global(&watch, &corpus, show.episodes[1])
            .await?
            .completion_count,
        1
    );
    assert_eq!(ordinary(&pool, user).await?, before);
    let old = watch.get_user_watch_state_authorized(&corpus).await?;
    let p = old.get_watch_progress(show.episodes[1].as_uuid()).unwrap();
    assert!(!p.is_completed());
    assert_eq!(
        old.get_by_media_id(show.episodes[1].as_uuid())
            .unwrap()
            .position,
        180.
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn skip_at_threshold_is_one_noncompleting_transaction_and_resume_keeps_position(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let a = series(&pool, 2).await?;
    let b = series(&pool, 1).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    partial(&watch, &corpus, a.episodes[0], 60.).await?;
    let before = ordinary(&pool, user).await?;
    let def = create(
        &repo,
        user,
        vec![
            standalone(a.media, ChannelProgressPolicy::Ordinary, None),
            standalone(b.media, ChannelProgressPolicy::Ordinary, None),
        ],
        TurnLength::OneItem,
    )
    .await?;
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let ticket = started.directive.unwrap();
    let mode = repo.mode_negotiated(user, negotiation()).await?.mode;
    let session = repo.personal_session(user, def.id, negotiation()).await?;
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: Some(def.revision),
        device_id: device,
        command: PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: Some(observation(ticket.clone(), 590_000, 1)),
        },
    };
    let skipped = repo
        .personal_command(user, request.clone(), negotiation())
        .await?;
    let b_ticket = skipped.directive.unwrap();
    assert_eq!(b_ticket.ticket.media_id, b.episodes[0]);
    assert_eq!(ordinary(&pool, user).await?, before);
    assert_eq!(
        global(&watch, &corpus, a.episodes[0])
            .await?
            .completion_count,
        0
    );
    let replay = repo
        .personal_command(user, request.clone(), negotiation())
        .await?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive.unwrap(), b_ticket);
    let mut mismatched = request.clone();
    mismatched.command = PersonalChannelCommand::Exit { observation: None };
    assert!(
        repo.personal_command(user, mismatched, negotiation())
            .await
            .is_err()
    );
    let returned = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::SkipTurn {
            ticket: b_ticket,
            observation: None,
        },
    )
    .await?
    .directive
    .unwrap();
    assert_eq!(returned.ticket.media_id, a.episodes[0]);
    assert_eq!(returned.ticket.resume_position_ms, 590_000);
    assert_eq!(
        returned.viewing_binding.viewing_id,
        ticket.viewing_binding.viewing_id
    );
    assert!(
        cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Checkpoint {
                observation: observation(ticket, 599_000, 2)
            }
        )
        .await
        .is_err()
    );
    assert_eq!(
        global(&watch, &corpus, a.episodes[0])
            .await?
            .completion_count,
        0
    );
    assert_eq!(ordinary(&pool, user).await?, before);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn manual_undo_compensates_only_its_contribution_and_protects_later_ordinary_mutation(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 2).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let media = show.episodes[0];
    partial(&watch, &corpus, media, 120.).await?;
    let before = ordinary(&pool, user).await?;
    let a = watch
        .apply_watch_command_authorized(
            &corpus,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::MarkWatched {
                    media_id: media,
                    expected_revision: 0,
                },
            },
        )
        .await?;
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let ticket = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?
    .directive
    .unwrap();
    cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            observation: observation(ticket, 600_000, 1),
            reason: PersonalCompletionReason::Eof,
        },
    )
    .await?;
    assert_eq!(global(&watch, &corpus, media).await?.completion_count, 2);
    let undo = watch
        .apply_watch_command_authorized(
            &corpus,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::Undo {
                    action_id: a.action_id,
                },
            },
        )
        .await?;
    assert_eq!(undo.count_delta, -1);
    let state = global(&watch, &corpus, media).await?;
    assert!(state.is_watched);
    assert_eq!(state.completion_count, 1);
    let old = watch
        .get_user_watch_state_authorized(&corpus)
        .await?
        .get_watch_progress(media.as_uuid())
        .unwrap();
    assert_eq!(old.as_percentage(), 0.2);
    assert!(!old.is_completed());
    let current = global(&watch, &corpus, media).await?;
    let a2 = watch
        .apply_watch_command_authorized(
            &corpus,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::MarkWatched {
                    media_id: media,
                    expected_revision: current.revision,
                },
            },
        )
        .await?;
    partial(&watch, &corpus, media, 240.).await?;
    let c = ordinary(&pool, user).await?;
    watch
        .apply_watch_command_authorized(
            &corpus,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::Undo {
                    action_id: a2.action_id,
                },
            },
        )
        .await?;
    assert_eq!(ordinary(&pool, user).await?, c);
    assert_eq!(global(&watch, &corpus, media).await?.completion_count, 1);
    assert_ne!(before, c);
    let current = global(&watch, &corpus, media).await?;
    let unwatched = watch
        .apply_watch_command_authorized(
            &corpus,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::MarkUnwatched {
                    media_id: media,
                    expected_revision: current.revision,
                },
            },
        )
        .await?;
    assert!(!global(&watch, &corpus, media).await?.is_watched);
    assert_eq!(global(&watch, &corpus, media).await?.completion_count, 1);
    watch
        .apply_watch_command_authorized(
            &corpus,
            &WatchCommandRequest {
                version: 1,
                command_id: Uuid::now_v7(),
                command: WatchCommand::Undo {
                    action_id: unwatched.action_id,
                },
            },
        )
        .await?;
    assert!(global(&watch, &corpus, media).await?.is_watched);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn ordinary_stop_recovery_replay_and_distinct_devices_have_exact_viewing_counts(
    pool: PgPool,
) -> Result<()> {
    let (_user, corpus) = user(&pool).await?;
    let show = series(&pool, 1).await?;
    let media = show.episodes[0];
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let a = Uuid::now_v7();
    let b = Uuid::now_v7();
    let begin = |intent, resume| BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id: media,
        intent,
        resume_viewing_id: resume,
    };
    let binding = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            a,
            &begin(OrdinaryViewingStartIntent::Resume, None),
        )
        .await?;
    let recovered = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            a,
            &begin(OrdinaryViewingStartIntent::Resume, None),
        )
        .await?;
    assert_eq!(binding.viewing_id, recovered.viewing_id);
    let other = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            b,
            &begin(OrdinaryViewingStartIntent::Resume, None),
        )
        .await?;
    assert_ne!(other.viewing_id, recovered.viewing_id);
    let obs = |binding: OrdinaryViewingBinding,
               terminal,
               position,
               duration| OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        expected_viewing_revision: binding.revision,
        binding,
        local_engine_generation: 1,
        event_sequence: 1,
        position_ms: position,
        duration_ms: duration,
        terminal,
    };
    let stopped = obs(
        recovered.clone(),
        OrdinaryViewingTerminal::Stop,
        575_000,
        Some(600_000),
    );
    let first = watch
        .observe_ordinary_viewing_authorized(
            &corpus,
            a,
            recovered.viewing_id,
            &stopped,
        )
        .await?;
    assert!(first.completion_applied && first.playback_closed);
    let duplicate = watch
        .observe_ordinary_viewing_authorized(
            &corpus,
            a,
            recovered.viewing_id,
            &stopped,
        )
        .await?;
    assert_eq!(first, duplicate);
    let replay = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            a,
            &begin(OrdinaryViewingStartIntent::ReplayFromBeginning, None),
        )
        .await?;
    assert_ne!(replay.viewing_id, recovered.viewing_id);
    watch
        .observe_ordinary_viewing_authorized(
            &corpus,
            a,
            replay.viewing_id,
            &obs(
                replay.clone(),
                OrdinaryViewingTerminal::Stop,
                575_000,
                Some(600_000),
            ),
        )
        .await?;
    watch
        .observe_ordinary_viewing_authorized(
            &corpus,
            b,
            other.viewing_id,
            &obs(other.clone(), OrdinaryViewingTerminal::Eof, 0, None),
        )
        .await?;
    assert_eq!(global(&watch, &corpus, media).await?.completion_count, 3);
    let unknown = watch
        .begin_ordinary_viewing_authorized(
            &corpus,
            a,
            &begin(OrdinaryViewingStartIntent::Resume, None),
        )
        .await?;
    let stopped = watch
        .observe_ordinary_viewing_authorized(
            &corpus,
            a,
            unknown.viewing_id,
            &obs(unknown.clone(), OrdinaryViewingTerminal::Stop, 100, None),
        )
        .await?;
    assert!(!stopped.completion_applied);
    assert!(stopped.playback_closed);
    assert_eq!(global(&watch, &corpus, media).await?.completion_count, 3);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn observation_count_advance_and_receipt_roll_back_together(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 2).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let ticket = started.directive.unwrap();
    let session = started.session.unwrap();
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: started.mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: Some(def.revision),
        device_id: device,
        command: PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            observation: observation(ticket.clone(), 600_000, 1),
            reason: PersonalCompletionReason::Eof,
        },
    };
    sqlx::raw_sql("CREATE FUNCTION fail_personal_receipt() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture receipt failure'; END $$; CREATE TRIGGER fail_personal_receipt BEFORE INSERT ON channel_receipts FOR EACH ROW EXECUTE FUNCTION fail_personal_receipt();").execute(&pool).await?;
    assert!(
        repo.personal_command(user, request.clone(), negotiation())
            .await
            .is_err()
    );
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        0
    );
    assert_eq!(
        repo.personal_session(user, def.id, negotiation())
            .await?
            .ticket,
        Some(ticket)
    );
    sqlx::query("DROP TRIGGER fail_personal_receipt ON channel_receipts")
        .execute(&pool)
        .await?;
    let accepted = repo.personal_command(user, request, negotiation()).await?;
    assert_eq!(
        accepted.directive.unwrap().ticket.media_id,
        show.episodes[1]
    );
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        1
    );
    Ok(())
}

async fn edit(
    repo: &PostgresChannelRepository,
    user: Uuid,
    def: &PersonalChannelDefinitionV2,
    draft: PersonalChannelDraft,
) -> Result<PersonalChannelDefinitionV2> {
    let preview = repo
        .personal_preview(
            user,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(def.revision),
                draft,
            },
            negotiation(),
        )
        .await?;
    Ok(repo
        .update_personal(
            user,
            def.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: def.revision,
            },
            negotiation(),
        )
        .await?)
}
async fn channel_state(pool: &PgPool, user: Uuid) -> Result<Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('channels',(SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM channels t WHERE owner_id=$1),'modes',(SELECT jsonb_agg(to_jsonb(t)) FROM channel_modes t WHERE owner_id=$1),'turns',(SELECT jsonb_agg(to_jsonb(t) ORDER BY turn_id) FROM channel_turns t WHERE owner_id=$1),'viewings',(SELECT jsonb_agg(to_jsonb(t) ORDER BY viewing_id) FROM watch_viewings t WHERE owner_id=$1),'cursors',(SELECT jsonb_agg(to_jsonb(t) ORDER BY cursor_id) FROM channel_shared_cursors t WHERE owner_id=$1),'progress',(SELECT jsonb_agg(to_jsonb(t) ORDER BY cursor_id,cycle,canonical_media_key) FROM channel_item_progress t WHERE owner_id=$1),'sources',(SELECT jsonb_agg(to_jsonb(t) ORDER BY source_id) FROM channel_source_states t WHERE owner_id=$1),'execution',(SELECT jsonb_agg(to_jsonb(t) ORDER BY turn_id,item_index) FROM channel_turn_item_states t WHERE owner_id=$1),'receipts',(SELECT jsonb_agg(to_jsonb(t) ORDER BY command_id) FROM channel_receipts t WHERE owner_id=$1))").bind(user).fetch_one(pool).await?)
}
fn draft(def: &PersonalChannelDefinitionV2) -> PersonalChannelDraft {
    PersonalChannelDraft {
        title: def.title.clone(),
        source_order: def.source_order,
        turn_length: def.turn_length,
        sources: def.sources.clone(),
    }
}
fn forecast_query(limit: u16) -> ChannelForecastQuery {
    ChannelForecastQuery {
        personal_channels_version: Some(1),
        collection_source_version: Some(1),
        limit: Some(limit),
    }
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn forecast_is_read_only_and_active_whole_turn_survives_edits_and_ordinary_changes(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let show = series(&pool, 6).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Ordinary,
            None,
        )],
        TurnLength::EpisodeCount { episodes: 2 },
    )
    .await?;
    let first = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let turn = first
        .session
        .as_ref()
        .unwrap()
        .current_turn
        .clone()
        .unwrap();
    let before = channel_state(&pool, user).await?;
    let preview = repo
        .personal_forecast(user, def.id, forecast_query(3))
        .await?;
    let again = repo
        .personal_forecast(user, def.id, forecast_query(3))
        .await?;
    assert_eq!(preview.forecast_revision, again.forecast_revision);
    assert_eq!(
        preview
            .turns
            .iter()
            .flat_map(|t| &t.items)
            .map(|i| i.media_id)
            .collect::<Vec<_>>(),
        show.episodes[2..5]
    );
    assert_eq!(channel_state(&pool, user).await?, before);
    let mut changed = draft(&def);
    changed.turn_length = TurnLength::OneItem;
    let def = edit(&repo, user, &def, changed).await?;
    watch
        .mark_media_watched(
            user,
            *show.episodes[1].as_uuid(),
            VideoMediaType::Episode,
            None,
        )
        .await?;
    let ticket = first.directive.unwrap();
    let second = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            reason: PersonalCompletionReason::Eof,
            observation: observation(ticket, 600_000, 1),
        },
    )
    .await?;
    assert_eq!(
        second.directive.as_ref().unwrap().ticket.media_id,
        show.episodes[1]
    );
    assert_eq!(
        second
            .session
            .as_ref()
            .unwrap()
            .current_turn
            .as_ref()
            .unwrap(),
        &turn
    );
    let ticket = second.directive.unwrap();
    let next = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            reason: PersonalCompletionReason::Eof,
            observation: observation(ticket, 600_000, 1),
        },
    )
    .await?;
    assert_eq!(next.directive.unwrap().ticket.media_id, show.episodes[2]);
    assert_eq!(next.session.unwrap().current_turn.unwrap().items.len(), 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn suspended_overlap_adopts_newer_shared_partial_and_forecast_uses_immutable_visit(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let show = series(&pool, 4).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![
            standalone(
                show.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
            standalone(
                show.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
        ],
        TurnLength::EpisodeCount { episodes: 2 },
    )
    .await?;
    let first = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let turn = first
        .session
        .as_ref()
        .unwrap()
        .current_turn
        .clone()
        .unwrap();
    let ticket = first.directive.unwrap();
    let second = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: Some(observation(ticket, 20_000, 1)),
        },
    )
    .await?;
    let ticket = second.directive.unwrap();
    let third = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: Some(observation(ticket, 50_000, 1)),
        },
    )
    .await?;
    assert_eq!(
        third.directive.as_ref().unwrap().ticket.resume_position_ms,
        50_000
    );
    assert_eq!(
        third
            .session
            .as_ref()
            .unwrap()
            .current_turn
            .as_ref()
            .unwrap(),
        &turn
    );
    let mut changed = draft(&def);
    changed.turn_length = TurnLength::OneItem;
    let def = edit(&repo, user, &def, changed).await?;
    let forecast = repo
        .personal_forecast(user, def.id, forecast_query(4))
        .await?;
    assert_eq!(forecast.turns[0].items[0].media_id, show.episodes[2]);
    // Both suspended E1/E2 occurrences are superseded after the active turn,
    // then the next newly committed visit uses the edited one-item setting.
    assert_eq!(forecast.turns[0].items.len(), 1);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn valid_eof_survives_next_turn_database_failure_as_needs_attention_without_a_directive(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 2).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let first = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    sqlx::raw_sql("CREATE FUNCTION fail_next_turn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture next resolution failure'; END $$; CREATE TRIGGER fail_next_turn BEFORE INSERT ON channel_turns FOR EACH ROW EXECUTE FUNCTION fail_next_turn();").execute(&pool).await?;
    let ticket = first.directive.unwrap();
    let response = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            reason: PersonalCompletionReason::Eof,
            observation: observation(ticket, 600_000, 1),
        },
    )
    .await?;
    assert!(response.directive.is_none());
    let session = response.session.unwrap();
    assert_eq!(session.status, PersonalSessionStatus::NeedsAttention);
    assert!(
        session
            .future
            .notices
            .iter()
            .any(|notice| notice.code == "channel_next_selection_failed")
    );
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        1
    );
    let completed:i64 = sqlx::query_scalar("SELECT count(*) FROM channel_turn_item_states WHERE owner_id=$1 AND state='completed'").bind(user).fetch_one(&pool).await?;
    assert_eq!(completed, 1);
    sqlx::query("DROP TRIGGER fail_next_turn ON channel_turns")
        .execute(&pool)
        .await?;
    let resumed = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    assert_eq!(resumed.directive.unwrap().ticket.media_id, show.episodes[1]);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn follow_uses_designated_channel_preserves_settings_and_removal_and_archive_clear_membership(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let a = series(&pool, 2).await?;
    let b = series(&pool, 2).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let authored = create(
        &repo,
        user,
        vec![standalone(a.media, ChannelProgressPolicy::Ordinary, None)],
        TurnLength::OneItem,
    )
    .await?;
    assert!(
        repo.following(user, negotiation())
            .await?
            .members
            .is_empty()
    );
    let followed = repo
        .follow_series(
            user,
            FollowChannelRequest {
                command_id: Uuid::now_v7(),
                media_id: a.media,
            },
            negotiation(),
        )
        .await?;
    assert_ne!(authored.id, followed.channel.id);
    assert_eq!(followed.channel.source_order, SourceOrder::ShuffledRounds);
    assert_eq!(
        followed.channel.follow_role,
        Some(ChannelFollowRole::NormalPersonal)
    );
    let mut changed = draft(&followed.channel);
    changed.source_order = SourceOrder::Ordered;
    changed.turn_length = TurnLength::EpisodeCount { episodes: 2 };
    let configured = edit(&repo, user, &followed.channel, changed).await?;
    let added = repo
        .follow_series(
            user,
            FollowChannelRequest {
                command_id: Uuid::now_v7(),
                media_id: b.media,
            },
            negotiation(),
        )
        .await?;
    assert_eq!(added.channel.id, configured.id);
    assert_eq!(added.channel.source_order, SourceOrder::Ordered);
    assert_eq!(added.channel.turn_length, configured.turn_length);
    assert_eq!(repo.following(user, negotiation()).await?.members.len(), 2);
    let mut removed = draft(&added.channel);
    removed
        .sources
        .retain(|s| s.source_id != followed.source_id);
    let removed = edit(&repo, user, &added.channel, removed).await?;
    let members = repo.following(user, negotiation()).await?.members;
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].canonical_series_key, added.canonical_series_key);
    repo.archive_personal(
        user,
        removed.id,
        ArchiveChannelRequest {
            expected_revision: removed.revision,
            archived: true,
        },
        negotiation(),
    )
    .await?;
    assert!(
        repo.following(user, negotiation())
            .await?
            .members
            .is_empty()
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn independent_repeat_creates_a_new_viewing_only_after_eof_and_legacy_writes_never_invent_rewatches(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 1).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let mut source = standalone(
        show.media,
        ChannelProgressPolicy::Independent,
        Some(IndependentStart::Beginning),
    );
    source.caught_up = CaughtUpBehavior::Repeat;
    let def = create(&repo, user, vec![source], TurnLength::OneItem).await?;
    let start = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let ticket = start.directive.unwrap();
    let heartbeat = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Checkpoint {
            observation: observation(ticket.clone(), 575_000, 1),
        },
    )
    .await?;
    assert_eq!(
        heartbeat.session.unwrap().current_turn.unwrap().items[0].cursor_cycle,
        Some(0)
    );
    let repeated = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            reason: PersonalCompletionReason::Eof,
            observation: observation(ticket.clone(), 600_000, 2),
        },
    )
    .await?;
    let second = repeated.directive.unwrap();
    assert_eq!(second.viewing_binding.cursor_cycle, Some(1));
    assert_ne!(
        second.viewing_binding.viewing_id,
        ticket.viewing_binding.viewing_id
    );
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        1
    );
    let _ = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: second.clone(),
            reason: PersonalCompletionReason::Eof,
            observation: observation(second, 600_000, 1),
        },
    )
    .await?;
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        2
    );
    watch
        .mark_media_unwatched(
            user,
            *show.episodes[0].as_uuid(),
            VideoMediaType::Episode,
        )
        .await?;
    assert!(!global(&watch, &corpus, show.episodes[0]).await?.is_watched);
    for _ in 0..2 {
        watch
            .mark_media_watched(
                user,
                *show.episodes[0].as_uuid(),
                VideoMediaType::Episode,
                None,
            )
            .await?;
    }
    let global = global(&watch, &corpus, show.episodes[0]).await?;
    assert!(global.is_watched);
    assert_eq!(global.completion_count, 2);
    Ok(())
}

async fn append_episode(
    pool: &PgPool,
    show: &Series,
    number: i16,
) -> Result<MediaID> {
    let (id,season,tmdb):(Uuid,Uuid,i64) = sqlx::query_as("SELECT s.id,se.id,s.tmdb_id FROM series s JOIN season_references se ON se.series_id=s.id AND se.season_number=1 WHERE s.id=$1").bind(show.media.as_uuid()).fetch_one(pool).await?;
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'arrival.mkv',100)").bind(file).bind(lib().0).bind(media).bind(format!("/fixture/new/{media}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,$6)").bind(media).bind(id).bind(season).bind(file).bind(number).bind(tmdb).execute(pool).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,runtime) VALUES($1,$2,'New arrival',10)").bind(media).bind(tmdb*1000+number as i64).execute(pool).await?;
    Ok(MediaID::Episode(EpisodeID(media)))
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn m2_waiting_channel_discovers_new_arrivals_without_resetting_cursor_or_replaying_completed_items(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 1).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let ticket = started.directive.unwrap();
    let cursor = ticket.viewing_binding.cursor_id;
    let done = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            reason: PersonalCompletionReason::Eof,
            observation: observation(ticket, 600_000, 1),
        },
    )
    .await?;
    assert!(done.directive.is_none());
    assert_eq!(done.session.unwrap().status, PersonalSessionStatus::Waiting);
    let before = channel_state(&pool, user).await?;
    assert!(
        repo.personal_forecast(user, def.id, forecast_query(50))
            .await?
            .turns
            .is_empty()
    );
    assert_eq!(channel_state(&pool, user).await?, before);
    let next = append_episode(&pool, &show, 2).await?;
    let forecast = repo
        .personal_forecast(user, def.id, forecast_query(50))
        .await?;
    assert_eq!(forecast.turns[0].items[0].media_id, next);
    assert_eq!(channel_state(&pool, user).await?, before);
    let resumed = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let ticket = resumed.directive.unwrap();
    assert_eq!(ticket.ticket.media_id, next);
    assert_eq!(ticket.viewing_binding.cursor_id, cursor);
    assert_eq!(ticket.viewing_binding.cursor_cycle, Some(0));
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        1
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn m2_revoked_current_observation_rolls_back_but_exit_releases_without_disclosing_committed_metadata(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let show = series(&pool, 2).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    assert!(
        repo.mode(user)
            .await
            .unwrap_err()
            .to_string()
            .contains("channel_personal_upgrade_required")
    );
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(user).execute(&pool).await?;
    let before = channel_state(&pool, user).await?;
    let rejected = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: started.mode.revision,
        expected_session_revision: started.receipt.session_revision,
        expected_definition_revision: Some(def.revision),
        device_id: device,
        command: PersonalChannelCommand::Checkpoint {
            observation: observation(started.directive.unwrap(), 575_000, 1),
        },
    };
    assert!(
        repo.personal_command(user, rejected, negotiation())
            .await
            .is_err()
    );
    assert_eq!(channel_state(&pool, user).await?, before);
    let exit = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Exit { observation: None },
    )
    .await?;
    assert!(exit.mode.active_channel_id.is_none());
    assert!(exit.directive.is_none());
    let session = exit.session.unwrap();
    let turn = session
        .current_turn
        .as_ref()
        .expect("revoked items retain stable occurrences");
    assert!(turn.items.iter().all(|item| item.notice.is_some()
        && item.title == "Unavailable item"
        && item.duration_ms.is_none()
        && item.initial_position_ms == 0));
    assert!(session.ticket.is_none());
    assert!(session.future.turns.is_empty());
    let persisted:Value=sqlx::query_scalar("SELECT document->'session'->'current_turn' FROM channels WHERE owner_id=$1 AND id=$2").bind(user).bind(def.id).fetch_one(&pool).await?;
    assert!(
        !persisted.is_null(),
        "recovery state is retained even though disclosure is denied"
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn m2_replayed_start_after_exit_is_a_receipt_without_an_executable_old_directive(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let show = series(&pool, 1).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let mode = repo.mode_negotiated(user, negotiation()).await?.mode;
    let session = repo.personal_session(user, def.id, negotiation()).await?;
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: Some(def.revision),
        device_id: device,
        command: PersonalChannelCommand::Start { channel_id: def.id },
    };
    let first = repo
        .personal_command(user, request.clone(), negotiation())
        .await?;
    assert!(first.directive.is_some());
    let exit = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Exit { observation: None },
    )
    .await?;
    let before = channel_state(&pool, user).await?;
    assert!(
        repo.has_personal_command_receipt(user, request.command_id)
            .await?
    );
    let replay = repo.personal_command(user, request, negotiation()).await?;
    assert!(replay.receipt.replayed);
    assert!(!replay.receipt.directive_current);
    assert!(replay.directive.is_none());
    assert_eq!(replay.mode, exit.mode);
    assert_eq!(channel_state(&pool, user).await?, before);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn m2_false_ready_refuses_fresh_identified_counts_and_personal_playback_but_settles_receipts_and_preserves_legacy_writes(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 3).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let old = WatchCommandRequest {
        version: 1,
        command_id: Uuid::now_v7(),
        command: WatchCommand::MarkWatched {
            media_id: show.episodes[1],
            expected_revision: 0,
        },
    };
    let committed = watch.apply_watch_command_authorized(&corpus, &old).await?;
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(user).execute(&pool).await?;
    let before = channel_state(&pool, user).await?;
    let ordinary_before = ordinary(&pool, user).await?;
    let begin = BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id: show.episodes[0],
        intent: OrdinaryViewingStartIntent::Resume,
        resume_viewing_id: None,
    };
    let denied = watch
        .begin_ordinary_viewing_authorized(&corpus, device, &begin)
        .await
        .unwrap_err();
    assert!(
        denied
            .to_string()
            .contains("watch_state_initialization_required")
    );
    let manual = WatchCommandRequest {
        version: 1,
        command_id: Uuid::now_v7(),
        command: WatchCommand::MarkWatched {
            media_id: show.episodes[0],
            expected_revision: 0,
        },
    };
    assert!(
        watch
            .apply_watch_command_authorized(&corpus, &manual)
            .await
            .unwrap_err()
            .to_string()
            .contains("watch_state_initialization_required")
    );
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: started.mode.revision,
        expected_session_revision: started.receipt.session_revision,
        expected_definition_revision: Some(def.revision),
        device_id: device,
        command: PersonalChannelCommand::Checkpoint {
            observation: observation(started.directive.unwrap(), 575_000, 1),
        },
    };
    assert!(
        repo.personal_command(user, request, negotiation())
            .await
            .unwrap_err()
            .to_string()
            .contains("watch_state_initialization_required")
    );
    assert_eq!(channel_state(&pool, user).await?, before);
    assert_eq!(ordinary(&pool, user).await?, ordinary_before);
    let replay = watch.apply_watch_command_authorized(&corpus, &old).await?;
    assert_eq!(replay, committed);
    let absent:i64=sqlx::query_scalar("SELECT count(*) FROM user_global_watch_state WHERE owner_id=$1 AND canonical_media_key LIKE '%:1:1'").bind(user).fetch_one(&pool).await?;
    assert_eq!(absent, 0);
    let exit = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Exit { observation: None },
    )
    .await?;
    assert!(exit.mode.active_channel_id.is_none());
    partial(&watch, &corpus, show.episodes[0], 50.).await?;
    assert_ne!(
        ordinary(&pool, user).await?,
        ordinary_before,
        "legacy ordinary progress remains usable while setup is pending"
    );
    let global_before: Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(g) ORDER BY canonical_media_key) FROM user_global_watch_state g WHERE owner_id=$1").bind(user).fetch_one(&pool).await?;
    let events_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_events WHERE owner_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    // The old status endpoint must not create false/zero global rows that
    // would make deliberate INSERT-absent setup skip a later watched baseline.
    watch
        .mark_media_unwatched(
            user,
            *show.episodes[0].as_uuid(),
            VideoMediaType::Episode,
        )
        .await?;
    let absent: i64 = sqlx::query_scalar("SELECT count(*) FROM user_global_watch_state WHERE owner_id=$1 AND canonical_media_key LIKE '%:1:1'").bind(user).fetch_one(&pool).await?;
    assert_eq!(absent, 0);
    watch
        .mark_media_watched(
            user,
            *show.episodes[0].as_uuid(),
            VideoMediaType::Episode,
            None,
        )
        .await?;
    partial(&watch, &corpus, show.episodes[2], 575.).await?;
    for media in [show.episodes[0], show.episodes[2]] {
        assert!(watch.is_media_completed(user, media.as_uuid()).await?);
    }
    let global_after: Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(g) ORDER BY canonical_media_key) FROM user_global_watch_state g WHERE owner_id=$1").bind(user).fetch_one(&pool).await?;
    let events_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_events WHERE owner_id=$1",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        global_after, global_before,
        "pending setup keeps every baseline opportunity and existing global row intact"
    );
    assert_eq!(events_after, events_before);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn m2_edit_preview_and_save_share_unvisited_round_and_cannot_rewind_intervening_playback(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let a = series(&pool, 2).await?;
    let b = series(&pool, 2).await?;
    let c = series(&pool, 2).await?;
    let def = create(
        &repo,
        user,
        vec![
            standalone(
                a.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
            standalone(
                b.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
            standalone(
                c.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
        ],
        TurnLength::OneItem,
    )
    .await?;
    let started = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let active = started.session.unwrap().current_turn.unwrap();
    let mut changed = draft(&def);
    changed.sources.rotate_right(1);
    let next_source = changed.sources[0].source_id;
    let preview = repo
        .personal_preview(
            user,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(def.revision),
                draft: changed,
            },
            negotiation(),
        )
        .await?;
    assert_eq!(preview.forecast.turns[0].source_id, next_source);
    let edited = repo
        .update_personal(
            user,
            def.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: def.revision,
            },
            negotiation(),
        )
        .await?;
    let session = repo.personal_session(user, def.id, negotiation()).await?;
    assert_eq!(session.current_turn.unwrap(), active);
    assert_eq!(session.future.turns[0].source_id, next_source);
    assert_eq!(session.round.visited_source_ids, vec![active.source_id]);
    let preview = repo
        .personal_preview(
            user,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(edited.revision),
                draft: draft(&edited),
            },
            negotiation(),
        )
        .await?;
    // Redelivery changes no watch/cursor contribution, but it changes the
    // scheduler fence that the authoring preview must not rewind.
    let _ = cmd(
        &repo,
        user,
        device,
        &edited,
        PersonalChannelCommand::Resume { channel_id: def.id },
    )
    .await?;
    let before = channel_state(&pool, user).await?;
    let stale = repo
        .update_personal(
            user,
            def.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: edited.revision,
            },
            negotiation(),
        )
        .await
        .unwrap_err();
    assert!(stale.to_string().contains("channel_preview_stale"));
    assert_eq!(channel_state(&pool, user).await?, before);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn explicit_personal_takeover_preserves_viewing_and_cursor_and_is_receipted(
    pool: PgPool,
) -> Result<()> {
    let (owner, corpus) = user(&pool).await?;
    let show = series(&pool, 2).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let definition = create(
        &repo,
        owner,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Independent,
            Some(IndependentStart::Beginning),
        )],
        TurnLength::OneItem,
    )
    .await?;
    let first = Uuid::now_v7();
    let next = Uuid::now_v7();
    let started = cmd(
        &repo,
        owner,
        first,
        &definition,
        PersonalChannelCommand::Start {
            channel_id: definition.id,
        },
    )
    .await?;
    let old = started.directive.unwrap();
    let saved = cmd(
        &repo,
        owner,
        first,
        &definition,
        PersonalChannelCommand::Checkpoint {
            observation: observation(old.clone(), 123_000, 1),
        },
    )
    .await?;
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: saved.mode.revision,
        expected_session_revision: saved.session.as_ref().map(|s| s.revision),
        expected_definition_revision: Some(definition.revision),
        device_id: next,
        command: PersonalChannelCommand::TakeOver {
            channel_id: definition.id,
        },
    };
    let moved = repo
        .personal_command(owner, request.clone(), negotiation())
        .await?;
    let ticket = moved.directive.as_ref().unwrap();
    assert_eq!(ticket.viewing_binding, old.viewing_binding);
    assert_eq!(ticket.ticket.occurrence_id, old.ticket.occurrence_id);
    assert_eq!(ticket.ticket.resume_position_ms, 123_000);
    assert_ne!(ticket.ticket.directive_id, old.ticket.directive_id);
    assert_eq!(moved.mode.device_id, Some(next));
    let replay = repo.personal_command(owner, request, negotiation()).await?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive, moved.directive);
    let stale = cmd(
        &repo,
        owner,
        first,
        &definition,
        PersonalChannelCommand::Checkpoint {
            observation: observation(old, 124_000, 2),
        },
    )
    .await;
    assert!(stale.is_err());
    let ordinary = PostgresWatchStatusRepository::new(pool.clone())
        .begin_ordinary_viewing_authorized(
            &corpus,
            first,
            &BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: show.episodes[1],
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            },
        )
        .await?;
    assert_eq!(ordinary.device_id, first);
    assert_eq!(
        repo.personal_session(owner, definition.id, negotiation())
            .await?
            .position_ms,
        123_000
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn item_next_stays_inside_turn_is_noncompleting_and_paused_previous_replays_actual_visit(
    pool: PgPool,
) -> Result<()> {
    let (user, corpus) = user(&pool).await?;
    let show = series(&pool, 3).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let device = Uuid::now_v7();
    let def = create(
        &repo,
        user,
        vec![standalone(
            show.media,
            ChannelProgressPolicy::Ordinary,
            None,
        )],
        TurnLength::EpisodeCount { episodes: 3 },
    )
    .await?;
    let first = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?
    .directive
    .unwrap();
    let original_turn = first.viewing_binding.turn_id;
    let mode = repo.mode_negotiated(user, negotiation()).await?.mode;
    let session = repo.personal_session(user, def.id, negotiation()).await?;
    assert!(!session.replaying_item());
    assert!(serde_json::to_value(&session)?.get("item_replay").is_none());
    assert!(session.previous_item.is_none());
    assert_eq!(session.next_item.unwrap().media_id, show.episodes[1]);
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: Some(def.revision),
        device_id: device,
        command: PersonalChannelCommand::NextItem {
            ticket: first.clone(),
            observation: Some(observation(first.clone(), 590_000, 1)),
        },
    };
    let next = repo
        .personal_command(user, request.clone(), negotiation())
        .await?;
    let second = next.directive.unwrap();
    assert_eq!(second.ticket.media_id, show.episodes[1]);
    assert_eq!(second.viewing_binding.turn_id, original_turn);
    assert_eq!(next.session.as_ref().unwrap().item_index, 1);
    assert_eq!(
        global(&watch, &corpus, show.episodes[0])
            .await?
            .completion_count,
        0
    );
    let replay = repo.personal_command(user, request, negotiation()).await?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive.unwrap(), second);
    cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::Pause {
            observation: observation(second.clone(), 60_000, 1),
        },
    )
    .await?;
    let previous = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::PreviousItem {
            ticket: second.clone(),
            observation: None,
        },
    )
    .await?;
    let first_replay = previous.directive.unwrap();
    let retained = previous.session.as_ref().unwrap();
    assert!(retained.item_replay);
    let mut legacy = serde_json::to_value(retained)?;
    legacy.as_object_mut().unwrap().remove("item_replay");
    assert!(
        serde_json::from_value::<PersonalChannelSessionV2>(legacy)?
            .replaying_item()
    );
    assert_eq!(first_replay.ticket.media_id, first.ticket.media_id);
    assert_eq!(first_replay.ticket.resume_position_ms, 0);
    assert_ne!(
        first_replay.ticket.occurrence_id,
        first.ticket.occurrence_id
    );
    assert_ne!(
        first_replay.viewing_binding.viewing_id,
        first.viewing_binding.viewing_id
    );
    assert_eq!(
        previous.session.unwrap().next_item.unwrap().media_id,
        second.ticket.media_id
    );
    let forward = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::NextItem {
            ticket: first_replay,
            observation: None,
        },
    )
    .await?
    .directive
    .unwrap();
    assert_eq!(forward.ticket.media_id, second.ticket.media_id);
    assert_eq!(forward.ticket.resume_position_ms, 0);
    let third = cmd(
        &repo,
        user,
        device,
        &def,
        PersonalChannelCommand::NextItem {
            ticket: forward,
            observation: None,
        },
    )
    .await?
    .directive
    .unwrap();
    assert_eq!(third.ticket.media_id, show.episodes[2]);
    assert_eq!(third.viewing_binding.turn_id, original_turn);
    assert!(
        !repo
            .personal_session(user, def.id, negotiation())
            .await?
            .replaying_item()
    );
    for media in &show.episodes {
        assert_eq!(global(&watch, &corpus, *media).await?.completion_count, 0);
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn previous_crosses_actual_turn_visits_and_fresh_replays_preserve_completed_history(
    pool: PgPool,
) -> Result<()> {
    for policy in [
        ChannelProgressPolicy::Ordinary,
        ChannelProgressPolicy::Independent,
    ] {
        let (user, corpus) = user(&pool).await?;
        let a = series(&pool, 1).await?;
        let b = series(&pool, 1).await?;
        let c = series(&pool, 1).await?;
        let repo = PostgresChannelRepository::new(pool.clone());
        let watch = PostgresWatchStatusRepository::new(pool.clone());
        let device = Uuid::now_v7();
        let start = (policy == ChannelProgressPolicy::Independent)
            .then_some(IndependentStart::Beginning);
        let def = create(
            &repo,
            user,
            vec![
                standalone(a.media, policy, start),
                standalone(b.media, policy, start),
                standalone(c.media, policy, start),
            ],
            TurnLength::OneItem,
        )
        .await?;
        let first = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Start { channel_id: def.id },
        )
        .await?
        .directive
        .unwrap();
        let second = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::CompleteItem {
                ticket: first.clone(),
                observation: observation(first.clone(), 600_000, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?
        .directive
        .unwrap();
        let third = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::CompleteItem {
                ticket: second.clone(),
                observation: observation(second.clone(), 600_000, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(third.ticket.media_id, c.episodes[0]);
        let live = repo.personal_session(user, def.id, negotiation()).await?;
        assert!(live.next_item.is_none() && !live.replaying_item());
        let back_b = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::PreviousItem {
                ticket: third.clone(),
                observation: None,
            },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(back_b.ticket.media_id, b.episodes[0]);
        assert_eq!(back_b.ticket.resume_position_ms, 0);
        assert_ne!(
            back_b.viewing_binding.viewing_id,
            second.viewing_binding.viewing_id
        );
        assert_eq!(
            global(&watch, &corpus, b.episodes[0])
                .await?
                .completion_count,
            1
        );
        let back_a = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::PreviousItem {
                ticket: back_b,
                observation: None,
            },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(back_a.ticket.media_id, a.episodes[0]);
        let unfinished_a_viewing = back_a.viewing_binding.viewing_id;
        if policy == ChannelProgressPolicy::Independent {
            let progress: (Uuid, i64, bool) = sqlx::query_as("SELECT viewing_id,position_ms,is_completed FROM channel_item_progress WHERE owner_id=$1 AND cursor_id=$2 AND cycle=$3 AND canonical_media_key=$4")
                .bind(user).bind(back_a.viewing_binding.cursor_id.unwrap())
                .bind(back_a.viewing_binding.cursor_cycle.unwrap() as i64)
                .bind(back_a.viewing_binding.canonical_media_key.storage_key()).fetch_one(&pool).await?;
            assert_eq!(
                progress,
                (unfinished_a_viewing, 0, true),
                "{policy:?}: active replay starts at zero while prior completion remains true"
            );
        }
        let forward_b = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::NextItem {
                ticket: back_a,
                observation: None,
            },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(forward_b.ticket.media_id, b.episodes[0]);
        assert_eq!(
            global(&watch, &corpus, a.episodes[0])
                .await?
                .completion_count,
            1
        );
        let forward_c = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::CompleteItem {
                ticket: forward_b.clone(),
                observation: observation(forward_b, 600_000, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(forward_c.ticket.media_id, c.episodes[0]);
        // Same programme, same one-title shape and neither has a next
        // delivery. Only replay must hide the whole-turn skip.
        let last = repo.personal_session(user, def.id, negotiation()).await?;
        assert!(last.next_item.is_none() && last.item_replay);
        assert!(last.replaying_item());
        assert!(
            cmd(
                &repo,
                user,
                device,
                &def,
                PersonalChannelCommand::SkipTurn {
                    ticket: forward_c.clone(),
                    observation: None
                },
            )
            .await
            .is_err()
        );
        assert_eq!(
            repo.personal_session(user, def.id, negotiation())
                .await?
                .revision,
            last.revision
        );
        assert_ne!(
            forward_c.viewing_binding.viewing_id,
            third.viewing_binding.viewing_id
        );
        assert_eq!(
            global(&watch, &corpus, b.episodes[0])
                .await?
                .completion_count,
            2
        );
        let ended = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::CompleteItem {
                ticket: forward_c.clone(),
                observation: observation(forward_c, 600_000, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?;
        if policy == ChannelProgressPolicy::Independent {
            // BackA -> NextB left a real, unfinished independent rewatch open.
            // Its prior completion stays counted, but the scheduler resumes that
            // exact viewing instead of dropping it or inheriting the old EOF cursor.
            let unfinished = ended
                .directive
                .clone()
                .expect("independent unfinished A replay remains eligible");
            assert_eq!(unfinished.ticket.media_id, a.episodes[0], "{policy:?}");
            assert_eq!(unfinished.ticket.resume_position_ms, 0, "{policy:?}");
            assert_eq!(
                unfinished.viewing_binding.viewing_id, unfinished_a_viewing,
                "{policy:?}"
            );
            assert_eq!(
                global(&watch, &corpus, a.episodes[0])
                    .await?
                    .completion_count,
                1
            );
            let caught_up = cmd(
                &repo,
                user,
                device,
                &def,
                PersonalChannelCommand::CompleteItem {
                    ticket: unfinished.clone(),
                    observation: observation(unfinished, 600_000, 1),
                    reason: PersonalCompletionReason::Eof,
                },
            )
            .await?;
            assert!(
                caught_up.directive.is_none(),
                "{policy:?}: completing the unfinished rewatch must reach Waiting"
            );
            assert_eq!(
                caught_up.session.unwrap().status,
                PersonalSessionStatus::Waiting
            );
            assert_eq!(
                global(&watch, &corpus, a.episodes[0])
                    .await?
                    .completion_count,
                2
            );
        } else {
            // Shared ordinary history stays watched; an abandoned replay cannot
            // make this source eligible again without another explicit replay action.
            assert!(
                ended.directive.is_none(),
                "{policy:?}: watched ordinary sources must wait"
            );
            assert_eq!(
                ended.session.unwrap().status,
                PersonalSessionStatus::Waiting
            );
            assert_eq!(
                global(&watch, &corpus, a.episodes[0])
                    .await?
                    .completion_count,
                1
            );
        }
        assert_eq!(
            global(&watch, &corpus, c.episodes[0])
                .await?
                .completion_count,
            1
        );
        let original: (bool, bool) = sqlx::query_as("SELECT completion_recorded,playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(user).bind(first.viewing_binding.viewing_id).fetch_one(&pool).await?;
        assert_eq!(original, (true, true));
        let abandoned: (bool, bool) = sqlx::query_as("SELECT completion_recorded,playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
        .bind(user).bind(third.viewing_binding.viewing_id).fetch_one(&pool).await?;
        assert_eq!(abandoned, (false, true));
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn interrupted_tail_reopens_the_same_viewing_until_real_eof(
    pool: PgPool,
) -> Result<()> {
    for policy in [
        ChannelProgressPolicy::Ordinary,
        ChannelProgressPolicy::Independent,
    ] {
        let (user, corpus) = user(&pool).await?;
        let show = series(&pool, 2).await?;
        let repo = PostgresChannelRepository::new(pool.clone());
        let watch = PostgresWatchStatusRepository::new(pool.clone());
        let device = Uuid::now_v7();
        let start = (policy == ChannelProgressPolicy::Independent)
            .then_some(IndependentStart::Beginning);
        let def = create(
            &repo,
            user,
            vec![standalone(show.media, policy, start)],
            TurnLength::EpisodeCount { episodes: 2 },
        )
        .await?;
        let first = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Start { channel_id: def.id },
        )
        .await?
        .directive
        .unwrap();
        // A new, short item at zero cannot have played to completion.
        let mut start = observation(first.clone(), 0, 1);
        start.duration_ms = Some(4_000);
        cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Checkpoint { observation: start },
        )
        .await?;
        let resumed = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Resume { channel_id: def.id },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(resumed.ticket.occurrence_id, first.ticket.occurrence_id);
        assert_eq!(resumed.ticket.resume_position_ms, 0);
        assert_eq!(
            global(&watch, &corpus, show.episodes[0])
                .await?
                .completion_count,
            0
        );
        let near_end = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Checkpoint {
                observation: observation(resumed.clone(), 596_000, 1),
            },
        )
        .await?;
        assert!(near_end.directive.is_none());
        assert_eq!(near_end.session.unwrap().item_index, 0);
        let mut current = resumed;
        let mut owner = device;

        // Leaving the failed delivery must release ownership, without treating
        // its last checkpoint as evidence of a natural end on the next visit.
        let other = create(
            &repo,
            user,
            vec![standalone(
                series(&pool, 2).await?.media,
                ChannelProgressPolicy::Ordinary,
                None,
            )],
            TurnLength::EpisodeCount { episodes: 1 },
        )
        .await?;
        for leave in [
            PersonalChannelCommand::Exit { observation: None },
            PersonalChannelCommand::Switch {
                channel_id: other.id,
                observation: None,
            },
            PersonalChannelCommand::TakeOver {
                channel_id: other.id,
            },
        ] {
            cmd(
                &repo,
                user,
                owner,
                &def,
                PersonalChannelCommand::LoadFailed {
                    ticket: current.clone(),
                },
            )
            .await?;
            let takeover =
                matches!(leave, PersonalChannelCommand::TakeOver { .. });
            if takeover {
                owner = Uuid::now_v7();
            }
            let away = cmd(
                &repo,
                user,
                owner,
                if takeover { &other } else { &def },
                leave,
            )
            .await?;
            if away.mode.active_channel_id.is_none() {
                assert!(away.directive.is_none());
                assert_eq!(
                    away.session.as_ref().unwrap().status,
                    PersonalSessionStatus::Paused
                );
            } else {
                assert_eq!(away.mode.active_channel_id, Some(other.id));
                cmd(
                    &repo,
                    user,
                    owner,
                    &other,
                    PersonalChannelCommand::Exit { observation: None },
                )
                .await?;
            }
            let inactive =
                repo.personal_session(user, def.id, negotiation()).await?;
            assert!(inactive.ticket.is_none());
            assert_eq!(inactive.status, PersonalSessionStatus::Paused);
            let reopened = cmd(
                &repo,
                user,
                owner,
                &def,
                PersonalChannelCommand::Resume { channel_id: def.id },
            )
            .await?
            .directive
            .unwrap();
            assert_eq!(
                reopened.ticket.occurrence_id,
                first.ticket.occurrence_id
            );
            assert_eq!(reopened.ticket.resume_position_ms, 596_000);
            assert_eq!(reopened.viewing_binding, first.viewing_binding);
            assert_ne!(
                reopened.ticket.directive_id,
                current.ticket.directive_id
            );
            assert!(
                cmd(
                    &repo,
                    user,
                    owner,
                    &def,
                    PersonalChannelCommand::RetryCurrent { ticket: current }
                )
                .await
                .is_err()
            );
            current = reopened;
        }
        for takeover in [false, true] {
            let failed = cmd(
                &repo,
                user,
                owner,
                &def,
                PersonalChannelCommand::LoadFailed { ticket: current },
            )
            .await?;
            assert!(failed.directive.is_none());
            assert_eq!(
                failed.session.unwrap().status,
                PersonalSessionStatus::NeedsAttention
            );
            let action = if takeover {
                owner = Uuid::now_v7();
                PersonalChannelCommand::TakeOver { channel_id: def.id }
            } else {
                PersonalChannelCommand::Resume { channel_id: def.id }
            };
            current = cmd(&repo, user, owner, &def, action)
                .await?
                .directive
                .unwrap();
            assert_eq!(current.ticket.media_id, show.episodes[0]);
            assert_eq!(
                current.ticket.occurrence_id,
                first.ticket.occurrence_id
            );
            assert_ne!(current.ticket.directive_id, first.ticket.directive_id);
            assert_eq!(current.ticket.resume_position_ms, 596_000);
            assert_eq!(current.viewing_binding, first.viewing_binding);
        }
        let next = cmd(
            &repo,
            user,
            owner,
            &def,
            PersonalChannelCommand::CompleteItem {
                ticket: current.clone(),
                observation: observation(current, 600_000, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?;
        assert_eq!(next.directive.unwrap().ticket.media_id, show.episodes[1]);
        assert_eq!(
            global(&watch, &corpus, show.episodes[0])
                .await?
                .completion_count,
            1
        );
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn retained_resume_preserves_near_end_personal_viewing_without_cold_advancement(
    pool: PgPool,
) -> Result<()> {
    for policy in [
        ChannelProgressPolicy::Ordinary,
        ChannelProgressPolicy::Independent,
    ] {
        let (user, corpus) = user(&pool).await?;
        let show = series(&pool, 2).await?;
        let repo = PostgresChannelRepository::new(pool.clone());
        let watch = PostgresWatchStatusRepository::new(pool.clone());
        let device = Uuid::now_v7();
        let start = (policy == ChannelProgressPolicy::Independent)
            .then_some(IndependentStart::Beginning);
        let def = create(
            &repo,
            user,
            vec![standalone(show.media, policy, start)],
            TurnLength::EpisodeCount { episodes: 2 },
        )
        .await?;
        let started = cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Start { channel_id: def.id },
        )
        .await?;
        let original = started.directive.unwrap();
        assert!(
            cmd(
                &repo,
                user,
                device,
                &def,
                PersonalChannelCommand::ResumeRetained {
                    ticket: original.clone()
                }
            )
            .await
            .is_err()
        );
        cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Pause {
                observation: observation(original.clone(), 595_000, 1),
            },
        )
        .await?;
        let paused = repo.personal_session(user, def.id, negotiation()).await?;
        assert!(paused.ticket.is_none());
        let mode = repo.mode_negotiated(user, negotiation()).await?.mode;
        let request = PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(),
            expected_mode_revision: mode.revision,
            expected_session_revision: Some(paused.revision),
            expected_definition_revision: Some(def.revision),
            device_id: device,
            command: PersonalChannelCommand::ResumeRetained {
                ticket: original.clone(),
            },
        };
        let resumed = repo
            .personal_command(user, request.clone(), negotiation())
            .await?;
        let duplicate =
            repo.personal_command(user, request, negotiation()).await?;
        assert!(duplicate.receipt.replayed);
        assert_eq!(duplicate.directive, resumed.directive);
        assert_eq!(duplicate.mode, resumed.mode);
        assert_eq!(duplicate.session, resumed.session);
        let ticket = resumed.directive.unwrap();
        let session = resumed.session.unwrap();
        assert_eq!(ticket.ticket.occurrence_id, original.ticket.occurrence_id);
        assert_eq!(ticket.ticket.session_id, original.ticket.session_id);
        assert_eq!(
            ticket.ticket.media_id, show.episodes[0],
            "{policy:?}: retained resume must not cold-advance"
        );
        assert_eq!(ticket.ticket.resume_position_ms, 595_000, "{policy:?}");
        assert_eq!(ticket.viewing_binding, original.viewing_binding);
        assert_ne!(ticket.ticket.directive_id, original.ticket.directive_id);
        assert!(
            ticket.ticket.server_generation > original.ticket.server_generation
        );
        assert_eq!(session.current_turn, paused.current_turn);
        assert_eq!(session.round, paused.round);
        assert_eq!(session.item_index, 0);
        assert_eq!(session.scheduler_revision, paused.scheduler_revision);
        let bound: (Uuid, bool, bool) = sqlx::query_as("SELECT delivery_id,completion_recorded,playback_closed FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2")
            .bind(user).bind(original.viewing_binding.viewing_id).fetch_one(&pool).await?;
        assert_eq!(bound, (ticket.ticket.directive_id, true, false));
        assert_eq!(
            global(&watch, &corpus, show.episodes[0])
                .await?
                .completion_count,
            1
        );
        assert!(
            cmd(
                &repo,
                user,
                device,
                &def,
                PersonalChannelCommand::ResumeRetained { ticket: original }
            )
            .await
            .is_err()
        );
        cmd(
            &repo,
            user,
            device,
            &def,
            PersonalChannelCommand::Pause {
                observation: observation(ticket.clone(), 590_000, 1),
            },
        )
        .await?;
        let other_device = Uuid::now_v7();
        // Watch completion and cold near-end advancement are different policies:
        // 590/600 seconds is watched, but outside the cold 99%/five-second window.
        // Both progress policies must retain this same occurrence/viewing here.
        let taken = cmd(
            &repo,
            user,
            other_device,
            &def,
            PersonalChannelCommand::TakeOver { channel_id: def.id },
        )
        .await?;
        let taken_ticket = taken.directive.clone().unwrap();
        assert_eq!(
            taken_ticket.ticket.media_id, show.episodes[0],
            "{policy:?}: cold takeover outside near-end window must retain A"
        );
        assert_eq!(
            taken_ticket.ticket.resume_position_ms, 590_000,
            "{policy:?}"
        );
        assert_eq!(
            taken_ticket.ticket.occurrence_id, ticket.ticket.occurrence_id,
            "{policy:?}"
        );
        assert_eq!(
            taken_ticket.viewing_binding, ticket.viewing_binding,
            "{policy:?}"
        );
        assert!(
            cmd(
                &repo,
                user,
                device,
                &def,
                PersonalChannelCommand::ResumeRetained { ticket }
            )
            .await
            .is_err()
        );
        assert_eq!(
            repo.mode_negotiated(user, negotiation()).await?.mode,
            taken.mode
        );
        // Inside the actual cold window, generic takeover still advances. In
        // contrast, the retained resume above kept the same A at this position.
        cmd(
            &repo,
            user,
            other_device,
            &def,
            PersonalChannelCommand::Pause {
                observation: observation(taken_ticket, 595_000, 1),
            },
        )
        .await?;
        let advanced = cmd(
            &repo,
            user,
            Uuid::now_v7(),
            &def,
            PersonalChannelCommand::TakeOver { channel_id: def.id },
        )
        .await?;
        assert_eq!(
            advanced.directive.as_ref().unwrap().ticket.media_id,
            show.episodes[1],
            "{policy:?}: cold takeover inside the existing near-end window must advance to B"
        );
        assert_eq!(
            global(&watch, &corpus, show.episodes[0])
                .await?
                .completion_count,
            1
        );
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn public_personal_channel_uses_the_viewers_own_progress_and_live_source_access(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::sharing::{SetVisibilityRequest, SharingVisibility::*},
        database::repositories::sharing::SharingRepository,
        domain::users::rbac::UserPermissions,
    };
    let (author, _) = user(&pool).await?;
    let (viewer, _) = user(&pool).await?;
    let show = series(&pool, 3).await?;
    let source = collection(&pool, author, show.media).await?;
    let channels = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    watch
        .mark_media_watched(
            author,
            *show.episodes[0].as_uuid(),
            VideoMediaType::Episode,
            None,
        )
        .await?;
    let def = create(
        &channels,
        author,
        vec![
            entry(
                PersonalChannelSource::Collection {
                    collection_id: source,
                },
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::FromOrdinary),
            ),
            standalone(
                show.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::FromOrdinary),
            ),
        ],
        TurnLength::OneItem,
    )
    .await?;
    let start = PersonalChannelCommand::Start { channel_id: def.id };
    let own =
        cmd(&channels, author, Uuid::now_v7(), &def, start.clone()).await?;
    assert_eq!(own.directive.unwrap().ticket.media_id, show.episodes[1]);
    let sharing = SharingRepository::new(
        &pool,
        &UserPermissions {
            user_id: author,
            ..Default::default()
        },
    );
    let set = |visibility, expected_revision| SetVisibilityRequest {
        record_listens: None,
        music_assistant: None,
        channel_progress: None,
        visibility,
        expected_revision,
        shared_user_ids: vec![],
    };
    sharing.set_channel(def.id, set(Public, 1)).await?;
    assert!(
        channels
            .personal_get(viewer, def.id, negotiation())
            .await
            .is_err()
    );
    assert!(channels.directory(viewer).await?.entries.is_empty());
    let settings = sharing.collection(source.0).await?;
    let readable = sharing
        .set_collection(source.0, set(Public, settings.revision))
        .await?;
    let visible = channels.personal_get(viewer, def.id, negotiation()).await?;
    assert_eq!(visible.follow_role, None);
    assert_eq!(channels.directory(viewer).await?.entries[0].id, def.id);
    let clean = channels
        .personal_session(viewer, def.id, negotiation())
        .await?;
    assert_ne!(clean.id, own.session.as_ref().unwrap().id);
    assert!(clean.current_turn.is_none() && clean.ticket.is_none());
    let played =
        cmd(&channels, viewer, Uuid::now_v7(), &visible, start).await?;
    assert_eq!(played.directive.unwrap().ticket.media_id, show.episodes[0]);
    let count:i64=sqlx::query_scalar("SELECT count(DISTINCT cursor_id) FROM channel_shared_cursors WHERE channel_id=$1").bind(def.id).fetch_one(&pool).await?;
    assert_eq!(count, 2);
    assert!(
        channels
            .personal_preview(
                viewer,
                PersonalChannelPreviewRequest {
                    channel_id: Some(def.id),
                    expected_definition_revision: Some(def.revision),
                    draft: draft(&def)
                },
                negotiation()
            )
            .await
            .is_err()
    );
    sharing
        .set_collection(source.0, set(Private, readable.revision))
        .await?;
    assert!(
        channels
            .personal_session(viewer, def.id, negotiation())
            .await
            .is_err()
    );
    assert_eq!(
        channels
            .mode_negotiated(viewer, negotiation())
            .await?
            .mode
            .active_channel_id,
        None
    );
    assert_eq!(
        channels.mode_negotiated(author, negotiation()).await?.mode,
        own.mode
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn channel_screens_account_only_for_confirmed_library_viewings(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::sharing::{
            SetVisibilityRequest, SharingVisibility::Public,
        },
        database::{
            PostgresDatabase,
            repositories::{
                channels::{ChannelScreen, SharedChannelChange::*},
                sharing::SharingRepository,
            },
        },
        domain::users::rbac::UserPermissions,
    };
    let (author, _) = user(&pool).await?;
    let (guest, _) = user(&pool).await?;
    let show = series(&pool, 2).await?;
    let movie = show.episodes[0];
    let repo = PostgresChannelRepository::new(pool.clone());
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    let database = PostgresDatabase::from_pool(pool.clone());
    let def = create(
        &repo,
        author,
        vec![
            standalone(
                show.media,
                ChannelProgressPolicy::Independent,
                Some(IndependentStart::Beginning),
            ),
            standalone(show.media, ChannelProgressPolicy::Ordinary, None),
        ],
        TurnLength::OneItem,
    )
    .await?;
    let source = PostgresContentAccessRepository::new(pool.clone());
    let host = source.resolve_corpus(author).await?;
    let viewer = source.resolve_corpus(guest).await?;
    partial(&watch, &viewer, movie, 120.).await?;
    let original = ordinary(&pool, guest).await?;
    let device = Uuid::now_v7();
    let local = cmd(
        &repo,
        author,
        device,
        &def,
        PersonalChannelCommand::Start { channel_id: def.id },
    )
    .await?;
    let private = repo
        .channel_programme_for(&host, device, def.id, &host)
        .await?
        .unwrap();
    assert!(!private.record_history);
    let sharing = SharingRepository::new(
        &pool,
        &UserPermissions {
            user_id: author,
            ..Default::default()
        },
    );
    sharing
        .set_channel(
            def.id,
            SetVisibilityRequest {
                record_listens: None,
                music_assistant: None,
                visibility: Public,
                expected_revision: 1,
                shared_user_ids: vec![],
                channel_progress: None,
            },
        )
        .await?;
    let first = repo.plan_shared_channel(&viewer, def.id, Start).await?;
    let selected = first.current.as_ref().unwrap();
    assert!(!selected.record_history);
    assert_eq!(selected.media_id, movie);
    assert_eq!(first.position_ms, 0);
    assert!(repo.commit_shared_channel(&first).await?);
    let screen = |occurrence, record_history| ChannelScreen {
        private_room: None,
        channel: def.id,
        occurrence,
        shared: true,
        record_history,
    };
    let start = || BeginOrdinaryViewingRequest {
        command_id: Uuid::now_v7(),
        media_id: movie,
        intent: OrdinaryViewingStartIntent::Resume,
        resume_viewing_id: None,
    };
    let signal = |binding: OrdinaryViewingBinding, terminal, position_ms| {
        OrdinaryViewingObservationRequest {
            command_id: Uuid::now_v7(),
            expected_viewing_revision: binding.revision,
            binding,
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms,
            duration_ms: Some(600_000),
            terminal,
        }
    };
    let client = Uuid::now_v7();
    let first_delivery = database
        .begin_channel_screen_authorized(
            &viewer,
            client,
            &start(),
            screen(selected.occurrence_id, false),
        )
        .await?;
    let recent = |account| {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT last_watched_ms FROM channels WHERE owner_id=$1 AND id=$2",
        )
        .bind(account)
        .bind(def.id)
        .fetch_one(&pool)
    };
    assert!(recent(guest).await?.is_none());
    let done = signal(
        first_delivery.clone(),
        OrdinaryViewingTerminal::Stop,
        60_000,
    );
    database
        .observe_party_viewing_authorized(
            &viewer,
            client,
            first_delivery.viewing_id,
            &done,
            selected.occurrence_id,
        )
        .await?;
    assert!(recent(guest).await?.is_some());
    assert!(recent(author).await?.is_none());
    assert_eq!(
        repo.plan_shared_channel(&host, def.id, Start)
            .await?
            .position_ms,
        60_000
    );
    assert_eq!(ordinary(&pool, guest).await?, original);
    for account in [author, guest] {
        let guide = repo.directory(account).await?;
        let row = guide.entries.iter().find(|r| r.id == def.id).unwrap();
        assert!(
            matches!(row.state,ChannelDirectoryStateV1::Current {media_id,position_ms:60_000,..} if media_id==movie)
        );
        let bookmark = row
            .access
            .as_ref()
            .unwrap()
            .shared_bookmark
            .as_ref()
            .unwrap();
        assert_eq!(bookmark.position_ms, 60_000);
        let listing = repo.access_for(account, &[def.id]).await?;
        assert_eq!(listing[&def.id].shared_bookmark.as_ref(), Some(bookmark));
        let home = repo
            .home_channel_summaries(
                account,
                HomeChannelSummariesRequestV1 {
                    version: HOME_CHANNEL_SUMMARIES_VERSION,
                    channel_ids: vec![def.id],
                },
                negotiation(),
            )
            .await?;
        let item = home.cards[0].current.as_ref().unwrap();
        assert_eq!(item.media_id, movie);
        assert_eq!(item.occurrence_id, Some(selected.occurrence_id));
        assert!(item.turn_id.is_some() && item.source_id.is_some());
    }
    // A final event can arrive after the hub has forgotten the group.
    let delayed = database
        .begin_channel_screen_authorized(
            &viewer,
            client,
            &start(),
            screen(selected.occurrence_id, false),
        )
        .await?;
    let next = repo
        .plan_shared_channel(&host, def.id, Next(selected.occurrence_id))
        .await?;
    let ordinary_item = next.current.as_ref().unwrap();
    assert_eq!(ordinary_item.media_id, movie);
    assert!(ordinary_item.record_history);
    assert!(repo.commit_shared_channel(&next).await?);
    database
        .observe_ordinary_viewing_authorized(
            &viewer,
            client,
            delayed.viewing_id,
            &signal(delayed, OrdinaryViewingTerminal::Eof, 600_000),
        )
        .await?;
    assert_eq!(ordinary(&pool, guest).await?, original);
    assert_eq!(global(&watch, &viewer, movie).await?.completion_count, 0);
    assert_eq!(
        repo.plan_shared_channel(&viewer, def.id, Start)
            .await?
            .position_ms,
        0
    );
    for display in [client, Uuid::now_v7()] {
        let binding = database
            .begin_channel_screen_authorized(
                &viewer,
                display,
                &start(),
                screen(ordinary_item.occurrence_id, true),
            )
            .await?;
        let observation =
            signal(binding.clone(), OrdinaryViewingTerminal::Eof, 600_000);
        database
            .observe_party_viewing_authorized(
                &viewer,
                display,
                binding.viewing_id,
                &observation,
                ordinary_item.occurrence_id,
            )
            .await?;
    }
    assert_eq!(global(&watch, &viewer, movie).await?.completion_count, 1);
    assert_eq!(global(&watch, &host, movie).await?.completion_count, 0);
    assert_eq!(
        repo.personal_session(author, def.id, negotiation())
            .await?
            .ticket,
        local.session.unwrap().ticket
    );
    assert!(
        repo.personal_session(guest, def.id, negotiation())
            .await?
            .current_turn
            .is_none()
    );
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn single_recipient_can_follow_a_personal_channel_without_moving_their_place(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::sharing::{
            ChannelProgress, SetVisibilityRequest, SharingVisibility,
        },
        database::{
            PostgresDatabase,
            repositories::{
                channels::{ChannelScreen, SharedChannelChange},
                sharing::SharingRepository,
            },
        },
        domain::users::rbac::{UserPermissions, permissions::USERS_SHARE_WITH},
    };
    let (author, _) = user(&pool).await?;
    let (guest, _) = user(&pool).await?;
    let show = series(&pool, 3).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let db = PostgresDatabase::from_pool(pool.clone());
    let history = PostgresWatchStatusRepository::new(pool.clone());
    let sharing = SharingRepository::new(
        &pool,
        &UserPermissions {
            user_id: author,
            permissions: [(USERS_SHARE_WITH.to_string(), true)].into(),
            ..Default::default()
        },
    );
    for policy in [
        ChannelProgressPolicy::Independent,
        ChannelProgressPolicy::Ordinary,
    ] {
        let start = (policy == ChannelProgressPolicy::Independent)
            .then_some(IndependentStart::Beginning);
        let def = create(
            &repo,
            author,
            vec![standalone(show.media, policy, start)],
            TurnLength::OneItem,
        )
        .await?;
        let access =
            |expected_revision, channel_progress| SetVisibilityRequest {
                record_listens: None,
                music_assistant: None,
                channel_progress,
                visibility: SharingVisibility::Shared,
                expected_revision,
                shared_user_ids: vec![guest],
            };
        let settings = sharing.set_channel(def.id, access(1, None)).await?;
        assert_eq!(settings.channel_progress, Some(ChannelProgress::Shared));
        let sources = PostgresContentAccessRepository::new(pool.clone());
        let host = sources.resolve_corpus(author).await?;
        let viewer = sources.resolve_corpus(guest).await?;
        // The owner can start immediately after publishing to a single recipient.
        // Starting the common schedule never requires a prior device ticket.
        let plan = repo
            .plan_shared_channel(&host, def.id, SharedChannelChange::Start)
            .await?;
        assert!(repo.commit_shared_channel(&plan).await?);
        assert_eq!(
            plan.current,
            repo.plan_shared_channel(
                &viewer,
                def.id,
                SharedChannelChange::Start
            )
            .await?
            .current
        );
        sharing
            .set_channel(
                def.id,
                access(settings.revision, Some(ChannelProgress::Individual)),
            )
            .await?;
        let follower = Uuid::now_v7();
        let start = PersonalChannelCommand::Start { channel_id: def.id };
        let own = cmd(&repo, guest, follower, &def, start.clone())
            .await?
            .directive
            .unwrap();
        cmd(
            &repo,
            guest,
            follower,
            &def,
            PersonalChannelCommand::Exit {
                observation: Some(observation(own, 27_000, 1)),
            },
        )
        .await?;
        let saved = repo.personal_session(guest, def.id, negotiation()).await?;
        assert_eq!(saved.position_ms, 27_000);
        let device = Uuid::now_v7();
        let ticket = cmd(&repo, author, device, &def, start)
            .await?
            .directive
            .unwrap();
        let current = repo
            .channel_programme_for(&host, device, def.id, &viewer)
            .await?
            .unwrap();
        assert_eq!(
            current.record_history,
            policy == ChannelProgressPolicy::Ordinary
        );
        let before = ordinary(&pool, guest).await?;
        cmd(
            &repo,
            author,
            device,
            &def,
            PersonalChannelCommand::Pause {
                observation: observation(ticket.clone(), 90_000, 1),
            },
        )
        .await?;
        let paused = repo
            .channel_programme_for(&host, device, def.id, &viewer)
            .await?
            .unwrap();
        assert_eq!(paused, current);
        let resumed = cmd(
            &repo,
            author,
            device,
            &def,
            PersonalChannelCommand::ResumeRetained { ticket },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(resumed.ticket.resume_position_ms, 90_000);
        let playing = repo
            .channel_programme_for(&host, device, def.id, &viewer)
            .await?
            .unwrap();
        assert_eq!(paused, playing);
        let binding = db
            .begin_channel_screen_authorized(
                &viewer,
                follower,
                &BeginOrdinaryViewingRequest {
                    command_id: Uuid::now_v7(),
                    media_id: playing.media_id,
                    intent: OrdinaryViewingStartIntent::Resume,
                    resume_viewing_id: None,
                },
                ChannelScreen {
                    private_room: None,
                    channel: def.id,
                    shared: false,
                    occurrence: playing.occurrence_id,
                    record_history: playing.record_history,
                },
            )
            .await?;
        db.observe_party_viewing_authorized(
            &viewer,
            follower,
            binding.viewing_id,
            &OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                expected_viewing_revision: binding.revision,
                binding,
                local_engine_generation: 2,
                event_sequence: 1,
                position_ms: 110_000,
                duration_ms: Some(600_000),
                terminal: OrdinaryViewingTerminal::Stop,
            },
            playing.occurrence_id,
        )
        .await?;
        let after = repo.personal_session(guest, def.id, negotiation()).await?;
        assert_eq!(
            (after.id, after.position_ms, after.revision),
            (saved.id, 27_000, saved.revision)
        );
        assert_eq!(after.current_turn, saved.current_turn);
        if playing.record_history {
            assert_ne!(ordinary(&pool, guest).await?, before);
            let state =
                history.get_user_watch_state_authorized(&viewer).await?;
            assert_eq!(
                state
                    .get_by_media_id(playing.media_id.as_uuid())
                    .unwrap()
                    .position,
                110.
            );
        } else {
            assert_eq!(ordinary(&pool, guest).await?, before);
        }
        let back = cmd(
            &repo,
            guest,
            follower,
            &def,
            PersonalChannelCommand::Resume { channel_id: def.id },
        )
        .await?
        .directive
        .unwrap();
        assert_eq!(back.ticket.resume_position_ms, 27_000);
        cmd(
            &repo,
            guest,
            follower,
            &def,
            PersonalChannelCommand::Exit { observation: None },
        )
        .await?;
        cmd(
            &repo,
            author,
            device,
            &def,
            PersonalChannelCommand::Exit {
                observation: Some(observation(resumed, 113_000, 1)),
            },
        )
        .await?;
        assert!(
            repo.channel_programme_for(&host, device, def.id, &viewer)
                .await?
                .is_none()
        );
    }
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn one_unresolved_channel_does_not_withhold_the_guide(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let mut channels = Vec::new();
    for _ in 0..2 {
        let show = series(&pool, 3).await?;
        let source =
            standalone(show.media, ChannelProgressPolicy::Ordinary, None);
        let channel =
            create(&repo, user, vec![source], TurnLength::OneItem).await?;
        channels.push((channel, show));
    }
    let (broken, show) = &channels[0];
    // A rematch can leave the episodes under their former identity.
    for table in ["season_references", "episode_references"] {
        sqlx::query(&format!("UPDATE {table} SET tmdb_series_id=tmdb_series_id+1 WHERE series_id=$1"))
            .bind(show.media.as_uuid()).execute(&pool).await?;
    }
    let error = repo
        .personal_session(user, broken.id, negotiation())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("channel_source_identity_unavailable"),
        "{error}"
    );

    let listed = repo.list_negotiated(user, negotiation()).await?;
    assert_eq!(
        listed,
        channels
            .iter()
            .map(|(channel, _)| ChannelDocument::Personal(channel.clone()))
            .collect::<Vec<_>>()
    );
    let sessions = repo.mode_negotiated(user, negotiation()).await?.sessions;
    assert_eq!(sessions.len(), 2);
    for (session, (channel, _)) in sessions.iter().zip(&channels) {
        let ChannelSessionDocument::Personal(session) = session else {
            panic!("expected a personal channel")
        };
        assert_eq!(session.channel_id, channel.id);
        assert_eq!(session.future.stale, channel.id == broken.id);
        assert_eq!(session.future.turns.is_empty(), channel.id == broken.id);
    }
    Ok(())
}

/// Every source read has a five second statement deadline.
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_long_watch_history_does_not_time_out_the_guide(
    pool: PgPool,
) -> Result<()> {
    let (user, _) = user(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let show = series(&pool, 600).await?;
    // Alternate the two recorded identities: the title and its file.
    for number in 2..=8 {
        let other = series(&pool, 600).await?;
        sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) SELECT $1,CASE WHEN episode_number%2=0 THEN id ELSE file_id END,3,$3 FROM episode_references WHERE series_id=$2")
            .bind(user).bind(other.media.as_uuid()).bind(number).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) SELECT $1,CASE WHEN episode_number%2=0 THEN id ELSE file_id END,3,1 FROM episode_references WHERE series_id=$2 AND episode_number<=100")
        .bind(user).bind(show.media.as_uuid()).execute(&pool).await?;
    // Reviewed links share a watched mark between releases. Their keys are
    // derived from the whole library, so reading them per episode is slow.
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL session_replication_role=replica")
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched) SELECT $1,'v1:tmdb:episode:'||tmdb_series_id||':1:'||episode_number,true FROM episode_references WHERE series_id<>$2 AND episode_number<=50")
        .bind(user).bind(show.media.as_uuid()).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO reviewed_watch_links(library_id,subject_id,item_id,source_key,target_key,episode_id,label,destination) SELECT $1,series_id,id,'v1:local:episode:'||row_number() OVER (ORDER BY id)||':1:1','v1:tmdb:episode:'||tmdb_series_id||':1:'||episode_number,1,'Release','Episode' FROM episode_references WHERE series_id<>$2 AND episode_number<=50")
        .bind(lib().0).bind(show.media.as_uuid()).execute(&mut *tx).await?;
    tx.commit().await?;
    sqlx::query("ANALYZE").execute(&pool).await?;
    let source = standalone(show.media, ChannelProgressPolicy::Ordinary, None);
    create(&repo, user, vec![source], TurnLength::OneItem).await?;

    assert_eq!(repo.list_negotiated(user, negotiation()).await?.len(), 1);
    let sessions = repo.mode_negotiated(user, negotiation()).await?.sessions;
    let [ChannelSessionDocument::Personal(session)] = sessions.as_slice()
    else {
        panic!("expected one personal channel")
    };
    assert!(!session.future.stale);
    assert_eq!(
        session.future.turns[0].items[0].media_id, show.episodes[100],
        "both kinds of completion are skipped"
    );
    Ok(())
}
