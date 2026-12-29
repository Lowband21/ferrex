//! Real negotiated HTTP handlers over task-local PostgreSQL. Client revisions
//! always come from responses; no repository read repairs a command sequence.
use anyhow::{Result, bail};
use axum::{Router, http::StatusCode};
use axum_test::{TestResponse, TestServer};
use ferrex_core::{api::types::channels::*, domain::watch::*};
use ferrex_model::{EpisodeID, LibraryId, MediaID, SeriesID};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;
mod common;

const COMMAND: &str = "/api/v1/channel-mode/commands?personal_channels_version=1&collection_source_version=1";
const NEGOTIATED: &str =
    "personal_channels_version=1&collection_source_version=1";
fn data<T: DeserializeOwned>(response: TestResponse) -> Result<T> {
    assert_eq!(
        response.status_code(),
        StatusCode::OK,
        "{}",
        response.text()
    );
    Ok(serde_json::from_value(
        response.json::<Value>()["data"].clone(),
    )?)
}
fn personal(response: TestResponse) -> Result<PersonalChannelCommandResponse> {
    let value: NegotiatedChannelCommandResponse = data(response)?;
    Ok(PersonalChannelCommandResponse {
        mode: value.mode,
        session: match value.session {
            Some(ChannelSessionDocument::Personal(s)) => Some(s),
            None => None,
            _ => bail!("expected personal session"),
        },
        directive: match value.directive {
            Some(ChannelPlaybackDirective::Personal(t)) => Some(t),
            None => None,
            _ => bail!("expected personal directive"),
        },
        receipt: value.receipt,
    })
}
struct Fixture {
    pool: PgPool,
    server: TestServer,
    _state: AppState,
    _tempdir: TempDir,
    owner: Uuid,
    device: Uuid,
    token: String,
    definition: PersonalChannelDefinitionV2,
    episodes: Vec<MediaID>,
}
impl Fixture {
    async fn new(
        pool: PgPool,
        count: u16,
        length: TurnLength,
        second: bool,
    ) -> Result<Self> {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .try_init();
        let app =
            common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
                .await?;
        let (router, state, tempdir) = app.into_parts();
        let router: Router<()> = router.with_state(state.clone());
        let server = TestServer::builder()
            .http_transport()
            .build(router.into_make_service_with_connect_info::<SocketAddr>())
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let owner = Uuid::now_v7();
        sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Reliability fixture')")
            .bind(owner).bind(format!("usability-a-{owner}")).execute(&pool).await?;
        sqlx::query(
            "INSERT INTO user_credentials(user_id,password_hash) VALUES($1,$2)",
        )
        .bind(owner)
        .bind(
            state
                .auth_crypto()
                .hash_password("isolated-reliability-fixture-only")?,
        )
        .execute(&pool)
        .await?;
        let device_session = Uuid::now_v7();
        let device = Uuid::now_v7();
        sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Reliability fixture','trusted',$2,now()+interval '1 day',$4)")
            .bind(device_session).bind(owner).bind(device_session.simple().to_string().repeat(2))
            .bind(json!({"device_id":device})).execute(&pool).await?;
        let token = Uuid::now_v7().to_string();
        sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
            .bind(Uuid::now_v7()).bind(owner).bind(device_session).bind(state.auth_crypto().hash_token(&token)).execute(&pool).await?;
        let (series, episodes) = seed_series(&pool, count).await?;
        let mut sources = vec![source(series)];
        if second {
            sources.push(source(seed_series(&pool, count).await?.0));
        }
        let preview: PersonalChannelPreviewV2 = data(
            server
                .post(&format!(
                    "/api/v1/channels/personal-preview?{NEGOTIATED}"
                ))
                .add_header("authorization", format!("Bearer {token}"))
                .json(&PersonalChannelPreviewRequest {
                    channel_id: None,
                    expected_definition_revision: None,
                    draft: PersonalChannelDraft {
                        title: "Reliability fixture".into(),
                        source_order: SourceOrder::Ordered,
                        turn_length: length,
                        sources,
                    },
                })
                .await,
        )?;
        let definition = data(
            server
                .post(&format!("/api/v1/channels?{NEGOTIATED}"))
                .add_header("authorization", format!("Bearer {token}"))
                .json(&SaveChannelRequest {
                    preview_id: preview.preview_id,
                    command_id: Uuid::now_v7(),
                })
                .await, // Save uses the negotiated tagged document, unlike personal preview.
        )?;
        let definition = match definition {
            ChannelDocument::Personal(d) => d,
            _ => bail!("expected personal definition"),
        };
        Ok(Self {
            pool,
            server,
            _state: state,
            _tempdir: tempdir,
            owner,
            device,
            token,
            definition,
            episodes,
        })
    }
    fn request(
        &self,
        previous: &PersonalChannelCommandResponse,
        command: PersonalChannelCommand,
    ) -> PersonalChannelCommandRequest {
        PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(),
            expected_mode_revision: previous.mode.revision,
            expected_session_revision: previous
                .session
                .as_ref()
                .map(|s| s.revision),
            expected_definition_revision: Some(self.definition.revision),
            device_id: self.device,
            command,
        }
    }
    async fn send(
        &self,
        request: &PersonalChannelCommandRequest,
    ) -> TestResponse {
        self.server
            .post(COMMAND)
            .add_header("authorization", format!("Bearer {}", self.token))
            .json(request)
            .await
    }
    async fn command(
        &self,
        previous: &PersonalChannelCommandResponse,
        command: PersonalChannelCommand,
    ) -> Result<PersonalChannelCommandResponse> {
        personal(self.send(&self.request(previous, command)).await)
    }
    async fn start(&self) -> Result<PersonalChannelCommandResponse> {
        let mode: NegotiatedChannelModeResponse = data(
            self.server
                .get(&format!("/api/v1/channel-mode?{NEGOTIATED}"))
                .add_header("authorization", format!("Bearer {}", self.token))
                .await,
        )?;
        let session = mode
            .sessions
            .into_iter()
            .find_map(|s| match s {
                ChannelSessionDocument::Personal(s)
                    if s.channel_id == self.definition.id =>
                {
                    Some(s)
                }
                _ => None,
            })
            .unwrap();
        personal(
            self.send(&PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                expected_mode_revision: mode.mode.revision,
                expected_session_revision: Some(session.revision),
                expected_definition_revision: Some(self.definition.revision),
                device_id: self.device,
                command: PersonalChannelCommand::Start {
                    channel_id: self.definition.id,
                },
            })
            .await,
        )
    }
    async fn count(&self) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'").bind(self.owner).fetch_one(&self.pool).await?)
    }
}
async fn another_device(f: &Fixture) -> Result<(Uuid, String)> {
    let next_device = Uuid::now_v7();
    let device_session = Uuid::now_v7();
    let next_token = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO auth_device_sessions(id,user_id,device_fingerprint,device_name,status,first_authenticated_by,trusted_until,metadata) VALUES($1,$2,$3,'Takeover destination','trusted',$2,now()+interval '1 day',$4)")
        .bind(device_session).bind(f.owner).bind(device_session.simple().to_string().repeat(2))
        .bind(json!({"device_id":next_device})).execute(&f.pool).await?;
    sqlx::query("INSERT INTO auth_sessions(id,user_id,device_session_id,session_token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '1 hour')")
        .bind(Uuid::now_v7()).bind(f.owner).bind(device_session).bind(f._state.auth_crypto().hash_token(&next_token)).execute(&f.pool).await?;
    Ok((next_device, next_token))
}

fn source(series: MediaID) -> SourceEntry {
    SourceEntry {
        source_id: Uuid::now_v7(),
        source: PersonalChannelSource::Series { media_id: series },
        collection_processing: CollectionProcessing::AfterEpisode,
        progress_policy: ChannelProgressPolicy::Ordinary,
        independent_start: None,
        caught_up: CaughtUpBehavior::Wait,
    }
}
async fn seed_series(
    pool: &PgPool,
    count: u16,
) -> Result<(MediaID, Vec<MediaID>)> {
    let library =
        LibraryId(Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")?);
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Reliability library','tvshows',ARRAY['/fixture']) ON CONFLICT(id) DO NOTHING").bind(library.0).execute(pool).await?;
    let series = Uuid::now_v7();
    let season = Uuid::now_v7();
    let tmdb = (series.as_u128() % 1_000_000_000 + 1) as i64;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Reliability series')").bind(series).bind(library.0).bind(tmdb).execute(pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(season).bind(series).bind(tmdb).bind(library.0).execute(pool).await?;
    let mut episodes = Vec::new();
    for n in 1..=count {
        let id = Uuid::now_v7();
        let file = Uuid::now_v7();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'reliability.mkv',100)").bind(file).bind(library.0).bind(id).bind(format!("/fixture/{id}.mkv")).execute(pool).await?;
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,$6)").bind(id).bind(series).bind(season).bind(file).bind(n as i16).bind(tmdb).execute(pool).await?;
        sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,runtime) VALUES($1,$2,$3,10)").bind(id).bind(tmdb*1000+i64::from(n)).bind(format!("Episode {n}")).execute(pool).await?;
        episodes.push(MediaID::Episode(EpisodeID(id)));
    }
    Ok((MediaID::Series(SeriesID(series)), episodes))
}
fn sample(
    ticket: PersonalChannelPlaybackTicket,
    position: u64,
    sequence: u64,
) -> PersonalChannelPlaybackObservation {
    PersonalChannelPlaybackObservation {
        ticket,
        local_engine_generation: 1,
        event_sequence: sequence,
        position_ms: position,
        duration_ms: Some(600_000),
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn response_revisions_drive_checkpoints_eof_clamp_and_occurrence_retries(
    pool: PgPool,
) -> Result<()> {
    let f =
        Fixture::new(pool, 60, TurnLength::EpisodeCount { episodes: 3 }, true)
            .await?;
    let mut state = f.start().await?;
    assert_eq!(
        state
            .session
            .as_ref()
            .unwrap()
            .future
            .turns
            .iter()
            .map(|t| t.items.len())
            .sum::<usize>(),
        50
    );
    let scheduler = state.session.as_ref().unwrap().scheduler_revision;
    let future = state.session.as_ref().unwrap().future.clone();
    let ticket = state.directive.clone().unwrap();
    let mut worst = Duration::ZERO;
    for seq in 1..=10 {
        let at = Instant::now();
        state = f
            .command(
                &state,
                PersonalChannelCommand::Checkpoint {
                    observation: sample(ticket.clone(), seq * 1000, seq),
                },
            )
            .await?;
        worst = worst.max(at.elapsed());
        assert_eq!(
            state.session.as_ref().unwrap().scheduler_revision,
            scheduler
        );
        assert_eq!(state.session.as_ref().unwrap().future, future);
    }
    assert!(
        worst < Duration::from_secs(2),
        "50-item Checkpoint latency {worst:?}"
    );
    let mut complete = f.request(
        &state,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            observation: sample(ticket, 600_000, 11),
            reason: PersonalCompletionReason::Eof,
        },
    );
    // Completing the stored committed item never adopts/rejects the client's definition.
    complete.expected_definition_revision = Some(999);
    state = personal(f.send(&complete).await)?;
    assert_eq!(
        state.directive.as_ref().unwrap().ticket.media_id,
        f.episodes[1]
    );
    let second = state.directive.clone().unwrap();
    state = f
        .command(
            &state,
            PersonalChannelCommand::CompleteItem {
                ticket: second.clone(),
                observation: sample(second.clone(), 600_025, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?;
    assert_eq!(
        state.directive.as_ref().unwrap().ticket.media_id,
        f.episodes[2]
    );
    let after = state.directive.clone();
    let revisions = (
        state.mode.revision,
        state.session.as_ref().unwrap().revision,
    );
    for same_id in [true, false] {
        if !same_id {
            complete.command_id = Uuid::now_v7();
        }
        state = personal(f.send(&complete).await)?;
        assert_eq!(state.directive, after);
        assert_eq!(
            (
                state.mode.revision,
                state.session.as_ref().unwrap().revision
            ),
            revisions
        );
    }
    let position: i64=sqlx::query_scalar("SELECT position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(second.viewing_binding.viewing_id).fetch_one(&f.pool).await?;
    assert_eq!(position, 600_000);
    assert_eq!(f.count().await?, 2);
    let mut skip = f.request(
        &state,
        PersonalChannelCommand::SkipTurn {
            ticket: after.unwrap(),
            observation: None,
        },
    );
    skip.expected_definition_revision = Some(999);
    let next = personal(f.send(&skip).await)?;
    assert_ne!(
        next.directive.as_ref().unwrap().viewing_binding.source_id,
        second.viewing_binding.source_id
    );
    for same_id in [true, false] {
        if !same_id {
            skip.command_id = Uuid::now_v7();
        }
        let retry = personal(f.send(&skip).await)?;
        assert_eq!(retry.directive, next.directive);
        assert_eq!(retry.mode, next.mode);
    }
    assert_eq!(f.count().await?, 2, "Skip cannot add completion");
    eprintln!("A Checkpoint 50-item forecast worst HTTP latency: {worst:?}");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn near_end_pause_resume_finishes_once_and_delivers_next(
    pool: PgPool,
) -> Result<()> {
    let f =
        Fixture::new(pool, 4, TurnLength::EpisodeCount { episodes: 3 }, false)
            .await?;
    let state = f.start().await?;
    let ticket = state.directive.clone().unwrap();
    let scheduler = state.session.as_ref().unwrap().scheduler_revision;
    let paused = f
        .command(
            &state,
            PersonalChannelCommand::Pause {
                observation: sample(ticket.clone(), 595_500, 1),
            },
        )
        .await?;
    assert_eq!(
        paused.session.as_ref().unwrap().scheduler_revision,
        scheduler
    );
    let resumed = f
        .command(
            &paused,
            PersonalChannelCommand::Resume {
                channel_id: f.definition.id,
            },
        )
        .await?;
    assert_eq!(
        resumed.directive.as_ref().unwrap().ticket.media_id,
        f.episodes[1]
    );
    assert_eq!(f.count().await?, 1);
    let late = f.request(
        &paused,
        PersonalChannelCommand::CompleteItem {
            ticket: ticket.clone(),
            observation: sample(ticket, 600_025, 2),
            reason: PersonalCompletionReason::Eof,
        },
    );
    let reconciled = personal(f.send(&late).await)?;
    assert_eq!(
        reconciled.directive, resumed.directive,
        "a late EOF after server Resume advancement is occurrence-idempotent"
    );
    assert_eq!(reconciled.mode, resumed.mode);
    assert_eq!(f.count().await?, 1);

    // 99% with more than five seconds left exercises the other resume bound.
    let mut observation =
        sample(resumed.directive.clone().unwrap(), 3_565_000, 1);
    observation.duration_ms = Some(3_600_000);
    let paused = f
        .command(&resumed, PersonalChannelCommand::Pause { observation })
        .await?;
    let resumed = f
        .command(
            &paused,
            PersonalChannelCommand::Resume {
                channel_id: f.definition.id,
            },
        )
        .await?;
    assert_eq!(
        resumed.directive.as_ref().unwrap().ticket.media_id,
        f.episodes[2]
    );
    assert_eq!(f.count().await?, 2);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn concurrent_checkpoint_skip_and_ordinary_observation_do_not_return_5xx(
    pool: PgPool,
) -> Result<()> {
    let f =
        Fixture::new(pool, 6, TurnLength::EpisodeCount { episodes: 2 }, true)
            .await?;
    let state = f.start().await?;
    let ticket = state.directive.clone().unwrap();
    let checkpoint = f.request(
        &state,
        PersonalChannelCommand::Checkpoint {
            observation: sample(ticket.clone(), 1000, 1),
        },
    );
    let skip = f.request(
        &state,
        PersonalChannelCommand::SkipTurn {
            ticket,
            observation: None,
        },
    );
    // Force both request snapshots to overlap a committed watch-account update.
    let mut lock = f.pool.begin().await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET sequence=sequence+1 WHERE account_id=$1").bind(f.owner).execute(&mut *lock).await?;
    let unlock = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        lock.commit().await
    });
    let (a, b) = tokio::join!(f.send(&checkpoint), f.send(&skip));
    unlock.await??;
    for r in [&a, &b] {
        assert!(
            r.status_code().is_success()
                || r.status_code() == StatusCode::CONFLICT,
            "{} {}",
            r.status_code(),
            r.text()
        );
    }
    assert!(a.status_code().is_success() || b.status_code().is_success());
    let mut state = if b.status_code().is_success() {
        personal(b)?
    } else {
        personal(a)?
    };
    let binding: OrdinaryViewingBinding = data(
        f.server
            .post("/api/v1/watch/viewings")
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: f.episodes[5],
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            })
            .await,
    )?;
    let ordinary = OrdinaryViewingObservationRequest {
        command_id: Uuid::now_v7(),
        binding: binding.clone(),
        local_engine_generation: 1,
        event_sequence: 1,
        position_ms: 2000,
        duration_ms: Some(600_000),
        terminal: OrdinaryViewingTerminal::Heartbeat,
        expected_viewing_revision: binding.revision,
    };
    let checkpoint = f.request(
        &state,
        PersonalChannelCommand::Checkpoint {
            observation: sample(
                state
                    .directive
                    .clone()
                    .or_else(|| {
                        state.session.as_ref().and_then(|s| s.ticket.clone())
                    })
                    .unwrap(),
                2000,
                2,
            ),
        },
    );
    let mut lock = f.pool.begin().await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET sequence=sequence+1 WHERE account_id=$1").bind(f.owner).execute(&mut *lock).await?;
    let unlock = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        lock.commit().await
    });
    let request = f
        .server
        .post(&format!(
            "/api/v1/watch/viewings/{}/observations",
            binding.viewing_id
        ))
        .add_header("authorization", format!("Bearer {}", f.token))
        .json(&ordinary);
    let (a, b) = tokio::join!(f.send(&checkpoint), request);
    unlock.await??;
    state = personal(a)?;
    let receipt: OrdinaryViewingReceipt = data(b)?;
    assert_eq!(receipt.accepted_event_sequence, 1);
    let receipt: OrdinaryViewingReceipt = data(
        f.server
            .post(&format!(
                "/api/v1/watch/viewings/{}/observations",
                binding.viewing_id
            ))
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                local_engine_generation: 1,
                event_sequence: 2,
                position_ms: 600_025,
                duration_ms: Some(600_000),
                terminal: OrdinaryViewingTerminal::Eof,
                expected_viewing_revision: receipt.viewing_revision,
            })
            .await,
    )?;
    assert!(receipt.playback_closed);
    let position: i64=sqlx::query_scalar("SELECT position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(binding.viewing_id).fetch_one(&f.pool).await?;
    assert_eq!(position, 600_000);

    assert_eq!(state.session.as_ref().unwrap().position_ms, 2000);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn disclosure_retains_valid_siblings_and_failed_next_has_notice_and_recovery(
    pool: PgPool,
) -> Result<()> {
    let f =
        Fixture::new(pool, 5, TurnLength::EpisodeCount { episodes: 3 }, true)
            .await?;
    let state = f.start().await?;
    let original = state
        .session
        .as_ref()
        .unwrap()
        .current_turn
        .clone()
        .unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(f.episodes[1].as_uuid())
        .execute(&f.pool)
        .await?;
    let session: ChannelSessionDocument = data(
        f.server
            .get(&format!(
                "/api/v1/channels/{}/session?{NEGOTIATED}",
                f.definition.id
            ))
            .add_header("authorization", format!("Bearer {}", f.token))
            .await,
    )?;
    let ChannelSessionDocument::Personal(session) = session else {
        bail!("expected negotiated personal session");
    };
    let turn = session.current_turn.as_ref().unwrap();
    assert_eq!(turn.items.len(), 3);
    assert_eq!(turn.items[0], original.items[0]);
    assert_eq!(turn.items[2], original.items[2]);
    assert_eq!(turn.items[1].occurrence_id, original.items[1].occurrence_id);
    assert_eq!(turn.items[1].title, "Unavailable item");
    assert_eq!(turn.items[1].duration_ms, None);
    assert_eq!(turn.items[1].initial_position_ms, 0);
    assert_eq!(
        turn.items[1].notice.as_ref().unwrap().code,
        "channel_item_unavailable"
    );
    let ticket = state.directive.clone().unwrap();
    let response = f
        .command(
            &state,
            PersonalChannelCommand::CompleteItem {
                ticket: ticket.clone(),
                observation: sample(ticket, 600_025, 1),
                reason: PersonalCompletionReason::Eof,
            },
        )
        .await?;
    let session = response.session.as_ref().unwrap();
    assert_eq!(session.status, PersonalSessionStatus::NeedsAttention);
    assert!(response.directive.is_none());
    assert!(
        session
            .future
            .notices
            .iter()
            .any(|n| n.code == "channel_next_selection_failed")
    );
    assert_eq!(session.current_turn.as_ref().unwrap().items.len(), 3);
    let scope = session
        .ticket
        .clone()
        .expect("recovery must retain a scoped non-executable ticket");
    let skipped = f
        .command(
            &response,
            PersonalChannelCommand::SkipTurn {
                ticket: scope,
                observation: None,
            },
        )
        .await?;
    assert!(
        skipped.directive.is_some(),
        "Skip must remain usable after failed next resolution"
    );
    assert_eq!(f.count().await?, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn known_retry_budget_is_503_rejected_and_bad_bounds_stay_400(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(pool, 4, TurnLength::OneItem, false).await?;
    let state = f.start().await?;
    let ticket = state.directive.clone().unwrap();
    let bad = f.request(
        &state,
        PersonalChannelCommand::Checkpoint {
            observation: sample(ticket.clone(), 600_025, 1),
        },
    );
    let r = f.send(&bad).await;
    assert_eq!(r.status_code(), StatusCode::BAD_REQUEST, "{}", r.text());
    assert_eq!(
        r.json::<Value>()["error"]["code"],
        "watch_observation_bounds"
    );
    let bad = f.request(
        &state,
        PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: Some(sample(ticket.clone(), 600_025, 1)),
        },
    );
    assert_eq!(f.send(&bad).await.status_code(), StatusCode::BAD_REQUEST);
    sqlx::query("CREATE FUNCTION fail_channel_retry_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'serialization fixture' USING ERRCODE='40001'; END $$").execute(&f.pool).await?;
    sqlx::query("CREATE TRIGGER fail_channel_retry_fixture BEFORE UPDATE ON channel_modes FOR EACH ROW EXECUTE FUNCTION fail_channel_retry_fixture()").execute(&f.pool).await?;
    let request = f.request(
        &state,
        PersonalChannelCommand::Checkpoint {
            observation: sample(ticket, 1000, 1),
        },
    );
    let r = f.send(&request).await;
    assert_eq!(
        r.status_code(),
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        r.text()
    );
    assert_eq!(r.json::<Value>()["error"]["code"], "channel_retry");
    assert_eq!(r.json::<Value>()["error"]["delivery"], "rejected");
    assert_eq!(f.count().await?, 0);
    let position: Value=sqlx::query_scalar("SELECT document #> '{session,position_ms}' FROM channels WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(f.definition.id).fetch_one(&f.pool).await?;
    assert_eq!(position, json!(0));
    // The identified ordinary handler uses the same definite-rejection envelope.
    let binding: OrdinaryViewingBinding = data(
        f.server
            .post("/api/v1/watch/viewings")
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: f.episodes[3],
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            })
            .await,
    )?;
    sqlx::query("CREATE FUNCTION fail_watch_retry_fixture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'deadlock fixture' USING ERRCODE='40P01'; END $$").execute(&f.pool).await?;
    sqlx::query("CREATE TRIGGER fail_watch_retry_fixture BEFORE UPDATE ON watch_viewings FOR EACH ROW EXECUTE FUNCTION fail_watch_retry_fixture()").execute(&f.pool).await?;
    let r = f
        .server
        .post(&format!(
            "/api/v1/watch/viewings/{}/observations",
            binding.viewing_id
        ))
        .add_header("authorization", format!("Bearer {}", f.token))
        .json(&OrdinaryViewingObservationRequest {
            command_id: Uuid::now_v7(),
            binding: binding.clone(),
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms: 1000,
            duration_ms: Some(600_000),
            terminal: OrdinaryViewingTerminal::Heartbeat,
            expected_viewing_revision: binding.revision,
        })
        .await;
    assert_eq!(
        r.status_code(),
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        r.text()
    );
    assert_eq!(r.json::<Value>()["error"]["code"], "watch_retry");
    assert_eq!(r.json::<Value>()["error"]["delivery"], "rejected");
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_watch_progress WHERE user_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&f.pool)
    .await?;
    assert_eq!(
        rows, 0,
        "exhausted transactions must roll back ordinary progress too"
    );

    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn negotiated_finite_advance_replays_current_directive_without_second_advance(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(pool, 4, TurnLength::OneItem, false).await?;
    let preview: ChannelPreview = data(
        f.server
            .post("/api/v1/channels/preview")
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&ChannelPreviewRequest {
                title: "Finite reliability".into(),
                library_id: LibraryId(Uuid::parse_str(
                    "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                )?),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: f.episodes[..3].to_vec(),
                },
                policy: ChannelPolicy::default(),
            })
            .await,
    )?;
    let definition: ChannelDocument = data(
        f.server
            .post(&format!("/api/v1/channels?{NEGOTIATED}"))
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            })
            .await,
    )?;
    let ChannelDocument::Finite(definition) = definition else {
        bail!("expected finite");
    };
    let mode: NegotiatedChannelModeResponse = data(
        f.server
            .get(&format!("/api/v1/channel-mode?{NEGOTIATED}"))
            .add_header("authorization", format!("Bearer {}", f.token))
            .await,
    )?;
    let session = mode
        .sessions
        .into_iter()
        .find_map(|s| match s {
            ChannelSessionDocument::Finite(s)
                if s.channel_id == definition.id =>
            {
                Some(s)
            }
            _ => None,
        })
        .unwrap();
    let mut request = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode.mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: Some(definition.revision),
        device_id: f.device,
        command: ChannelCommand::Start {
            channel_id: definition.id,
        },
    };
    let start: NegotiatedChannelCommandResponse = data(
        f.server
            .post(COMMAND)
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&request)
            .await,
    )?;
    let Some(ChannelPlaybackDirective::Finite(ticket)) = start.directive else {
        bail!("expected finite directive");
    };
    request = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: start.mode.revision,
        expected_session_revision: start.receipt.session_revision,
        expected_definition_revision: Some(999),
        device_id: f.device,
        command: ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(ChannelPlaybackObservation {
                ticket,
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 600_025,
                duration_ms: Some(600_000),
            }),
        },
    };
    let advanced: NegotiatedChannelCommandResponse = data(
        f.server
            .post(COMMAND)
            .add_header("authorization", format!("Bearer {}", f.token))
            .json(&request)
            .await,
    )?;
    let Some(ChannelSessionDocument::Finite(session)) = &advanced.session
    else {
        bail!("expected finite session");
    };
    assert_eq!(session.cursor, 1);
    for same_id in [true, false] {
        if !same_id {
            request.command_id = Uuid::now_v7();
        }
        let retry: NegotiatedChannelCommandResponse = data(
            f.server
                .post(COMMAND)
                .add_header("authorization", format!("Bearer {}", f.token))
                .json(&request)
                .await,
        )?;
        assert_eq!(retry.mode, advanced.mode);
        assert_eq!(retry.session, advanced.session);
        assert_eq!(retry.directive, advanced.directive);
    }
    assert_eq!(f.count().await?, 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn precondition_errors_keep_distinct_codes_and_command_reuse_is_canonical(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(pool, 3, TurnLength::OneItem, false).await?;
    let start = f.start().await?;
    let ticket = start.directive.clone().unwrap();
    let request = f.request(
        &start,
        PersonalChannelCommand::Checkpoint {
            observation: sample(ticket.clone(), 1000, 1),
        },
    );
    let state = personal(f.send(&request).await)?;
    let mut reused = request.clone();
    reused.command = PersonalChannelCommand::Checkpoint {
        observation: sample(ticket.clone(), 2000, 2),
    };
    let r = f.send(&reused).await;
    assert_eq!(r.status_code(), StatusCode::CONFLICT);
    assert_eq!(r.json::<Value>()["error"]["code"], "command_id_reused");
    let duplicate = f.request(
        &state,
        PersonalChannelCommand::Checkpoint {
            observation: sample(ticket.clone(), 1000, 1),
        },
    );
    let mut wrong_mode = duplicate.clone();
    wrong_mode.command_id = Uuid::now_v7();
    wrong_mode.expected_mode_revision = 0;
    let mut wrong_session = duplicate.clone();
    wrong_session.command_id = Uuid::now_v7();
    wrong_session.expected_session_revision = Some(0);
    let mut stale = ticket.clone();
    stale.ticket.directive_id = Uuid::now_v7();
    let stale = f.request(
        &state,
        PersonalChannelCommand::Checkpoint {
            observation: sample(stale, 2000, 2),
        },
    );
    for (request, code) in [
        (duplicate, "watch_duplicate_observation"),
        (wrong_mode, "channel_mode_revision_changed"),
        (wrong_session, "channel_session_revision_changed"),
        (stale, "channel_stale_ticket"),
    ] {
        let r = f.send(&request).await;
        assert_eq!(r.status_code(), StatusCode::CONFLICT, "{}", r.text());
        assert_eq!(r.json::<Value>()["error"]["code"], code);
        assert_eq!(r.json::<Value>()["error"]["delivery"], "rejected");
    }
    assert_eq!(f.count().await?, 0);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn explicit_takeover_http_preserves_cursor_and_fences_previous_device(
    pool: PgPool,
) -> Result<()> {
    let f = Fixture::new(pool, 3, TurnLength::OneItem, false).await?;
    let capabilities: ChannelCapabilities = data(
        f.server
            .get("/api/v1/channels/capabilities")
            .add_header("authorization", format!("Bearer {}", f.token))
            .await,
    )?;
    assert!(capabilities.takeover_supported);
    let started = f.start().await?;
    let previous = started.directive.clone().unwrap();
    let saved = f
        .command(
            &started,
            PersonalChannelCommand::Checkpoint {
                observation: sample(previous.clone(), 123_000, 1),
            },
        )
        .await?;
    let (next_device, next_token) = another_device(&f).await?;
    let mut request = f.request(
        &saved,
        PersonalChannelCommand::Resume {
            channel_id: f.definition.id,
        },
    );
    request.device_id = next_device;
    let refused = f
        .server
        .post(COMMAND)
        .add_header("authorization", format!("Bearer {next_token}"))
        .json(&request)
        .await;
    assert_eq!(refused.status_code(), StatusCode::CONFLICT);
    assert_eq!(
        refused.json::<Value>()["error"]["code"],
        "channel_playback_owned_by_another_device"
    );
    request.command_id = Uuid::now_v7();
    request.command = PersonalChannelCommand::TakeOver {
        channel_id: f.definition.id,
    };
    let moved = personal(
        f.server
            .post(COMMAND)
            .add_header("authorization", format!("Bearer {next_token}"))
            .json(&request)
            .await,
    )?;
    let ticket = moved.directive.as_ref().unwrap();
    assert_eq!(moved.mode.device_id, Some(next_device));
    assert_eq!(ticket.ticket.resume_position_ms, 123_000);
    assert_eq!(ticket.viewing_binding, previous.viewing_binding);
    assert_eq!(ticket.ticket.occurrence_id, previous.ticket.occurrence_id);
    assert_ne!(ticket.ticket.directive_id, previous.ticket.directive_id);
    let replay = personal(
        f.server
            .post(COMMAND)
            .add_header("authorization", format!("Bearer {next_token}"))
            .json(&request)
            .await,
    )?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive, moved.directive);
    let old = f
        .send(&f.request(
            &moved,
            PersonalChannelCommand::Checkpoint {
                observation: sample(previous, 124_000, 2),
            },
        ))
        .await;
    assert_eq!(old.status_code(), StatusCode::CONFLICT);
    assert_eq!(
        old.json::<Value>()["error"]["code"],
        "channel_playback_owned_by_another_device"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn idle_personal_play_preserves_ticketless_pause_and_cannot_steal_a_returning_player(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::repositories::channels::PostgresChannelRepository;
    let f = Fixture::new(pool.clone(), 3, TurnLength::OneItem, false).await?;
    let repo = PostgresChannelRepository::new(pool);
    let started = f.start().await?;
    let previous = started.directive.clone().unwrap();
    let channel = f.definition.id;
    let paused = f
        .command(
            &started,
            PersonalChannelCommand::Pause {
                observation: sample(previous.clone(), 123_000, 1),
            },
        )
        .await?;
    assert!(paused.session.as_ref().unwrap().ticket.is_none());
    assert!(
        repo.channel_rendering(
            f.owner,
            f.device,
            channel,
            previous.ticket.directive_id
        )
        .await?
    );
    let (device, token) = another_device(&f).await?;
    let mut claim = f.request(
        &paused,
        PersonalChannelCommand::AcquireIdle {
            channel_id: channel,
        },
    );
    claim.device_id = device;
    let send = |request: &PersonalChannelCommandRequest| {
        f.server
            .post(COMMAND)
            .add_header("authorization", format!("Bearer {token}"))
            .json(request)
    };
    let conflict = send(&claim).await;
    assert_eq!(
        conflict.status_code(),
        StatusCode::CONFLICT,
        "{}",
        conflict.text()
    );
    assert_eq!(
        conflict.json::<Value>()["error"]["code"],
        "channel_playback_owned_by_another_device"
    );
    // Simulate process death with no Exit. The private presence deadline
    // never leaks into the public mode or bumps either optimistic revision.
    sqlx::query("UPDATE channel_modes SET document=jsonb_set(document,'{renderer,until}','0') WHERE owner_id=$1")
        .bind(f.owner).execute(&f.pool).await?;
    assert!(repo.channel_presence(f.owner).await?.is_none());
    let current = f
        .server
        .get(&format!("/api/v1/channel-mode?{NEGOTIATED}"))
        .add_header("authorization", format!("Bearer {}", f.token))
        .await;
    assert!(!current.text().contains("renderer"));
    assert_eq!(
        data::<NegotiatedChannelModeResponse>(current)?.mode,
        paused.mode
    );
    claim.command_id = Uuid::now_v7();
    let acquired = personal(send(&claim).await)?;
    let ticket = acquired.directive.as_ref().unwrap();
    assert_eq!(ticket.ticket.resume_position_ms, 123_000);
    assert_eq!(ticket.viewing_binding, previous.viewing_binding);
    assert_eq!(ticket.ticket.occurrence_id, previous.ticket.occurrence_id);
    assert_ne!(ticket.ticket.directive_id, previous.ticket.directive_id);
    assert_eq!(acquired.mode.device_id, Some(device));
    let replay = personal(send(&claim).await)?;
    assert!(replay.receipt.replayed);
    assert_eq!(replay.directive, acquired.directive);
    assert_eq!(replay.mode, acquired.mode);
    assert!(
        !repo
            .channel_rendering(
                f.owner,
                f.device,
                channel,
                previous.ticket.directive_id
            )
            .await?
    );
    let late = f
        .send(&f.request(
            &paused,
            PersonalChannelCommand::Exit { observation: None },
        ))
        .await;
    assert_eq!(late.status_code(), StatusCode::CONFLICT);
    assert!(repo.channel_presence(f.owner).await?.is_some());
    assert_eq!(f.count().await?, 0);
    Ok(())
}
