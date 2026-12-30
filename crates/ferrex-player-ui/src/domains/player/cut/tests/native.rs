//! Exercise the entire pause → authenticated interval → resume path. The
//! older file is served only over loopback and only to its fresh ticket.
use super::*;
use ferrex_player_api::testing::TestApiService;
use ferrex_player_playback::{
    contract::{BackendRequest, PlaybackSource},
    video::open_playback_session,
};
use futures::StreamExt;
use std::{path::Path, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

async fn serve(listener: TcpListener, file: Uuid, bytes: Vec<u8>) {
    // The demuxer can ask for the index at EOF before it stops reading
    // from the first request. A blocked write must not hold up that seek.
    let bytes = Arc::new(bytes);
    let mut replies = tokio::task::JoinSet::new();
    while let Ok((socket, _)) = listener.accept().await {
        let mut socket = BufReader::new(socket);
        let mut lines = (&mut socket).lines();
        let path = format!("GET /api/v1/stream/{file} ");
        assert!(lines.next_line().await.unwrap().unwrap().starts_with(&path));
        let mut authorized = false;
        let mut lo = 0;
        let mut hi = bytes.len() - 1;
        let mut partial = false;
        while let Some(line) = lines.next_line().await.unwrap() {
            if line.is_empty() {
                break;
            }
            if line.eq_ignore_ascii_case("Authorization: Bearer cut-fixture") {
                authorized = true;
            }
            if let Some(range) =
                line.to_ascii_lowercase().strip_prefix("range: bytes=")
            {
                let (from, to) = range.split_once('-').unwrap();
                lo = from.parse().unwrap();
                hi = to.parse::<usize>().unwrap_or(hi).min(hi);
                partial = true;
            }
        }
        assert!(
            authorized,
            "the original episode needs its own playback ticket"
        );
        let status = if partial {
            format!(
                "206 Partial Content\r\nContent-Range: bytes {lo}-{hi}/{}",
                bytes.len()
            )
        } else {
            "200 OK".into()
        };
        let header = format!(
            "HTTP/1.1 {status}\r\nContent-Type: video/x-matroska\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            hi + 1 - lo
        );
        let bytes = Arc::clone(&bytes);
        replies.spawn(async move {
            if socket.write_all(header.as_bytes()).await.is_ok() {
                let _ = socket.write_all(&bytes[lo..=hi]).await;
            }
        });
    }
}

async fn play_to_the_last_frame(
    state: &mut State,
    end: &mut Ending,
    path: &Path,
) {
    let p = &mut state.domains.player.state;
    p.test_snapshot = None;
    p.current_media_id = Some(end.previous.key.media);
    p.current_media.as_mut().unwrap().media_id = end.previous.key.media;
    p.backend_request = BackendRequest::NativeWindowProbe;
    let file = PlaybackSource::new(url::Url::from_file_path(path).unwrap());
    p.video_opt = Some(
        open_playback_session(
            &file,
            Duration::ZERO,
            p.playback_generation,
            p.backend_request,
        )
        .unwrap(),
    );
    p.set_playback_source(file);
    let deadline = Instant::now() + Duration::from_secs(18);
    loop {
        let session = state.domains.player.state.video_opt.as_mut().unwrap();
        session.synchronize_snapshot();
        let last = session.snapshot().state == PlaybackState::Ended;
        observe(state, Instant::now());
        assert!(!modal(state));
        if last {
            break;
        }
        assert!(Instant::now() < deadline, "the first episode never ended");
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
    let mut reel = state.cut.watch.take().expect("local viewing").reel;
    end.previous.tracks = reel.tracks.take();
    end.previous.pictures = reel.finish();
    assert!(
        !end.previous.pictures.is_empty(),
        "the decoder never yielded a watched moment"
    );
    assert!(
        end.previous
            .pictures
            .iter()
            .all(|m| m.end <= Duration::from_millis(10_100))
    );
    end.selected = end.previous.pictures.len() - 1;
    drop(state.domains.player.state.video_opt.take());
}

async fn pump(state: &mut State) {
    tokio::time::sleep(Duration::from_millis(8)).await;
    drop(super::super::super::update::update_player(
        state,
        PlayerMessage::PlaybackEventsReady,
    ));
    drop(synchronize(state));
}

fn act(state: &mut State, action: Action) -> Task<DomainMessage> {
    let scope = state.cut.end.as_ref().unwrap().id;
    update(
        state,
        Message {
            scope,
            event: Event::Act(action),
        },
    )
    .task
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires linked libmpv and FERREX_TEST_NULL_OUTPUT=1"]
async fn looking_back_on_a_live_handoff_preserves_the_exact_frame_and_history()
{
    assert_eq!(std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref(), Ok("1"));
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ferrex-transcode/src/hardware/films/hd.mkv")
        .canonicalize()
        .unwrap();
    let (mut state, mut end) = film().await;
    episodes(&mut end);
    play_to_the_last_frame(&mut state, &mut end, &path).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = TestApiService::new(format!(
        "http://{}",
        listener.local_addr().unwrap()
    ));
    api.set_playback_ticket("cut-fixture");
    let server = tokio::spawn(serve(
        listener,
        end.previous.file.unwrap(),
        std::fs::read(&path).unwrap(),
    ));
    state.api_service = Arc::new(api);

    let next = MediaID::Episode(end.next.as_ref().unwrap().id);
    let p = &mut state.domains.player.state;
    p.test_snapshot = None;
    p.current_media_id = Some(next);
    p.current_media.as_mut().unwrap().media_id = next;
    p.current_media.as_mut().unwrap().id = Uuid::new_v4();
    p.playback_generation = p.playback_generation.next().unwrap();
    p.backend_request = BackendRequest::NativeWindowProbe;
    let file = PlaybackSource::new(url::Url::from_file_path(path).unwrap());
    p.video_opt = Some(
        open_playback_session(
            &file,
            Duration::ZERO,
            p.playback_generation,
            p.backend_request,
        )
        .unwrap(),
    );
    p.set_playback_source(file);
    let owner = p.video_opt.as_ref().unwrap().native_owner_identity();
    // The opening timeout begins when the next episode is requested.
    end.phase = Phase::Opening;
    end.since = Instant::now();
    state.cut.end = Some(Box::new(end));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !can_cross(&state)
        || state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .position
            < Duration::from_millis(900)
    {
        assert!(Instant::now() < deadline, "successor never opened");
        pump(&mut state).await;
    }
    let key = Key::current(&state);
    drop(act(&mut state, Action::Return));
    loop {
        pump(&mut state).await;
        let end = state.cut.end.as_ref().unwrap();
        if end.phase == Phase::Held
            && end
                .frozen
                .as_ref()
                .is_some_and(|f| f.settled && f.image.is_some())
        {
            break;
        }
        assert!(Instant::now() < deadline, "no picture of the settled pause");
    }
    let at = state.cut.end.as_ref().unwrap().frozen.as_ref().unwrap().at;
    while state.cut.end.as_ref().unwrap().selected > 0 {
        drop(act(&mut state, Action::Earlier));
    }
    let mut messages =
        iced_runtime::task::into_stream(act(&mut state, Action::Replay))
            .unwrap();
    while let Some(action) = messages.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Cut(message),
        )) = action
        {
            drop(update(&mut state, message));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(14);
    let mut saw_play = false;
    let mut requested_pause = false;
    let mut resumed_replay = false;
    loop {
        pump(&mut state).await;
        let p = &state.domains.player.state;
        let end = state.cut.end.as_ref().unwrap();
        assert_eq!(end.error, None);
        assert_eq!(end.selected, 0);
        assert_eq!(end.phase, Phase::Held);
        assert_eq!(Key::current(&state), key);
        assert!(p.ordinary_observations.is_empty() && p.pending_eof.is_none());
        let paused = p.playback_snapshot().unwrap();
        assert!(paused.is_paused());
        assert_eq!(paused.position, at);
        let Some(Clip::Playing(active)) = end.clip.as_ref() else {
            break;
        };
        let excerpt = active.snapshot(p).unwrap();
        saw_play |= excerpt.is_playing()
            && excerpt.position > Duration::from_millis(500);
        if !requested_pause
            && excerpt.is_playing()
            && excerpt.position > Duration::from_millis(200)
        {
            requested_pause = true;
            drop(act(&mut state, Action::Activate));
        } else if requested_pause && !resumed_replay && excerpt.is_paused() {
            resumed_replay = true;
            drop(act(&mut state, Action::Activate));
        }
        assert!(Instant::now() < deadline, "the interval did not finish");
    }
    assert!(
        saw_play && resumed_replay,
        "the private player must pause and continue independently"
    );
    assert!(!server.is_finished());
    server.abort();
    drop(act(&mut state, Action::Forward));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        pump(&mut state).await;
        let p = &state.domains.player.state;
        assert_eq!(
            p.video_opt.as_ref().unwrap().native_owner_identity(),
            owner
        );
        let s = p.playback_snapshot().unwrap();
        if s.is_playing() && s.position > at {
            assert!(s.position - at < Duration::from_secs(1));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the parked episode did not resume"
        );
    }
}
