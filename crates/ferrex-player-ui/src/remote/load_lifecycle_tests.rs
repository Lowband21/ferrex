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
async fn playing_follow_acquires_muted_and_an_equivalent_refresh_keeps_progress()
 {
    let (mut app, s) = fixture();
    let s = follower(&mut app, s);
    follow(&mut app, &s, 1_000_000);
    assert!(app.remote.muted_output, "the joining output acquires muted");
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
    assert!(app.remote.muted_output);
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
