//! Two deliberately short diagnostics exercise finite-program boundaries.
//! Existing typed movie/episode identities resolve through production paths;
//! these clips and lineup are not the five-item authored program or library video.
use super::*;
use ferrex_player_ui::infra::services::api::ApiService;
use ferrex_core::{
    application::channels::{channel_content_hash, channel_lineup_hash},
    player_prelude::{EpisodeLike, Media, MovieLike},
};

#[test]
#[ignore = "requires two explicit diagnostic clips, real decoder and isolated renderer/XDG"]
fn native_channel_paused_next_natural_eof_restart_stop_returns_to_guide() {
    exercise_channel_end(false);
}

#[test]
#[ignore = "requires two fast-start MP4 diagnostic clips, real decoder and isolated renderer/XDG"]
fn native_channel_truncated_stream_keeps_retry_on_the_interrupted_title() {
    exercise_channel_end(true);
}

fn exercise_channel_end(interrupted: bool) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let mut clips = [
        "FERREX_CHANNEL_DIAGNOSTIC_MOVIE",
        "FERREX_CHANNEL_DIAGNOSTIC_EPISODE",
    ]
    .map(|name| {
        PathBuf::from(
            std::env::var_os(name).expect("explicit diagnostic clip required"),
        )
    });
    let evidence = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit evidence directory"),
    );
    let evidence = if interrupted {
        evidence.join("interrupted")
    } else {
        evidence
    };
    fs::create_dir_all(&evidence).unwrap();
    if interrupted {
        // Keep the MP4 timing table but omit the tail of the actual stream.
        // Leave the supplied file untouched, including when the run fails.
        let bytes = fs::read(&clips[0]).unwrap();
        clips[0] = evidence.join("interrupted.mp4");
        fs::write(&clips[0], &bytes[..bytes.len() * 3 / 5]).unwrap();
    }
    // Use one endpoint throughout this visit. Changing the URL after
    // sign-in correctly revokes all channel drafts and receipts.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let initial = AppConfig::new(&base).with_test_stubs(true);
    let (mut state, api) = presets::channels::acceptance_fixture(&initial);
    let mut accepted = state.domains.ui.state.channels.preview.clone().unwrap();
    accepted.preview_id = uuid::Uuid::new_v4();
    accepted.request.title = "Two-item diagnostic".into();
    accepted.entries.truncate(2);
    for (index, entry) in accepted.entries.iter_mut().enumerate() {
        entry.title = if index == 0 {
            "Diagnostic A · movie resolver"
        } else {
            "Diagnostic B · episode resolver"
        }
        .into();
        entry.duration_ms = Some(8_000);
        entry.resume_position_ms = 0;
    }
    accepted.request.source = ChannelSource::Manual {
        media_ids: accepted.entries.iter().map(|e| e.media_id).collect(),
    };
    accepted.content_hash = channel_content_hash(&json!({
        "schema_version": CHANNEL_SCHEMA_VERSION,
        "request": accepted.request,
        "lineup_hash": channel_lineup_hash(&accepted.entries).unwrap(),
        "authoring_provenance": accepted.authoring_provenance,
    }))
    .unwrap();
    let owner_id = iced::futures::executor::block_on(api.fetch_current_user())
        .unwrap()
        .id;
    let channels = &mut state.domains.ui.state.channels;
    channels.mode = ChannelModeResponse::default();
    channels.definitions.clear();
    channels.selected = None;
    channels.preview = Some(accepted.clone());
    let draft = channels.draft.as_mut().unwrap();
    draft.title = accepted.request.title.clone();
    draft.items = accepted
        .entries
        .iter()
        .map(|e| (e.media_id, e.title.clone()))
        .collect();
    api.set_channel_acceptance_fixture(
        ferrex_player_ui::infra::testing::stubs::api::ChannelAcceptanceConfig {
            owner_id,
            device_id: channels.device_id,
            accepted_preview: accepted.clone(),
            definitions: vec![],
            mode: channels.mode.clone(),
        },
    )
    .unwrap();
    let mapping = accepted.entries.iter().zip(&clips).map(|(entry, clip)| {
        let media = state.domains.ui.state.repo_accessor.get(&entry.media_id).unwrap();
        let file = match media {
            Media::Movie(movie) => movie.file(),
            Media::Episode(episode) => episode.file(),
            _ => panic!("only concrete typed media"),
        };
        json!({"media_id": entry.media_id,"media_file_id": file.id,"occurrence_id":entry.occurrence_id,"stream_path":format!("/api/v1/stream/{}",file.id),"clip":clip})
    }).collect::<Vec<_>>();
    let server = ClipServer::start_sources(
        listener,
        mapping
            .iter()
            .zip(&clips)
            .map(|(m, clip)| {
                (
                    clip.clone(),
                    HashSet::from([m["stream_path"]
                        .as_str()
                        .unwrap()
                        .to_owned()]),
                )
            })
            .collect(),
    );
    fs::write(evidence.join("fixture.json"), serde_json::to_vec_pretty(&json!({
        "accepted":accepted,"mapping":mapping,"interrupted":interrupted,"boundary":"Two synthetic eight-second clips; movie and authored episode identities only, not supplied library footage or the unchanged five-item program. No injected seek, EOF, duration or position events."
    })).unwrap()).unwrap();
    assert_eq!(state.server_url, server.url);
    state.domains.player.state.volume = 0.0;
    state.domains.player.state.is_muted = true;
    api.set_playback_ticket(SYNTHETIC_TICKET);
    let started = Instant::now();
    let retained = RefCell::new(Some(state));
    let preset = Preset::new("ChannelContinuation", move || {
        (retained.borrow_mut().take().unwrap(), iced::Task::none())
    });
    let inner = app::application_with_presets(
        AppConfig::new(&server.url).with_test_stubs(true),
        vec![preset],
    );
    let probe = Arc::new(Mutex::new(Probe::default()));
    let size = Size::new(1280.0, 900.0);
    let program = Observed {
        inner,
        probe: probe.clone(),
        surface: RefCell::new(None),
        size,
        started,
        last_present: RefCell::new(Instant::now()),
    };
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        for font in program.settings().fonts {
            fonts.load_font(font);
        }
    }
    let (sender, mut receiver) = mpsc::channel(256);
    let mut emulator = create_emulator(
        sender,
        &program,
        Mode::Immediate,
        size,
        program.presets().first(),
    )
    .unwrap();
    let _guard = EvidenceGuard {
        path: evidence.join("checkpoints.json"),
        probe: probe.clone(),
        api: api.clone(),
        requests: server.requests.clone(),
    };
    wait_until_ready(&mut emulator, &program, &mut receiver, None).unwrap();
    ensure_main_window(&mut emulator, &program, &mut receiver).unwrap();
    inject_viewport(
        &mut emulator,
        &program,
        &mut receiver,
        Viewport {
            width: 1280,
            height: 900,
        },
    )
    .unwrap();
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("01-diagnostic-review.png"),
    );
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Save channel\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "saved diagnostic program",
        Duration::from_secs(10),
        |v| {
            v["draft"] == false
                && v["save_phase"].is_null()
                && !v["selected"].is_null()
        },
    );
    assert_eq!(api.channel_acceptance_save_requests().len(), 1);
    assert!(api.channel_acceptance_command_requests().is_empty());
    assert!(server.requests.lock().unwrap().is_empty());
    let saved_id: uuid::Uuid = probe.lock().unwrap().latest["selected"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let session = || {
        api.channel_acceptance_snapshot()
            .unwrap()
            .mode
            .sessions
            .into_iter()
            .find(|s| s.channel_id == saved_id)
            .unwrap()
    };
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Start channel\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "movie actual frame",
        Duration::from_secs(15),
        |v| {
            v["snapshot"]["state"] == "Playing"
                && v["snapshot"]["position_ms"].as_u64().unwrap_or(0) > 900
        },
    );
    let movie = session();
    let movie_ticket = movie.ticket.clone().unwrap();
    let movie_generation =
        probe.lock().unwrap().latest["generation"].as_u64().unwrap();
    assert_eq!(movie_ticket.media_id, accepted.entries[0].media_id);
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("02-movie-playing.png"),
    );
    if interrupted {
        pump_until(
            &mut emulator,
            &program,
            &mut receiver,
            &probe,
            "incomplete channel stream offers recovery",
            Duration::from_secs(18),
            |v| {
                v["player_view"] == true
                    && v["busy"] == false
                    && !v["error"].is_null()
                    && session().status == ChannelSessionStatus::NeedsAttention
            },
        );
        assert_eq!(session().ticket.as_ref(), Some(&movie_ticket));
        let commands = api.channel_acceptance_command_requests();
        assert_eq!(
            commands
                .iter()
                .filter(|r| matches!(
                    r.command,
                    ChannelCommand::LoadFailed { .. }
                ))
                .count(),
            1
        );
        assert!(
            !commands
                .iter()
                .any(|r| matches!(r.command, ChannelCommand::Advance { .. }))
        );
        assert!(
            probe.lock().unwrap().latest["error"]
                .as_str()
                .is_some_and(|text| text.contains("stopped before the end"))
        );
        capture(
            &mut emulator,
            &program,
            &probe,
            &evidence.join("interrupted-stream.png"),
        );
        let saved = session().position_ms;
        assert!(saved > 0 && saved < 6_000);
        click(&mut emulator, &program, &mut receiver, r#"click "Retry""#);
        pump_until(
            &mut emulator,
            &program,
            &mut receiver,
            &probe,
            "retry opens another decoder for the same title",
            Duration::from_secs(12),
            |v| {
                v["generation"]
                    .as_u64()
                    .is_some_and(|g| g > movie_generation)
                    && v["snapshot"]["state"] == "Playing"
                    && v["snapshot"]["position_ms"]
                        .as_u64()
                        .is_some_and(|ms| ms > saved + 250)
                    && v["error"].is_null()
            },
        );
        let retry = session().ticket.unwrap();
        assert_eq!(retry.media_id, movie_ticket.media_id);
        assert_eq!(retry.occurrence_id, movie_ticket.occurrence_id);
        assert_ne!(retry.directive_id, movie_ticket.directive_id);
        assert_eq!(retry.resume_position_ms, saved);
        emulator.update(&program, DomainMessage::Player(PlayerMessage::Stop));
        pump_until(
            &mut emulator,
            &program,
            &mut receiver,
            &probe,
            "stop after interrupted title",
            Duration::from_secs(8),
            |v| v["channel_view"] == true && v["busy"] == false,
        );
        assert_eq!(session().cursor, 0);
        return;
    }
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Pause));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "paused movie checkpoint",
        Duration::from_secs(5),
        |v| {
            v["busy"] == false
                && v["snapshot"]["state"] == "Paused"
                && session().ticket.as_ref() == Some(&movie_ticket)
                && session().position_ms >= 900
        },
    );
    let paused = session();
    assert!(paused.position_ms >= 900 && paused.position_ms < 8_000);
    let pause_effects = api.channel_acceptance_effects().len();
    settle(&mut emulator, &program, &mut receiver, 400).unwrap();
    assert_eq!(api.channel_acceptance_effects().len(), pause_effects);
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("03-paused-movie.png"),
    );
    // Exercise the same channel Next as the player controls while the
    // native decoder still owns the paused movie and its current sample.
    click(
        &mut emulator,
        &program,
        &mut receiver,
        &format!(r#"click "{}""#, lucide_icons::Icon::SkipForward.unicode()),
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "episode backend replaced",
        Duration::from_secs(10),
        |v| {
            v["player_view"] == true
                && v["generation"].as_u64().unwrap_or(0) > movie_generation
                && !v["snapshot"].is_null()
        },
    );
    // Replacement must release preroll and advance the decoder clock even
    // without the viewer waking the controls or nudging the new title.
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "episode actual frame",
        Duration::from_secs(15),
        |v| {
            v["player_view"] == true
                && v["generation"].as_u64().unwrap_or(0) > movie_generation
                && v["snapshot"]["state"] == "Playing"
                && v["snapshot"]["position_ms"].as_u64().unwrap_or(0) > 900
        },
    );
    let episode = session();
    let episode_ticket = episode.ticket.clone().unwrap();
    assert_eq!(episode.cursor, 1);
    assert_eq!(episode_ticket.media_id, accepted.entries[1].media_id);
    assert_eq!(episode_ticket.resume_position_ms, 0);
    assert_ne!(movie_ticket.directive_id, episode_ticket.directive_id);
    assert_ne!(movie_ticket.occurrence_id, episode_ticket.occurrence_id);
    let skip = api
        .channel_acceptance_command_requests()
        .into_iter()
        .find(|r| {
            matches!(
                r.command,
                ChannelCommand::Advance {
                    reason: ChannelAdvanceReason::UserSkip,
                    ..
                }
            )
        })
        .unwrap();
    let ChannelCommand::Advance {
        observation: Some(outgoing),
        ..
    } = &skip.command
    else {
        panic!("Next needs the observed position of the paused movie")
    };
    assert_eq!(outgoing.ticket, movie_ticket);
    assert_eq!(outgoing.local_engine_generation, movie_generation);
    assert!(outgoing.position_ms >= paused.position_ms);
    let requests = api.channel_acceptance_command_requests();
    let index = requests
        .iter()
        .position(|r| r.command_id == skip.command_id)
        .unwrap();
    assert!(
        index > 0
            && matches!(&requests[index-1].command,ChannelCommand::Checkpoint{observation} if observation==outgoing)
    );
    assert!(
        api.channel_acceptance_effects()
            .iter()
            .find(|e| e.command_id == skip.command_id)
            .unwrap()
            .watch_observation
            .is_none()
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("04-episode-playing-a.png"),
    );
    let episode_position =
        probe.lock().unwrap().latest["snapshot"]["position_ms"]
            .as_u64()
            .unwrap();
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "paced episode",
        Duration::from_secs(4),
        |v| {
            v["snapshot"]["position_ms"].as_u64().unwrap_or(0)
                > episode_position + 700
        },
    );
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("05-episode-playing-b.png"),
    );
    // Inspect and cancel the last skip in each real player while the
    // decoder is held. Both surfaces must leave this delivery for EOF.
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Pause));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "paused last title",
        Duration::from_secs(5),
        |v| {
            v["busy"] == false
                && v["snapshot"]["state"] == "Paused"
                && session().ticket.as_ref() == Some(&episode_ticket)
                && session().position_ms > 0
        },
    );
    let layout = || {
        DomainMessage::Ui(
            ferrex_player_ui::domains::ui::shell_ui::UiShellMessage::ToggleInterfaceMode
                .into(),
        )
    };
    let lineup =
        format!(r#"click "{}""#, lucide_icons::Icon::ListVideo.unicode());
    for (tv, name) in [(false, "desktop"), (true, "tenfoot")] {
        if tv {
            emulator.update(&program, layout());
        }
        emulator.update(
            &program,
            DomainMessage::Player(PlayerMessage::ShowControls),
        );
        click(&mut emulator, &program, &mut receiver, &lineup);
        click(
            &mut emulator,
            &program,
            &mut receiver,
            r#"click "Skip last title""#,
        );
        capture(
            &mut emulator,
            &program,
            &probe,
            &evidence.join(format!("05c-{name}-confirm.png")),
        );
        // Escape should dismiss only the question, just like Cancel on TV.
        click(
            &mut emulator,
            &program,
            &mut receiver,
            if tv {
                r#"click "Cancel""#
            } else {
                "type escape"
            },
        );
        assert_eq!(probe.lock().unwrap().latest["queue_open"], true);
        click(
            &mut emulator,
            &program,
            &mut receiver,
            if tv {
                r#"click "Back""#
            } else {
                r#"click "Close""#
            },
        );
        assert_eq!(session().ticket.as_ref(), Some(&episode_ticket));
    }
    emulator.update(&program, layout());
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Play));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "natural terminal EOF returns guide",
        Duration::from_secs(12),
        |v| {
            v["channel_view"] == true
                && v["busy"] == false
                && v["snapshot"].is_null()
                && v["media_id"].is_null()
                && session().status == ChannelSessionStatus::Exhausted
        },
    );
    let exhausted = session();
    assert!(exhausted.ticket.is_none());
    assert_eq!(exhausted.cursor, 2);
    assert_eq!(probe.lock().unwrap().latest["playback_context"], "Ordinary");
    let eof = api
        .channel_acceptance_command_requests()
        .into_iter()
        .filter(|r| {
            matches!(
                r.command,
                ChannelCommand::Advance {
                    reason: ChannelAdvanceReason::Eof,
                    ..
                }
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        eof.len(),
        1,
        "one actual EOF, none from deliberately skipped movie"
    );
    let final_observation = api
        .channel_acceptance_effects()
        .iter()
        .find(|e| e.command_id == eof[0].command_id)
        .unwrap()
        .watch_observation
        .clone()
        .unwrap();
    assert_eq!(final_observation.ticket, episode_ticket);
    assert!((7_750..=8_100).contains(&final_observation.position_ms));
    let after_eof = api.channel_acceptance_effects().len();
    settle(&mut emulator, &program, &mut receiver, 500).unwrap();
    assert_eq!(api.channel_acceptance_effects().len(), after_eof);
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("06-exhausted-guide.png"),
    );
    click(
        &mut emulator,
        &program,
        &mut receiver,
        "click \"Start again\"",
    );
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "restart backend created",
        Duration::from_secs(10),
        |v| v["player_view"] == true && !v["snapshot"].is_null(),
    );
    emulator
        .update(&program, DomainMessage::Player(PlayerMessage::ShowControls));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "explicit restart decoded movie",
        Duration::from_secs(15),
        |v| {
            v["player_view"] == true
                && v["snapshot"]["state"] == "Playing"
                && v["snapshot"]["position_ms"].as_u64().unwrap_or(0) > 900
        },
    );
    let restarted = session();
    let restarted_ticket = restarted.ticket.clone().unwrap();
    assert_eq!(restarted.cursor, 0);
    assert_eq!(restarted_ticket.media_id, movie_ticket.media_id);
    assert_ne!(restarted_ticket.occurrence_id, movie_ticket.occurrence_id);
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("07-restarted-movie.png"),
    );
    emulator.update(&program, DomainMessage::Player(PlayerMessage::Stop));
    pump_until(
        &mut emulator,
        &program,
        &mut receiver,
        &probe,
        "Stop returns to guide",
        Duration::from_secs(6),
        |v| {
            v["channel_view"] == true
                && v["busy"] == false
                && v["snapshot"].is_null()
                && v["media_id"].is_null()
                && api
                    .channel_acceptance_snapshot()
                    .unwrap()
                    .mode
                    .mode
                    .active_channel_id
                    .is_none()
        },
    );
    let stopped = session();
    assert_eq!(stopped.status, ChannelSessionStatus::Paused);
    assert!(stopped.ticket.is_none());
    assert!(stopped.position_ms >= 900 && stopped.position_ms < 8_000);
    let after_stop = api.channel_acceptance_effects().len();
    settle(&mut emulator, &program, &mut receiver, 500).unwrap();
    assert_eq!(api.channel_acceptance_effects().len(), after_stop);
    capture(
        &mut emulator,
        &program,
        &probe,
        &evidence.join("08-stopped-guide.png"),
    );
    fs::write(evidence.join("run.json"),serde_json::to_vec_pretty(&json!({"status":"passed","movie_ticket":movie_ticket,"paused_position_ms":paused.position_ms,"episode_ticket":episode_ticket,"final_eof_observation":final_observation,"restarted_ticket":restarted_ticket,"stopped":stopped,"elapsed_ms":started.elapsed().as_millis(),"scope":"One persistent production native decoder. Pointer Save/Start/Next/restart and production Pause and Stop actions. No simulated backend observations, no Switch/live server/durable watch claims."})).unwrap()).unwrap();
}
