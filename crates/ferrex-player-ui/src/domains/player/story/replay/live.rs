//! A temporary server sends a throwaway login on stdin. Run desktop player
//! actions and HTTP tasks on a real libmpv decoder with null outputs.
use super::*;
use crate::domains::{
    player::update::update_player,
    ui::playback_ui::ordinary::finder::tests::first_visit_picture,
};
use ferrex_player_playback::{
    channel_mode::{
        IdentifiedPlaybackBinding, OrdinaryObservationQueue,
        OrdinaryViewingBinding, OrdinaryViewingReceipt,
        OrdinaryViewingTerminal,
    },
    contract::BackendRequest,
    story::EditAction,
    update::resolve_playback_stream_source,
    video::open_playback_session,
};
use futures::StreamExt;

async fn deliver(
    visit: &mut Visit,
    state: &mut State,
    task: Task<DomainMessage>,
) {
    let mut pending = vec![task];
    while let Some(task) = pending.pop() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(action) = stream.next().await {
            let iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Story(message),
            )) = action
            else {
                panic!("unexpected task during Story playback");
            };
            assert_eq!(message.visit, visit.id);
            pending.push(visit.receive(state, message.event));
        }
    }
}

async fn choose(visit: &mut Visit, state: &mut State, action: Action) {
    let task = visit.action(state, action);
    deliver(visit, state, task).await;
    let task = visit.advance(state);
    deliver(visit, state, task).await;
}

async fn parent(state: &mut State, paused: bool) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let player = &mut state.domains.player.state;
        let video = player.video_opt.as_mut().expect("ordinary decoder");
        video.synchronize_snapshot();
        assert!(video.story_snapshot().is_none());
        if let Some(s) = player.playback_snapshot()
            && (if paused {
                s.is_paused()
            } else {
                s.is_playing()
            })
            && s.last_position_sequence.is_some()
            && player.ordinary_seek_confirmed(s)
            && !s.buffer.buffering
            && s.position > Duration::ZERO
        {
            return s.position.as_millis() as u64;
        }
        assert!(
            Instant::now() < deadline,
            "parent did not settle for paused={paused}, observed {:?}, \
             exchange={}, busy={}, blocked={:?}",
            player.playback_snapshot().map(|s| (
                s.state,
                s.position,
                s.last_position_sequence,
                player.ordinary_seek_confirmed(s),
                s.buffer.buffering,
            )),
            player.story.exchange,
            player.story.busy,
            player.story.exchange_blocked,
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn check_replay_captions(visit: &mut Visit, state: &mut State) {
    let parent = state
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .tracks
        .selected_subtitle
        .clone();
    choose(visit, state, Action::Pause).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    for toggle in [false, true] {
        if toggle {
            choose(visit, state, Action::Captions).await;
        }
        loop {
            let task = visit.poll(state);
            deliver(visit, state, task).await;
            let player = &state.domains.player.state;
            let replay = player.story.replay.as_ref().expect("paused replay");
            assert_eq!(
                player.playback_snapshot().unwrap().tracks.selected_subtitle,
                parent
            );
            if replay.paused
                && replay.captions == Some(parent.is_some() != toggle)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "replay captions did not settle"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    // The two episodes have unrelated source timestamps. Only the private
    // reel's first boundary is a valid target for Right, then Left.
    let parent = state
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .position;
    let boundary = state
        .domains
        .player
        .state
        .story
        .replay
        .as_ref()
        .unwrap()
        .moments[0]
        .until_ms;
    for (step, action, target) in [
        (10., Action::NextScene, boundary),
        (-10., Action::PreviousScene, 0),
    ] {
        let mut key = DomainMessage::Player(PlayerMessage::SeekRelative(step));
        local_input(state, &mut key);
        assert!(
            matches!(key,DomainMessage::Player(PlayerMessage::Story(a)) if a==action)
        );
        choose(visit, state, action).await;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let task = visit.poll(state);
            deliver(visit, state, task).await;
            let player = &state.domains.player.state;
            assert_eq!(player.playback_snapshot().unwrap().position, parent);
            let replay = player.story.replay.as_ref().expect("private replay");
            if replay.paused && replay.elapsed_ms.abs_diff(target) < 150 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "replay scene seek did not settle"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

// Exercise the production message boundary while the real replay decoder
// is moving. A stray seek or late EOF must neither advance the series nor
// generate a heartbeat for the parked delivery.
fn check_isolation(
    visit: &mut Visit,
    state: &mut State,
    child: SessionGeneration,
) {
    assert!(visit.attached(state) && visit.active.is_some());
    let p = &state.domains.player.state;
    let attempt = p.playback_attempt;
    let parent = p.playback_generation;
    let position = p.playback_snapshot().unwrap().position;
    let (&id, queue) = p.ordinary_observations.iter().next().unwrap();
    let observed = queue.last_sample().unwrap().clone();
    let standby = Visit::discover(state, visit.file).unwrap();
    assert!(state.story.visit.is_none());
    state.story.visit = Some(Box::new(std::mem::replace(visit, standby)));
    for event in [
        PlayerMessage::ProgressHeartbeat,
        PlayerMessage::SeekTo(Duration::from_secs(22)),
        PlayerMessage::PlaybackEnded {
            attempt,
            generation: child,
            sequence: 123,
        },
    ] {
        drop(update_player(state, event));
        let p = &state.domains.player.state;
        assert_eq!(p.playback_attempt, attempt);
        assert_eq!(p.playback_generation, parent);
        assert!(p.pending_eof.is_none());
        assert!(p.ordinary_observations[&id].pending().is_none());
        assert_eq!(p.ordinary_observations[&id].last_sample(), Some(&observed));
        assert_eq!(p.playback_snapshot().unwrap().position, position);
        assert_eq!(
            p.video_opt
                .as_ref()
                .unwrap()
                .story_snapshot()
                .unwrap()
                .generation,
            child
        );
    }
    *visit = *state.story.visit.take().unwrap();
    assert!(visit.active.is_some());
}

async fn play(
    visit: &mut Visit,
    state: &mut State,
    back: bool,
) -> (usize, Instant) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut generation = None;
    let mut windows = 0;
    let mut saw_captioned_pause = false;
    assert!(visit.active.is_some());
    let parked = state.domains.player.state.playback_snapshot().unwrap();
    let original = (parked.generation, parked.position);
    let returning = loop {
        // Include releasing the local reader and native worker in the
        // return measurement, starting with the tick that detects EOF.
        let tick = Instant::now();
        let task = visit.poll(state);
        deliver(visit, state, task).await;
        if visit.active.is_none() {
            break tick;
        }
        let p = &state.domains.player.state;
        if let Some(replay) = &p.story.replay {
            assert!(p.playback_snapshot().unwrap().is_paused());
            let decoder =
                p.video_opt.as_ref().unwrap().story_snapshot().unwrap();
            let child = decoder.generation;
            assert_ne!(child, p.playback_generation);
            if p.story.exchange {
                if !saw_captioned_pause {
                    let first = decoder.first_playing_position.as_ref();
                    assert!(
                        first.is_none_or(|sample| sample.position.is_zero()),
                        "the decoder moved before the captioned start"
                    );
                    assert!(replay.paused);
                    assert_eq!(replay.elapsed_ms, 0);
                    if !p.story.busy {
                        assert!(decoder.is_paused());
                        assert_eq!(replay.captions, Some(true));
                        assert!(decoder.tracks.selected_subtitle.is_some());
                        saw_captioned_pause = true;
                    }
                }
                if !replay.paused && replay.elapsed_ms > 0 {
                    assert!(saw_captioned_pause);
                    assert_eq!(replay.captions, Some(true));
                    assert!(!p.story.busy);
                    assert!(decoder.tracks.selected_subtitle.is_some());
                }
            }
            if replay.elapsed_ms > 0 && generation != Some(child) {
                windows += 1;
                generation = Some(child);
                check_isolation(visit, state, child);
                if back {
                    check_replay_captions(visit, state).await;
                    let pressed = Instant::now();
                    choose(visit, state, Action::Back).await;
                    break pressed;
                }
            }
        }
        assert!(Instant::now() < deadline, "replay did not return");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(visit.active.is_none());
    assert!(state.domains.player.state.story.replay.is_none());
    // Compare the decoder we got back before polling any new frames.
    // A late first poll on a running parent includes actual playback.
    let video = state.domains.player.state.video_opt.as_ref().unwrap();
    assert!(video.story_snapshot().is_none());
    let restored = video.snapshot();
    assert_eq!((restored.generation, restored.position), original);
    (windows, returning)
}

async fn resumed_parent(state: &mut State, returning: Instant) -> (u64, u64) {
    let restored = state.domains.player.state.playback_snapshot().unwrap();
    let from = restored.position.as_millis() as u64;
    let at = parent(state, false).await;
    let elapsed = returning.elapsed().as_millis() as u64;
    // Use the same observation tolerance as the foreground clock.
    assert!(
        at + 125 >= from && at <= from + elapsed + 125,
        "resumed from {from} ms at {at} ms after {elapsed} ms"
    );
    (from, at)
}

async fn barrier(name: &str) {
    let path = std::path::PathBuf::from(
        std::env::var_os("FERREX_STORY_OBSERVATION").unwrap(),
    );
    std::fs::write(path.join(name), b"ready").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !path.join(format!("{name}.ok")).exists() {
        assert!(Instant::now() < deadline, "waiting for database snapshot");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The ordinary update path must produce an observation the real server
/// accepts. Capture its immutable request before dispatching it over HTTP.
async fn progress(state: &mut State, id: Uuid, stop: bool) -> (u64, u64) {
    drop(update_player(
        state,
        if stop {
            PlayerMessage::Stop
        } else {
            PlayerMessage::ProgressHeartbeat
        },
    ));
    let request = state.domains.player.state.ordinary_observations[&id]
        .pending()
        .expect("ordinary progress")
        .clone();
    assert_eq!(
        request.terminal,
        if stop {
            OrdinaryViewingTerminal::Stop
        } else {
            OrdinaryViewingTerminal::Heartbeat
        }
    );
    let path = format!(
        "/api/v1/watch/viewings/{}/observations",
        request.binding.viewing_id
    );
    let receipt: OrdinaryViewingReceipt =
        state.companion_api.post(&path, &request).await.unwrap();
    assert_eq!(receipt.playback_closed, stop);
    assert!(!receipt.completion_applied);
    assert!(
        state
            .domains
            .player
            .state
            .ordinary_observations
            .get_mut(&id)
            .unwrap()
            .acknowledge(&request, &receipt)
    );
    (request.local_engine_generation, request.event_sequence)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run scripts/dev/story-playback.sh with a disposable database"]
async fn story_live_player() {
    use edit::{Binding, Draft, Instructions, Save, Scene};
    assert_eq!(std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(), Ok("1"));
    let (url, account, token, first, current, binding): (
        String,
        Uuid,
        String,
        Uuid,
        Uuid,
        OrdinaryViewingBinding,
    ) = serde_json::from_reader(std::io::stdin().lock())
        .expect("Story trial input");
    assert_eq!(url::Url::parse(&url).unwrap().host_str(), Some("127.0.0.1"));
    let (mut state, _, _) = super::super::tests::fixture_with_login(
        &url,
        Some(account),
        token,
        current,
    )
    .await;
    let mut visit = state.story.visit.take().unwrap();
    // Use the same ticket and film negotiation as the ordinary player.
    // Returning must leave the original transport and engine intact.
    let position = Duration::from_secs(7);
    let file = resolve_playback_stream_source(
        state.api_service.clone(),
        url,
        current,
        position,
        None,
        false,
    )
    .await
    .expect("obtain a ticket for the ordinary episode")
    .with_playback_defaults(Some(
        ferrex_core::api::types::playback_defaults::PlaybackDefaults {
            language: Some("en".into()),
            ..Default::default()
        },
    ))
    .with_start_paused(true);
    let player = &mut state.domains.player.state;
    let delivery = binding.delivery_id;
    player.current_media_id = Some(binding.media_id);
    player.current_media.as_mut().unwrap().media_id = binding.media_id;
    player.identified_playback =
        Some(IdentifiedPlaybackBinding::Ordinary(binding.clone()));
    player
        .ordinary_observations
        .insert(delivery, OrdinaryObservationQueue::new(binding));
    player.test_snapshot = None;
    player.backend_request = BackendRequest::NativeWindowProbe;
    player.video_opt = Some(
        open_playback_session(
            &file,
            position,
            player.playback_generation,
            player.backend_request,
        )
        .unwrap(),
    );
    player.set_playback_source(file);
    let attempt = player.playback_attempt;
    assert!(parent(&mut state, true).await.abs_diff(7_000) < 500);
    // Both source files default to Japanese, but the English program
    // track moves between stream indices. Let the real decoder settle.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let p = &state.domains.player.state;
        if ReturnPoint::track_languages(p).0.as_deref() == Some("en") {
            break;
        }
        assert!(Instant::now() < deadline, "automatic dub did not settle");
        tokio::time::sleep(Duration::from_millis(30)).await;
        parent(&mut state, true).await;
    }
    let audio = state
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .tracks
        .selected_audio
        .clone()
        .expect("an active soundtrack");
    drop(update_player(
        &mut state,
        PlayerMessage::SeekTo(Duration::from_secs(11)),
    ));
    let start = parent(&mut state, true).await;
    assert!(start.abs_diff(11_000) < 500);
    let (engine, sequence) = progress(&mut state, delivery, false).await;
    barrier("entered").await;
    let load = visit.load_source(None);
    deliver(&mut visit, &mut state, load).await;
    assert!(state.domains.player.state.story.available);
    assert!(!state.domains.player.state.story.enabled);
    // A first visit can request a real image without enabling Story.
    // Previewing it (even selecting a start) must leave this session and
    // its ordinary position intact until a normal Play command is sent.
    assert!(visit.connection.anchor(current).await.unwrap().is_none());
    let started = Instant::now();
    let choice = first_visit_picture(
        visit.connection.clone(),
        state.domains.player.state.current_media_id.unwrap(),
        current,
        start,
    )
    .await;
    eprintln!(
        "Story trial first picture decoded in {:?}",
        started.elapsed()
    );
    visit.connection.recover(&choice).await.unwrap();
    assert!(visit.connection.anchor(current).await.unwrap().is_none());
    assert!(!visit.connection.source(current).await.unwrap().enabled);
    assert_eq!(parent(&mut state, true).await, start);
    eprintln!(
        "Story trial opened a private first-visit picture without moving the decoder"
    );
    // No Story history, an automatic English dub, and a moving parent.
    // The action must work on its own without the menu or any opt-in.
    let before_cc = state
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .tracks
        .selected_subtitle
        .clone();
    state
        .domains
        .player
        .state
        .video_opt
        .as_mut()
        .unwrap()
        .set_paused(false);
    let deadline = Instant::now() + Duration::from_secs(16);
    let last = loop {
        let at = parent(&mut state, false).await;
        let task = visit.advance(&mut state);
        deliver(&mut visit, &mut state, task).await;
        if at >= 13_250 {
            break at;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(55)).await;
    };
    assert!(!state.domains.player.state.story.open);
    let start_request = Instant::now();
    choose(&mut visit, &mut state, Action::Exchange).await;
    // Only a pending request can still be waiting for the pause.
    // Surface a rejected action below instead of timing out on playback.
    if matches!(visit.requested, Some((Action::Exchange, _))) {
        parent(&mut state, true).await;
        let task = visit.advance(&mut state);
        deliver(&mut visit, &mut state, task).await;
    }
    if visit.active.is_none() {
        let story = &state.domains.player.state.story;
        panic!(
            "missing first exchange at {last}, window {:?}, blocked {:?}, status {:?}, busy {}",
            visit.navigation.window.at(last),
            story.exchange_blocked,
            story.status,
            story.busy
        );
    }
    let replay = &visit.active.as_ref().unwrap().prepared.reel;
    assert_eq!(replay.clips, 1);
    assert!(
        replay.moments[0].source_ms >= start
            && replay.moments[0].source_ms <= 12_000
    );
    assert!(replay.moments[0].source_ms + replay.duration_ms <= last);
    let prepared = start_request.elapsed();
    let (windows, returned) = play(&mut visit, &mut state, false).await;
    assert_eq!(windows, 1);
    let (from, resumed) = resumed_parent(&mut state, returned).await;
    assert!(from.abs_diff(last) < 600);
    let player = &mut state.domains.player.state;
    assert_eq!(
        player.playback_snapshot().unwrap().tracks.selected_subtitle,
        before_cc
    );
    assert_eq!(
        ReturnPoint::track_languages(player).0.as_deref(),
        Some("en")
    );
    assert!(
        !player.story.enabled && !player.story.open && !player.story.exchange
    );
    player.video_opt.as_mut().unwrap().set_paused(true);
    parent(&mut state, true).await;
    eprintln!(
        "Story first-visit exchange prepared in {prepared:?}, moving again in {:?}, drift {} ms",
        returned.elapsed(),
        resumed.abs_diff(last)
    );
    drop(update_player(
        &mut state,
        PlayerMessage::SeekTo(Duration::from_millis(start)),
    ));
    let start = parent(&mut state, true).await;
    assert!(start.abs_diff(11_000) < 500);
    // parent() waits on the native video itself. The real window loop
    // also projects the completed seek onto the controls. This event
    // must not send a progress heartbeat during the private trial.
    drop(update_player(
        &mut state,
        PlayerMessage::PlaybackEventsReady,
    ));
    assert!(ReturnPoint::paused(&state.domains.player.state).is_some());
    // Simulate the one-shot detail intent after the ordinary player has
    // acknowledged its target. Neither the resume offset nor enrollment
    // should confer permission to play scenes from an unseen episode.
    visit.catch_up = Some(super::super::pause::CatchUp::new(start));
    let enter = visit.advance(&mut state);
    deliver(&mut visit, &mut state, enter).await;
    let story = &state.domains.player.state.story;
    assert!(story.open && !story.enabled && !story.busy);
    assert!(visit.active.is_none());
    choose(&mut visit, &mut state, Action::Enable).await;
    let story = &state.domains.player.state.story;
    assert!(story.enabled && story.pause.confirm_earlier);
    assert!(!story.pause.include_earlier && visit.active.is_none());
    assert_eq!(story.choices()[0].0, Action::Back);
    assert_eq!(parent(&mut state, true).await, start);
    choose(&mut visit, &mut state, Action::ConfirmEarlier).await;
    let reel = &visit
        .active
        .as_ref()
        .expect("confirmed earlier recap")
        .prepared
        .reel;
    assert!(
        !reel.moments.is_empty()
            && reel.moments.iter().all(|m| m.episode == Some(1))
    );
    assert!(play(&mut visit, &mut state, false).await.0 >= 1);
    assert!(visit.last_replay.is_none());
    assert!(parent(&mut state, true).await.abs_diff(start) < 100);
    choose(&mut visit, &mut state, Action::Open).await;
    choose(&mut visit, &mut state, Action::Earlier).await;
    let pause = &state.domains.player.state.story.pause;
    assert!(!pause.include_earlier);
    assert_eq!(
        pause.context.as_ref().unwrap().recap,
        Some(StoryMiss::NoCoverage)
    );
    choose(&mut visit, &mut state, Action::Back).await;
    eprintln!(
        "Story trial paused detail start, opt-in, one-visit recap, no inherited coverage"
    );

    // A previous episode watched on a different screen. For this episode,
    // samples must come from a moving native decoder.
    let earlier = visit.connection.source(first).await.unwrap();
    visit
        .connection
        .coverage(&StoryCoverage {
            file_id: first,
            revision: earlier.revision.clone(),
            spans: vec![StoryRange {
                start_ms: 0,
                end_ms: 5_000,
            }],
        })
        .await
        .unwrap();
    state
        .domains
        .player
        .state
        .video_opt
        .as_mut()
        .unwrap()
        .set_paused(false);
    for pause_at in [13_250, 17_000] {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let at = parent(&mut state, false).await;
            let task = visit.advance(&mut state);
            deliver(&mut visit, &mut state, task).await;
            if at >= pause_at {
                break;
            }
            assert!(Instant::now() < deadline, "episode did not advance");
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
        choose(&mut visit, &mut state, Action::Open).await;
        if pause_at == 17_000 {
            break;
        }
        // A single common noun is too weak for automatic playback.
        // Exercise the actual preview, chosen query and protected reader.
        let before = parent(&mut state, true).await;
        choose(&mut visit, &mut state, Action::Callback).await;
        assert!(visit.active.is_none());
        assert_eq!(state.domains.player.state.story.threads, ["envelope"]);
        assert_eq!(parent(&mut state, true).await, before);
        choose(&mut visit, &mut state, Action::Follow(0)).await;
        let reel = &visit.active.as_ref().unwrap().prepared.reel;
        assert_eq!(reel.clips, 2);
        assert_eq!(reel.moments[0].episode, Some(1));
        assert_eq!(reel.moments[1].episode, Some(2));
        let (windows, pressed) = play(&mut visit, &mut state, true).await;
        assert_eq!(windows, 1);
        let (from, _) = resumed_parent(&mut state, pressed).await;
        assert_eq!(from, before);
        eprintln!(
            "Story trial selected a literal search after an ambiguous line"
        );
    }
    let anchor = parent(&mut state, true).await;
    let began = Instant::now();
    choose(&mut visit, &mut state, Action::Callback).await;
    let elapsed = began.elapsed();
    let first_clip = visit
        .active
        .as_ref()
        .expect("earlier line")
        .prepared
        .reel
        .clone();
    assert_eq!(first_clip.moments[0].episode, Some(1));
    assert!(first_clip.duration_ms <= 5000);
    let (windows, returned) = play(&mut visit, &mut state, false).await;
    assert_eq!(windows, 1);
    let (from, continued) = resumed_parent(&mut state, returned).await;
    assert_eq!(from, anchor);
    eprintln!(
        "Story trial prepare={elapsed:?} return_to_playing={:?} delta_ms={}",
        returned.elapsed(),
        continued.abs_diff(anchor)
    );

    state
        .domains
        .player
        .state
        .video_opt
        .as_mut()
        .unwrap()
        .set_paused(true);
    let anchor = parent(&mut state, true).await;
    let began = Instant::now();
    for _ in 0..2 {
        let task = visit.advance(&mut state);
        deliver(&mut visit, &mut state, task).await;
    }
    let story = &state.domains.player.state.story;
    let card = story
        .pause
        .context
        .as_ref()
        .expect("automatic pause after native replay");
    assert!(!story.open && story.pause.visible(true));
    assert!(!story.pause.line_revealed);
    assert_eq!(story.pause.follow_phrase(), Some("blue envelope"));
    assert_eq!(card.earlier.as_ref().unwrap().episode, Some(1));
    assert!(card.line.as_ref().unwrap().text.contains("blue envelope"));
    assert!(card.recent_ms >= 1_000);
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);
    eprintln!(
        "Story trial auto pause and concealed quote in {:?} including debounce",
        began.elapsed()
    );
    // Use the one passive offer before visiting the menu. It must
    // return to the exact paused decoder without any manual search.
    let token = state.domains.player.state.story.pause.token.unwrap();
    use ferrex_player_playback::story::OnPause;
    choose(
        &mut visit,
        &mut state,
        Action::OnPause(token, OnPause::Callback),
    )
    .await;
    assert_eq!(
        visit.active.as_ref().unwrap().prepared.reel.moments[0].episode,
        Some(1)
    );
    assert_eq!(play(&mut visit, &mut state, false).await.0, 1);
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);
    choose(&mut visit, &mut state, Action::Open).await;
    for action in [
        EditAction::Open,
        EditAction::Compose,
        EditAction::LastReplay,
    ] {
        choose(&mut visit, &mut state, Action::Edit(action)).await;
    }
    let editor = &state.domains.player.state.story.edits;
    assert_eq!(editor.additional[0].file_id, first);
    assert_eq!(editor.draft[0].start_ms, first_clip.moments[0].source_ms);
    assert_eq!(
        editor.draft[0].end_ms - editor.draft[0].start_ms,
        first_clip.duration_ms
    );
    choose(&mut visit, &mut state, Action::Back).await;
    choose(&mut visit, &mut state, Action::Back).await;
    choose(&mut visit, &mut state, Action::BrowseThreads).await;
    assert_eq!(state.domains.player.state.story.threads, ["blue envelope"]);
    choose(&mut visit, &mut state, Action::Follow(0)).await;
    assert_eq!(visit.active.as_ref().unwrap().prepared.reel.clips, 2);
    let (windows, back) = play(&mut visit, &mut state, true).await;
    assert_eq!(windows, 1);
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);
    eprintln!(
        "Story trial Back to paused original in {:?}",
        back.elapsed()
    );
    assert!(first_clip.moments[0].source_ms < 5_000);

    // No second automatic prompt after a return. The manual menu is
    // still available on the original decoder.
    for _ in 0..2 {
        let task = visit.advance(&mut state);
        deliver(&mut visit, &mut state, task).await;
    }
    assert!(!state.domains.player.state.story.pause.visible(true));
    choose(&mut visit, &mut state, Action::Open).await;
    choose(&mut visit, &mut state, Action::Recent).await;
    let recent = &visit
        .active
        .as_ref()
        .expect("recent replay without subtitles")
        .prepared
        .reel;
    assert_eq!(recent.moments.len(), 1);
    assert_eq!(recent.moments[0].episode, Some(2));
    assert!(recent.moments[0].source_ms + recent.duration_ms <= anchor);
    let (windows, _) = play(&mut visit, &mut state, false).await;
    assert_eq!(windows, 1);
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);

    // A standalone exchange uses the recent foreground clock. It must use
    // the chosen dub, select captions before releasing the private decoder,
    // and preserve the ordinary subtitle setting and position on return.
    assert!(state.domains.player.state.story.tools);
    let original_cc = state
        .domains
        .player
        .state
        .playback_snapshot()
        .unwrap()
        .tracks
        .selected_subtitle
        .clone();
    let began = Instant::now();
    choose(&mut visit, &mut state, Action::Exchange).await;
    if visit.active.is_none() {
        let story = &state.domains.player.state.story;
        panic!(
            "missing paused exchange at {anchor}, window {:?}, blocked {:?}, status {:?}, busy {}",
            visit.navigation.window.at(anchor),
            story.exchange_blocked,
            story.status,
            story.busy
        );
    }
    let clip = &visit.active.as_ref().unwrap().prepared.reel;
    assert_eq!(clip.clips, 1);
    assert_eq!(clip.moments.len(), 1);
    assert_eq!(clip.moments[0].episode, Some(2));
    assert!(
        clip.moments[0].source_ms >= 11_000
            && clip.moments[0].source_ms + clip.duration_ms <= anchor
    );
    let prepared = began.elapsed();
    assert_eq!(play(&mut visit, &mut state, false).await.0, 1);
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);
    let player = &state.domains.player.state;
    assert_eq!(
        player.playback_snapshot().unwrap().tracks.selected_subtitle,
        original_cc
    );
    assert_eq!(
        ReturnPoint::track_languages(player).0.as_deref(),
        Some("en")
    );
    assert!(!player.story.exchange && !player.story.open);
    eprintln!(
        "Story exchange CC prepared in {prepared:?}, returned to original audio, captions and pause"
    );

    // Repeated visits force a second window even on short test footage.
    let binding = Binding {
        file_id: current,
        revision: visit.source.as_ref().unwrap().revision.clone(),
    };
    let draft = Draft {
        sources: vec![binding],
        instructions: Instructions {
            scenes: vec![Scene {
                source: 0,
                start_ms: 1_000,
                end_ms: 1_750,
            }],
            order: vec![0; 13],
            links: vec![],
        },
    };
    let manifest = visit.connection.draft(&draft).await.unwrap();
    let saved = visit
        .connection
        .save(&Save {
            name: "A short cut".to_owned(),
            manifest,
            sources: draft.sources,
        })
        .await
        .unwrap();
    choose(&mut visit, &mut state, Action::Open).await;
    for action in [
        EditAction::Open,
        EditAction::Select(saved.id),
        EditAction::Restart,
    ] {
        choose(&mut visit, &mut state, Action::Edit(action)).await;
    }
    assert_eq!(play(&mut visit, &mut state, false).await.0, 2);
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);
    let stored = visit.connection.saved(current).await.unwrap();
    assert_eq!(stored[0].position_ms, saved.duration_ms);
    let p = &state.domains.player.state;
    assert_eq!(p.playback_attempt, attempt);
    assert_eq!(ReturnPoint::track_languages(p).0.as_deref(), Some("en"));
    assert_eq!(
        p.playback_snapshot()
            .unwrap()
            .tracks
            .selected_audio
            .as_ref(),
        Some(&audio)
    );
    eprintln!(
        "Story trial retained automatically selected English on the original decoder"
    );
    assert!(p.pending_eof.is_none());
    assert_eq!(p.ordinary_observations.len(), 1);
    assert!(p.ordinary_observations[&delivery].pending().is_none());
    assert_eq!(
        p.ordinary_observations[&delivery]
            .last_sample()
            .unwrap()
            .event_sequence,
        sequence
    );
    barrier("returned").await;
    let (resumed, after) = progress(&mut state, delivery, false).await;
    assert_eq!(engine, resumed);
    assert!(after > sequence);
    assert_eq!(progress(&mut state, delivery, true).await.0, engine);
    eprintln!(
        "Story trial retained the same engine and ledger delivery, sequence {sequence} to {after}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run scripts/dev/story-playback.sh with a disposable database"]
async fn story_live_party() {
    use ferrex_core::player_prelude::MovieID;
    use ferrex_remote_core::party::{PartyRequest, PartySnapshot};
    assert_eq!(std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(), Ok("1"));
    let (url, account, token, admission, snapshot): (
        String,
        Uuid,
        String,
        PartyRequest,
        PartySnapshot,
    ) = serde_json::from_reader(std::io::stdin().lock())
        .expect("party trial input");
    assert_eq!(url::Url::parse(&url).unwrap().host_str(), Some("127.0.0.1"));
    let work = std::path::PathBuf::from(
        std::env::var_os("FERREX_STORY_OBSERVATION").unwrap(),
    );
    let media = snapshot.target().unwrap();
    let host = snapshot.host();
    let position = Duration::from_micros(snapshot.timeline.position_us);
    let (mut state, _, _) = super::super::tests::fixture_with_login(
        &url,
        Some(account),
        token,
        media.file,
    )
    .await;
    let file = resolve_playback_stream_source(
        state.api_service.clone(),
        url,
        media.file,
        position,
        None,
        true,
    )
    .await
    .expect("ordinary party stream")
    .with_start_paused(true);
    let p = &mut state.domains.player.state;
    let movie = MediaID::Movie(MovieID(media.item));
    p.current_media_id = Some(movie);
    p.current_media.as_mut().unwrap().media_id = movie;
    p.test_snapshot = None;
    p.backend_request = BackendRequest::NativeWindowProbe;
    p.video_opt = Some(
        open_playback_session(
            &file,
            position,
            p.playback_generation,
            p.backend_request,
        )
        .unwrap(),
    );
    p.set_playback_source(file);
    let owner = p.video_opt.as_ref().unwrap().native_owner_identity();
    let anchor = parent(&mut state, true).await;
    assert!(anchor.abs_diff(18_000) < 500);
    barrier("parked").await;
    let time = std::fs::read_to_string(work.join("parked.ok"))
        .unwrap()
        .parse()
        .unwrap();
    party::test_story_admission(&mut state, admission, snapshot, time);
    state.story.visit = None;
    let mut visit = Visit::discover(&state, media.file).expect("party visit");
    let load = visit.load_source(None);
    deliver(&mut visit, &mut state, load).await;
    let controls = &state.domains.player.state.story;
    assert!(controls.shared && controls.available && !controls.can_manage);
    choose(&mut visit, &mut state, Action::Open).await;
    choose(&mut visit, &mut state, Action::Recap).await;
    let reel = &visit
        .active
        .as_ref()
        .expect("common interval")
        .prepared
        .reel;
    let id = reel.id;
    assert_eq!((reel.clips, reel.duration_ms), (1, 5000));
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut first = None;
    let mut furthest = 0;
    while visit.active.is_some() {
        assert!(visit.attached(&state));
        let task = visit.poll(&mut state);
        deliver(&mut visit, &mut state, task).await;
        let p = &state.domains.player.state;
        if let Some(r) = &p.story.replay {
            assert!(p.playback_snapshot().unwrap().is_paused());
            if !r.paused && r.elapsed_ms >= 250 {
                let now = crate::remote::server_now(&state).unwrap();
                first.get_or_insert(now.saturating_sub(r.elapsed_ms * 1000));
                furthest = furthest.max(r.elapsed_ms);
            }
        }
        if !host && furthest >= 2_000 {
            choose(&mut visit, &mut state, Action::Back).await;
            break;
        }
        assert!(Instant::now() < deadline, "party replay stalled");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let returned = crate::remote::server_now(&state).unwrap();
    assert!(visit.active.is_none());
    assert!(
        (700..4_250).contains(&furthest),
        "party did not return early at {furthest} ms"
    );
    assert!(parent(&mut state, true).await.abs_diff(anchor) < 100);
    let p = &state.domains.player.state;
    assert_eq!(p.video_opt.as_ref().unwrap().native_owner_identity(), owner);
    assert!(
        p.story.replay.is_none()
            && !p.story.open
            && p.ordinary_observations.is_empty()
    );
    assert!(party::story_room(&state).is_some_and(|room| room.ready));
    std::fs::write(
        work.join("observed"),
        serde_json::to_vec(&(id, first.unwrap(), returned)).unwrap(),
    )
    .unwrap();
    barrier("returned").await;
}
