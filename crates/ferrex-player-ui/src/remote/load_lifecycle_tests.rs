//! Reducer boundary evidence, never physical-output acceptance.
use super::*;
use ferrex_player_playback::contract::{
    NativePositionSample, PlaybackCapabilities, PlaybackSnapshot,
    PlaybackState, PlaybackTarget, SessionGeneration,
};

fn fixture() -> (Box<State>, Session) {
    let mut app =
        Box::new(State::new("http://127.0.0.1:9/remote-regression".into()));
    let s = tests::session();
    app.remote.linked = true;
    app.remote.you = Some(DeviceKey {
        account_id: Uuid::new_v4(),
        client_device_id: Uuid::new_v4(),
    });
    app.remote.clock.observe(app.remote.boot, 0, 100, 100, 0);
    app.remote.template = Some(s.clone());
    app.remote.state.session = Some(s.clone());
    app.domains.player.state.current_media_id =
        Some(MediaID::Movie(MovieID(s.item.id)));
    native(&mut app, 7);
    let now = chrono::Utc::now();
    app.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: Uuid::new_v4(),
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    (app, s)
}
fn native(app: &mut State, generation: u64) {
    let mut snapshot = PlaybackSnapshot::new(
        SessionGeneration::new(generation),
        PlaybackTarget::MPV_NATIVE_WINDOW,
        PlaybackCapabilities::default(),
    );
    snapshot.state = PlaybackState::Playing;
    snapshot.native_sample = Some(NativePositionSample {
        requested_at: Instant::now(),
        sampled_at: Instant::now(),
        position: Duration::from_secs(12),
        uncertainty: Duration::ZERO,
    });
    app.domains.player.state.test_snapshot = Some(snapshot);
}
fn incoming(s: &Session) -> Command {
    tests::command(CommandBody::Load {
        track_intent: None,
        session: SessionId(Uuid::new_v4()),
        owner_rev: OwnerRev::LOCAL,
        item: s.item.clone(),
        from: From::Start,
        start: Start::Playing,
        queue: Limited::default(),
        role: Role::Leader,
        leader: None,
        timeline: None,
    })
}
#[tokio::test]
async fn cold_metadata_timeout_and_link_loss_leave_the_existing_renderer_untouched()
 {
    for timeout in [true, false] {
        let (mut app, s) = fixture();
        let load = incoming(&s);
        let before = app.domains.player.state.playback_attempt;
        let metadata = execute(&mut app, load.clone());
        assert!(!app.remote.pending.as_ref().unwrap().prepared);
        if timeout {
            app.remote.arrivals.insert(
                load.id,
                (Instant::now() - Duration::from_secs(21), false),
            );
            drop(tick(&mut app));
            assert!(app.remote.completed.iter().any(|(c, r)| c.id == load.id
                && matches!(r, CommandResult::Err { .. })));
        } else {
            drop(update(&mut app, Message::Disconnected));
        }
        assert!(app.remote.pending.is_none());
        assert_eq!(app.domains.player.state.playback_attempt, before);
        let observed = app.domains.player.state.playback_snapshot().unwrap();
        assert_eq!(observed.generation, SessionGeneration::new(7));
        assert_eq!(observed.state, PlaybackState::Playing);
        assert_eq!(app.remote.state.session.as_ref().unwrap().id, s.id);
        drop(metadata);
    }
}
#[tokio::test]
async fn old_same_item_native_sample_cannot_complete_the_new_load() {
    let (mut app, s) = fixture();
    let load = incoming(&s);
    let metadata = execute(&mut app, load.clone());
    // The ordinary entry has dispatched, while the previous output is still
    // present. A fresh position query alone does not identify the new output.
    let p = app.remote.pending.as_mut().unwrap();
    p.prepared = true;
    p.previous_native = Some(SessionGeneration::new(7));
    native(&mut app, 7);
    drop(tick(&mut app));
    assert_eq!(app.remote.pending.as_ref().unwrap().command.id, load.id);
    assert!(!app.remote.completed.iter().any(|(c, _)| c.id == load.id));
    assert_eq!(app.remote.state.session.as_ref().unwrap().id, s.id);
    native(&mut app, 8);
    drop(tick(&mut app));
    assert!(app.remote.pending.is_none());
    assert!(
        app.remote
            .completed
            .iter()
            .any(|(c, r)| c.id == load.id && *r == CommandResult::Ok)
    );
    let CommandBody::Load { session, .. } = load.body else {
        unreachable!()
    };
    assert_eq!(app.remote.state.session.as_ref().unwrap().id, session);
    drop(metadata);
}

fn follow(app: &mut State, s: &Session, rate_ppm: i32) -> Command {
    let command = tests::command(CommandBody::Follow {
        session: s.id,
        item: s.item.clone(),
        timeline: PlaybackTimeline {
            clock_id: app.remote.boot,
            anchor_us: app.remote.us(Instant::now()),
            position_us: 12_000_000,
            rate_ppm,
        },
    });
    drop(execute(app, command.clone()));
    native(app, 7);
    drop(tick(app));
    command
}
fn follower(app: &mut State, mut s: Session) -> Session {
    s.role = Role::Follower;
    app.remote.state.session = Some(s.clone());
    app.remote.template = Some(s.clone());
    s
}

#[tokio::test]
async fn playing_follow_uses_the_output_and_keeps_progress_on_refresh()
 {
    let (mut app, s) = fixture();
    let s = follower(&mut app, s);
    follow(&mut app, &s, 1_000_000);
    assert_eq!(
        app.remote.muted_output,
        !crate::WEBOS,
        "joining without gain control leaves the decoder at its own level"
    );
    assert!(
        app.remote.discontinuity_at.is_some(),
        "acquisition seeks ahead through the ordinary player"
    );
    app.remote.discontinuity_at = None;
    follow(&mut app, &s, 1_000_000);
    assert!(
        app.remote
            .pending
            .as_ref()
            .is_some_and(|p| p.acquisition.is_some()),
        "a refresh keeps acquisition progress"
    );
    assert!(
        app.remote.discontinuity_at.is_none(),
        "an equivalent refresh issues no new native seek"
    );
}

#[tokio::test]
async fn paused_follow_is_not_muted_and_discard_restores_output() {
    let (mut app, s) = fixture();
    let s = follower(&mut app, s);
    follow(&mut app, &s, 0);
    assert!(
        !app.remote.muted_output,
        "paused acquisition is silent anyway"
    );
    follow(&mut app, &s, 1_000_000);
    assert_eq!(app.remote.muted_output, !crate::WEBOS);
    let discard = tests::command(CommandBody::Discard {
        session: s.id,
        item: s.item.clone(),
    });
    drop(execute(&mut app, discard));
    assert!(
        !app.remote.muted_output,
        "a discarded follower is never left muted"
    );
}

#[tokio::test]
async fn local_play_caches_cancelled_load_across_reconnect_and_resend() {
    let (mut app, s) = fixture();
    let load = incoming(&s);
    let metadata = execute(&mut app, load.clone());
    drop(local_start(&mut app));
    let receipt = app
        .remote
        .completed
        .iter()
        .find(|(command, _)| command.id == load.id)
        .unwrap()
        .1
        .clone();
    assert_eq!(
        receipt,
        CommandResult::Err {
            detail: Text::new("Playback was closed on this device.").unwrap()
        }
    );
    let attempt = app.domains.player.state.playback_attempt;
    drop(update(&mut app, Message::Disconnected));
    drop(update(&mut app, Message::Connected));
    drop(update(
        &mut app,
        Message::Wire {
            frame: ServerFrame::Command(load.clone()),
            received: Instant::now(),
        },
    ));
    assert!(app.remote.pending.is_none());
    assert_eq!(app.domains.player.state.playback_attempt, attempt);
    assert_eq!(
        app.domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .generation,
        SessionGeneration::new(7)
    );
    assert_eq!(
        app.remote
            .completed
            .iter()
            .find(|(c, _)| c.id == load.id)
            .unwrap()
            .1,
        receipt
    );
    drop(metadata);
}

#[tokio::test]
async fn autoplay_checks_the_saved_frame_while_the_old_renderer_is_attached() {
    use crate::domains::ui::{
        messages::UiMessage,
        playback_ui::{self, PlaybackMessage, ordinary},
        views::tenfoot::detail::tests::story_details,
    };
    use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
    use futures::StreamExt;

    let (mut app, _, episodes) = story_details().await;
    let current = MediaID::Episode(episodes[0]);
    let target = MediaID::Episode(episodes[1]);
    let file = playback_ui::start::file_id(&app, target).unwrap();
    let mut leader = tests::session();
    leader.item.id = *current.as_uuid();
    app.remote.template = Some(leader.clone());
    app.domains.player.state.current_media_id = Some(current);
    app.interface_mode = crate::state::InterfaceMode::Desktop;
    let mut watch = UserWatchState {
        in_progress: Default::default(),
        completed: Default::default(),
        resume_policy: Default::default(),
    };
    watch.in_progress.insert(
        *target.as_uuid(),
        InProgressItem {
            media_id: *target.as_uuid(),
            ending_file_id: Some(file),
            position: 7150.,
            duration: 7200.,
            last_watched: 0,
        },
    );
    app.domains.media.state.user_watch_state = Some(watch);
    let attempt = app.domains.player.state.playback_attempt;
    let result = playback_ui::update_playback_ui(
        &mut app,
        PlaybackMessage::ContinueMedia {
            media_id: target,
            attempt,
        },
    );
    let mut messages = iced_runtime::task::into_stream(result.task).unwrap();
    let Some(iced_runtime::Action::Output(DomainMessage::Ui(
        UiMessage::Playback(PlaybackMessage::Ordinary(
            ordinary::Message::Start(start),
        )),
    ))) = messages.next().await
    else {
        panic!("expected ordinary successor admission");
    };
    assert_eq!(start.media.id, file);
    assert_eq!(start.position, Some(7150.));
    assert_eq!(app.domains.player.state.pending_resume_position, None);
    assert_eq!(app.domains.media.state.pending_resume_position, None);
    assert!(app.remote.continuation.is_some());
    assert!(ordinary::cues::can_bind_file(&app, target));
    assert!(!ordinary::cues::can_bind_file(&app, current));
    assert!(!ordinary::cues::local(&app));
    app.interface_mode = crate::state::InterfaceMode::TenFoot;
    assert!(ordinary::cues::can_bind_file(&app, target));
    assert!(!ordinary::cues::local(&app));
    follower(&mut app, leader);
    assert!(!ordinary::cues::can_bind_file(&app, target));
}

#[tokio::test]
async fn accepted_series_continuation_waits_for_new_native_then_keeps_session()
{
    let (mut app, s) = fixture();
    let target = MediaID::Episode(EpisodeID(Uuid::new_v4()));
    let attempt = app.domains.player.state.playback_attempt;
    assert!(begin_series_continuation(&mut app, target, attempt));
    // Metadata can stage the next media ID while the previous renderer remains.
    app.domains.player.state.current_media_id = Some(target);
    drop(tick(&mut app));
    assert!(app.remote.continuation.is_some());
    assert_eq!(app.remote.template.as_ref().unwrap().id, s.id);
    assert_eq!(app.remote.template.as_ref().unwrap().item, s.item);
    native(&mut app, 8);
    drop(tick(&mut app));
    let current = app.remote.state.session.as_ref().unwrap();
    assert_eq!(current.id, s.id);
    assert_eq!(current.owner_rev, s.owner_rev);
    assert_eq!(current.item.id, *target.as_uuid());
    assert!(app.remote.continuation.is_none());
}

#[tokio::test]
async fn follower_cannot_auto_advance_and_local_play_revokes_staged_continuity()
{
    let (mut app, s) = fixture();
    let target = MediaID::Episode(EpisodeID(Uuid::new_v4()));
    let attempt = app.domains.player.state.playback_attempt;
    follower(&mut app, s.clone());
    assert!(!begin_series_continuation(&mut app, target, attempt));
    assert!(app.remote.continuation.is_none());
    app.remote.template = Some(s.clone());
    assert!(begin_series_continuation(&mut app, target, attempt));
    drop(local_start(&mut app));
    assert!(app.remote.continuation.is_none());
    app.domains.player.state.current_media_id = Some(target);
    native(&mut app, 8);
    drop(tick(&mut app));
    assert_ne!(app.remote.state.session.as_ref().unwrap().id, s.id);
    assert!(!begin_series_continuation(
        &mut app,
        target,
        attempt.wrapping_add(1)
    ));
}

#[tokio::test]
async fn channel_cancel_overtakes_resume_and_late_native_preparation_then_resend()
 {
    use crate::domains::ui::channels::{self, ChannelsMessage};
    use ferrex_core::api::types::channels::ChannelPlaybackTicket;
    for newer_local in [false, true] {
        let (mut app, source) = fixture();
        let session = SessionId(Uuid::new_v4());
        let channel = ChannelSession {
            channel_id: Uuid::new_v4(),
            kind: ChannelKind::Finite,
            title: Text::new("Evening films").unwrap(),
        };
        let load = tests::command(CommandBody::LoadChannel {
            track_intent: None,
            session,
            owner_rev: OwnerRev::LOCAL,
            channel: channel.clone(),
            start: Start::Playing,
        });
        let dispatch = update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(load.clone()),
                received: Instant::now(),
            },
        );
        // The real B remote operation owns a delayed Resume/context/native load.
        assert_eq!(
            app.domains
                .ui
                .state
                .channels
                .remote_operation
                .as_ref()
                .unwrap()
                .id,
            load.id
        );
        let ticket = ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id: channel.channel_id,
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 1,
            lease_epoch: None,
            media_id: MediaID::Movie(MovieID(Uuid::new_v4())),
            resume_position_ms: 0,
        };
        let metadata = channels::update(
            &mut app,
            ChannelsMessage::PlayAcknowledged(ticket.clone()),
        )
        .task;
        let cancel =
            tests::command(CommandBody::ExitChannel { session, channel });
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(cancel.clone()),
                received: Instant::now(),
            },
        ));
        assert_eq!(
            app.remote.pending.as_ref().unwrap().command.id,
            cancel.id,
            "Cancel overtakes Resume but still awaits its factual settlement"
        );
        assert!(!app.remote.completed.iter().any(|(c, _)| c.id == cancel.id));
        // This B phase has positively not submitted its HTTP request. Merely
        // dispatching a submitted cleanup would not provide this NoEffect proof.
        drop(tick(&mut app));
        assert!(app.remote.pending.is_none());
        assert!(app.remote.queue.is_empty());
        assert!(
            app.domains
                .ui
                .state
                .channels
                .remote_operation
                .as_ref()
                .unwrap()
                .cancelled
        );
        assert!(app.remote.completed.iter().any(|(c,r)| c.id==load.id && matches!(r,CommandResult::Err{detail} if detail.as_str()=="Playback was closed on this device.")));
        assert!(
            app.remote
                .completed
                .iter()
                .any(|(c, r)| c.id == cancel.id && *r == CommandResult::Ok)
        );
        if newer_local {
            drop(local_start(&mut app));
            app.domains.player.state.begin_playback_attempt();
            app.domains.player.state.current_media_id =
                Some(MediaID::Movie(MovieID(Uuid::new_v4())));
            native(&mut app, 8);
        }
        let expected = (
            app.domains.player.state.playback_attempt,
            app.domains.player.state.current_media_id,
        );
        let late = channels::update(
            &mut app,
            ChannelsMessage::MetadataReady(
                ticket,
                Err("delayed metadata".into()),
            ),
        )
        .task;
        assert_eq!(
            late.units(),
            0,
            "B must suppress the cancelled pre-native continuation"
        );
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(load),
                received: Instant::now(),
            },
        ));
        assert!(app.remote.pending.is_none());
        assert_eq!(
            (
                app.domains.player.state.playback_attempt,
                app.domains.player.state.current_media_id
            ),
            expected
        );
        if !newer_local {
            assert_eq!(
                app.remote.state.session.as_ref().unwrap().id,
                source.id
            );
        }
        drop((dispatch, metadata));
    }
}

#[tokio::test]
async fn canonical_channel_cancel_retires_only_its_queued_admission_and_preserves_unrelated_pending()
 {
    for queued in [false, true] {
        let (mut app, source) = fixture();
        let ordinary = incoming(&source);
        let ordinary_task = execute(&mut app, ordinary.clone());
        let key = IntentKey {
            controller: app.remote.you.unwrap(),
            id: Uuid::new_v4(),
        };
        let channel = ChannelSession {
            channel_id: Uuid::new_v4(),
            kind: ChannelKind::Finite,
            title: Text::new("Evening films").unwrap(),
        };
        let session = SessionId(Uuid::new_v4());
        let load = Command {
            id: command_id(app.remote.boot, key, b"load-channel"),
            intent: Some(key),
            body: CommandBody::LoadChannel {
                track_intent: None,
                session,
                owner_rev: OwnerRev::LOCAL,
                channel: channel.clone(),
                start: Start::Playing,
            },
        };
        if queued {
            drop(update(
                &mut app,
                Message::Wire {
                    frame: ServerFrame::Command(load.clone()),
                    received: Instant::now(),
                },
            ));
        }
        let cancel = Command {
            id: command_id(app.remote.boot, key, b"cancel-channel"),
            intent: Some(key),
            body: CommandBody::ExitChannel { session, channel },
        };
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(cancel.clone()),
                received: Instant::now(),
            },
        ));
        assert_eq!(
            app.remote.pending.as_ref().unwrap().command.id,
            ordinary.id
        );
        assert!(app.remote.queue.is_empty());
        assert_eq!(app.remote.state.session.as_ref().unwrap().id, source.id);
        let receipt = &app
            .remote
            .completed
            .iter()
            .find(|(c, _)| c.id == cancel.id)
            .unwrap()
            .1;
        assert_eq!(
            matches!(receipt, CommandResult::Ok),
            queued,
            "only a positively retired queued admission proves local NoEffect"
        );
        assert!(
            app.remote.completed.iter().any(|(c, r)| c.id == load.id
                && matches!(r, CommandResult::Err { .. }))
        );
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(load),
                received: Instant::now(),
            },
        ));
        assert_eq!(
            app.remote.pending.as_ref().unwrap().command.id,
            ordinary.id
        );
        assert!(app.domains.ui.state.channels.remote_operation.is_none());
        drop(ordinary_task);
    }
}

#[tokio::test]
async fn conditional_source_restore_rejects_cancel_and_local_input_even_when_idle_again()
 {
    for change in ["unchanged", "cancel", "local-play-stop", "back"] {
        let (mut app, source) = fixture();
        let key = IntentKey {
            controller: app.remote.you.unwrap(),
            id: Uuid::new_v4(),
        };
        let channel = ChannelSession {
            channel_id: Uuid::new_v4(),
            kind: ChannelKind::Finite,
            title: Text::new("Evening films").unwrap(),
        };
        let exit = Command {
            id: command_id(app.remote.boot, key, b"exit-channel"),
            intent: Some(key),
            body: CommandBody::ExitChannel {
                session: source.id,
                channel: channel.clone(),
            },
        };
        // The real Exit's positively released post-native/input facts are the
        // adapter boundary; B's HTTP/receipt behavior has its own transport tests.
        app.remote.template = None;
        app.remote.state.session = None;
        app.domains.player.state.current_media_id = None;
        app.domains.player.state.test_snapshot = None;
        app.remote.source_exit = Some(SourceExitContinuation {
            command: exit,
            attempt: app.domains.player.state.playback_attempt,
            native: None,
            media: None,
        });
        if change == "cancel" {
            let cancel = Command {
                id: command_id(app.remote.boot, key, b"cancel-channel"),
                intent: Some(key),
                body: CommandBody::ExitChannel {
                    session: source.id,
                    channel: channel.clone(),
                },
            };
            drop(update(
                &mut app,
                Message::Wire {
                    frame: ServerFrame::Command(cancel),
                    received: Instant::now(),
                },
            ));
            drop(tick(&mut app));
        } else if change == "local-play-stop" || change == "back" {
            drop(local_start(&mut app));
            // No current-media/native fact remains with which to distinguish
            // this later idle state: the retained original input owner matters.
        }
        let restore = Command {
            id: command_id(app.remote.boot, key, b"restore-channel"),
            intent: Some(key),
            body: CommandBody::LoadChannel {
                track_intent: None,
                session: source.id,
                owner_rev: OwnerRev::LOCAL,
                channel,
                start: Start::Paused,
            },
        };
        drop(update(
            &mut app,
            Message::Wire {
                frame: ServerFrame::Command(restore.clone()),
                received: Instant::now(),
            },
        ));
        if change == "unchanged" {
            assert_eq!(
                app.remote.pending.as_ref().unwrap().command.id,
                restore.id
            );
            assert_eq!(
                app.domains
                    .ui
                    .state
                    .channels
                    .remote_operation
                    .as_ref()
                    .unwrap()
                    .id,
                restore.id
            );
        } else {
            assert!(app.remote.pending.is_none(), "{change}");
            assert!(
                app.domains.ui.state.channels.remote_operation.is_none(),
                "{change}"
            );
            assert!(
                app.remote.completed.iter().any(|(c, r)| c.id == restore.id
                    && matches!(r, CommandResult::Err { .. })),
                "{change}"
            );
        }
    }
}
