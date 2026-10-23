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
        Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
            account_id: Uuid::new_v4(),
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        });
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
    app.domains.player.state.external_mpv_snapshot = Some(snapshot);
}
fn incoming(s: &Session) -> Command {
    tests::command(CommandBody::Load {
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

#[tokio::test]
async fn refreshed_playing_follow_does_not_reissue_pause_seek_but_source_pause_still_applies()
 {
    let (mut app, mut s) = fixture();
    s.role = Role::Follower;
    app.remote.state.session = Some(s.clone());
    app.remote.template = Some(s.clone());
    let timeline = PlaybackTimeline {
        clock_id: app.remote.boot,
        anchor_us: app.remote.us(Instant::now()) + 100,
        position_us: 12_000_000,
        rate_ppm: 1_000_000,
    };
    let follow = tests::command(CommandBody::Follow {
        session: s.id,
        item: s.item.clone(),
        timeline,
    });
    drop(execute(&mut app, follow));
    native(&mut app, 7);
    drop(tick(&mut app));
    // observe_input marks every actual ordinary Pause/Seek issued by the
    // adapter. A refreshed playing target must not emit either operation.
    assert!(app.remote.discontinuity_at.is_none());
    let pause = tests::command(CommandBody::Follow {
        session: s.id,
        item: s.item,
        timeline: PlaybackTimeline {
            rate_ppm: 0,
            ..timeline
        },
    });
    drop(execute(&mut app, pause.clone()));
    native(&mut app, 7);
    drop(tick(&mut app));
    assert!(
        app.remote.discontinuity_at.is_some(),
        "source pause still drives ordinary pause/seek"
    );
    assert!(
        !app.remote
            .completed
            .iter()
            .any(|(c, r)| c.id == pause.id && *r == CommandResult::Ok),
        "still-playing native output cannot acknowledge paused Follow"
    );
}

#[tokio::test]
async fn buffering_follow_and_refresh_do_not_repeat_an_unfinished_native_seek()
{
    let (mut app, mut s) = fixture();
    s.role = Role::Follower;
    app.remote.state.session = Some(s.clone());
    app.remote.template = Some(s.clone());
    let timeline = PlaybackTimeline {
        clock_id: app.remote.boot,
        anchor_us: app.remote.us(Instant::now()) + 100,
        position_us: 13_000_000,
        rate_ppm: 1_000_000,
    };
    let first = tests::command(CommandBody::Follow {
        session: s.id,
        item: s.item.clone(),
        timeline,
    });
    drop(execute(&mut app, first));
    native(&mut app, 7);
    drop(tick(&mut app));
    assert!(
        app.remote.discontinuity_at.is_some(),
        "initial hard correction uses ordinary seek"
    );
    app.remote.discontinuity_at = None;
    native(&mut app, 7);
    app.domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap()
        .state = PlaybackState::Loading;
    drop(tick(&mut app));
    assert!(
        app.remote.discontinuity_at.is_none(),
        "buffering must wait for ordinary seek, not correct its unsettled position"
    );
    let refresh = tests::command(CommandBody::Follow {
        session: s.id,
        item: s.item,
        timeline: PlaybackTimeline {
            anchor_us: timeline.anchor_us + 100,
            position_us: timeline.position_us + 100,
            ..timeline
        },
    });
    drop(execute(&mut app, refresh.clone()));
    native(&mut app, 7);
    app.domains
        .player
        .state
        .external_mpv_snapshot
        .as_mut()
        .unwrap()
        .state = PlaybackState::Loading;
    drop(tick(&mut app));
    assert!(
        app.remote.discontinuity_at.is_none(),
        "refreshed Follow retains ordinary preparation in flight"
    );
    assert!(
        !app.remote
            .completed
            .iter()
            .any(|(c, r)| c.id == refresh.id && *r == CommandResult::Ok)
    );
}
