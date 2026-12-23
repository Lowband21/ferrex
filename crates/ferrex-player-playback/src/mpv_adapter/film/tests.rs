//! What the viewer sees when mpv cannot go on with a film, and what is left of
//! what they chose once it goes on. There is no mpv here; it says what each
//! test makes it say.
use super::{super::companion_controls::tests::fixture, *};
use crate::{
    automatic_tracks::AutomaticTracks,
    companion_receiver::{NativeAction, ReceiverRejection},
    contract::DurationDelta,
    film::tests::{SIZE, draws, opened, plays, refuses, says},
};
use ferrex_core::api::types::playback_defaults::{
    PlaybackDefaults, SubtitleMode,
};
use ferrex_player_api::{services::api::FilmReply, testing::TestApiService};
use ferrex_player_mpv::{MpvEndFile, MpvError, MpvObservationId};
use serde_json::{Value, json};
use tokio::time::sleep;

const HERE: Duration = Duration::from_secs(600);
const LONG: Duration = Duration::from_secs(5400);

fn api() -> TestApiService {
    TestApiService::new("https://ferrex.example")
}

/// mpv in the middle of a film that the server opened like this.
async fn playing(
    api: &TestApiService,
    answer: FilmReply,
) -> MpvPlaybackAdapter {
    let source = opened(api, answer).await.unwrap();
    let mut adapter = fixture();
    let defaults = Some(PlaybackDefaults::default());
    adapter.automatic_tracks = AutomaticTracks::new(defaults);
    adapter.playing = Playing::new(&source, HERE, None);
    begins(&mut adapter);
    adapter.handle_event(tells("duration", json!(LONG.as_secs_f64())));
    adapter.handle_event(tells("time-pos", json!(HERE.as_secs_f64())));
    opens(&mut adapter);
    adapter
}

fn begins(adapter: &mut MpvPlaybackAdapter) {
    adapter.handle_event(MpvEvent::StartFile {
        playlist_entry_id: 1,
    });
}

fn opens(adapter: &mut MpvPlaybackAdapter) {
    let stream = film(adapter).film.start().stream.is_some();
    let tracks = if stream { stream_tracks() } else { tracks() };
    adapter.handle_event(tells("track-list", tracks));
    adapter.handle_event(MpvEvent::FileLoaded);
    adapter.poll_events();
}

/// Has the film go on in the form that waits for mpv. There is only no mpv to
/// load it.
fn goes_on(adapter: &mut MpvPlaybackAdapter) -> PlaybackSource {
    let (source, position) = adapter.next_film().unwrap();
    let defaults = Some(PlaybackDefaults::default());
    let source = source.with_playback_defaults(defaults);
    adapter.submit_load(&source, position).unwrap_err();
    begins(adapter);
    opens(adapter);
    source
}

fn tracks() -> Value {
    json!([
        {"type": "video", "id": 1, "ff-index": 0, "selected": true},
        {"type": "audio", "id": 1, "ff-index": 1, "lang": "en",
         "selected": true},
        {"type": "audio", "id": 2, "ff-index": 2, "lang": "es"},
        {"type": "audio", "id": 3, "ff-index": 5, "lang": "es",
         "title": "Commentary"},
        {"type": "sub", "id": 1, "ff-index": 3, "lang": "en"},
    ])
}

/// The same soundtracks in a stream of the film.
fn stream_tracks() -> Value {
    json!([
        {"type": "audio", "id": 1, "ff-index": 0, "lang": "es",
         "title": "Commentary", "selected": true},
        {"type": "video", "id": 1, "ff-index": 1, "selected": true},
        {"type": "audio", "id": 2, "ff-index": 2, "lang": "en",
         "title": "en"},
        {"type": "audio", "id": 3, "ff-index": 3, "lang": "es",
         "title": "es"},
    ])
}

/// One subtitle track in the film, one that the server draws, a file, and
/// another one for the server.
fn subtitles() -> Value {
    let file = "?subtitle=film.de.srt&format=srt";
    json!([
        {"choice": {"track": 3}, "language": "en",
         "delivery": {"from": "player", "name": "en"}},
        {"choice": {"track": 4}, "language": "es", "forced": true,
         "delivery": {"from": "server"}},
        {"choice": {"file": "film.de.srt"}, "language": "de", "title": "de",
         "delivery": {"from": "file", "address": file, "format": "srt"}},
        {"choice": {"track": 6}, "language": "fr",
         "delivery": {"from": "server"}},
    ])
}

fn node(value: Value) -> MpvNode {
    match value {
        Value::Null => MpvNode::Null,
        Value::Bool(flag) => flag.into(),
        Value::String(text) => text.into(),
        Value::Number(number) => match number.as_i64() {
            Some(number) => number.into(),
            None => number.as_f64().unwrap().into(),
        },
        Value::Array(values) => {
            MpvNode::Array(values.into_iter().map(node).collect())
        }
        Value::Object(fields) => MpvNode::Map(
            fields
                .into_iter()
                .map(|(name, value)| (name, node(value)))
                .collect(),
        ),
    }
}

fn tells(name: &str, value: Value) -> MpvEvent {
    MpvEvent::PropertyChanged(MpvPropertyChange {
        id: MpvObservationId::new(1),
        name: name.into(),
        value: Some(node(value)),
        registered: true,
    })
}

fn ends(reason: MpvEndFileReason) -> MpvEvent {
    let failed = reason == MpvEndFileReason::Error;
    MpvEvent::EndFile(MpvEndFile {
        reason,
        error: failed.then_some(MpvError {
            code: -13,
            description: "loading failed",
        }),
        playlist_entry_id: 1,
        playlist_insert_id: 0,
        playlist_insert_count: 0,
    })
}

async fn until(
    adapter: &mut MpvPlaybackAdapter,
    happens: impl Fn(&MpvPlaybackAdapter) -> bool,
) {
    for _ in 0..1000 {
        adapter.poll_events();
        if happens(adapter) {
            return;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("{:?}", adapter.snapshot)
}

fn film(adapter: &MpvPlaybackAdapter) -> &Playing {
    adapter.playing.as_ref().unwrap()
}

/// The number in the file of the soundtrack that the viewer chose.
fn sound(adapter: &MpvPlaybackAdapter) -> Option<u32> {
    let (id, _) = adapter.automatic_tracks.chosen();
    film(adapter).numbers.as_ref()?.get(id?).copied()
}

fn selected(adapter: &MpvPlaybackAdapter) -> Option<&str> {
    let tracks = &adapter.snapshot.tracks;
    let id = tracks.selected_subtitle.as_ref()?;
    let track = tracks.subtitles.iter().find(|track| track.id == *id);
    track.unwrap().language.as_deref()
}

/// The last short sentence for the viewer.
fn told(adapter: &MpvPlaybackAdapter) -> Option<String> {
    let notice = adapter.snapshot.notice.clone();
    notice.map(|(_, sentence)| sentence)
}

fn choose(adapter: &mut MpvPlaybackAdapter, language: &str) {
    let tracks = &adapter.snapshot.tracks.subtitles;
    let track = tracks
        .iter()
        .find(|track| track.language.as_deref() == Some(language));
    let id = track.unwrap().id.clone();
    // Whatever mpv would have to do fails here.
    let _ = adapter.apply_command(PlaybackCommand::SelectSubtitle(Some(id)));
}

fn asked(api: &TestApiService) -> Value {
    let request = api.film_requests().pop().unwrap();
    serde_json::from_slice(&request.body.unwrap()).unwrap()
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_film_only_waits_and_goes_on_as_the_viewer_wants() {
    let api = api();
    let mut adapter = playing(&api, plays(Some("a"), json!([]))).await;
    let before = adapter.snapshot.clone();
    api.show_film([Some(says(410, Some("playback-ended")))]);
    api.answer_film_requests([plays(Some("b"), json!([]))]);
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    adapter.handle_event(MpvEvent::Idle);
    adapter.handle_event(tells("track-list", json!([])));
    adapter.handle_event(tells("chapter-list", json!([])));
    assert_eq!(adapter.snapshot.state, PlaybackState::Buffering);
    assert_eq!(adapter.snapshot.tracks, before.tracks);
    assert_eq!(adapter.snapshot.duration, Some(LONG));

    let deadline = Instant::now() + Duration::from_secs(5);
    let (id, seek) = (uuid::Uuid::from_u128(1), NativeAction::Seek(HERE));
    let busy = Err(ReceiverRejection::Busy);
    assert_eq!(adapter.submit_companion_pause(id, true, deadline), busy);
    assert_eq!(adapter.submit_companion_control(id, seek, deadline), busy);

    let spanish = adapter.snapshot.tracks.audio[2].id.clone();
    let back = DurationDelta::Backward(Duration::from_secs(10));
    for command in [
        PlaybackCommand::SetPaused(true),
        PlaybackCommand::SeekAbsolute(Duration::from_secs(1200)),
        PlaybackCommand::SeekRelative(back),
        PlaybackCommand::SelectAudio(spanish.clone()),
        PlaybackCommand::SelectSubtitle(None),
    ] {
        adapter.apply_command(command).unwrap();
    }
    let there = Duration::from_secs(1190);
    assert_eq!(adapter.snapshot.state, PlaybackState::Paused);
    assert_eq!(adapter.snapshot.position, there);
    assert_eq!(adapter.snapshot.tracks.selected_audio, Some(spanish));

    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["position"], 600.0, "that was before");
    let source = goes_on(&mut adapter);
    assert!(source.uri().as_str().contains("transcode_session=b"));
    assert!(source.start_paused());
    let intent = source.track_intent().unwrap();
    assert_eq!(intent.audio_language.as_deref(), Some("es"));
    assert_eq!(intent.subtitle_mode, SubtitleMode::Off);
    assert!(film(&adapter).again);
    assert_eq!(film(&adapter).position, there);
}

/// A film that ended early, was opened again there, and ended once more.
async fn ended_twice(api: &TestApiService) -> MpvPlaybackAdapter {
    let mut adapter = playing(api, plays(None, json!([]))).await;
    api.show_film([Some(says(206, None)), Some(says(206, None))]);
    api.answer_film_requests([plays(None, json!([]))]);
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    goes_on(&mut adapter);
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    adapter
}

#[tokio::test(start_paused = true)]
async fn a_film_ends_at_its_end_or_when_the_server_has_no_more_of_it() {
    let api = api();
    let over = |adapter: &MpvPlaybackAdapter| {
        adapter.snapshot.end_reason == Some(EndReason::Eof)
    };
    let mut adapter = playing(&api, plays(None, json!([]))).await;
    adapter.handle_event(tells("time-pos", json!(5395.0)));
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    assert!(over(&adapter), "nobody needs to be asked");

    let mut adapter = ended_twice(&api).await;
    assert_eq!(adapter.snapshot.state, PlaybackState::Buffering);
    until(&mut adapter, over).await;

    // Or the viewer goes back before that is certain.
    let mut adapter = ended_twice(&api).await;
    let back = Duration::from_secs(60);
    let jump = PlaybackCommand::SeekAbsolute(back);
    adapter.apply_command(jump).unwrap();
    api.show_film([Some(says(206, None))]);
    api.answer_film_requests([plays(None, json!([]))]);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["position"], 60.0);

    // The viewer may leave before that is certain.
    let mut adapter = playing(&api, plays(None, json!([]))).await;
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    adapter.apply_command(PlaybackCommand::Stop).unwrap();
    assert_eq!(adapter.snapshot.end_reason, Some(EndReason::Stopped));
}

#[tokio::test(start_paused = true)]
async fn the_viewer_learns_why_nothing_helps() {
    let _size = SIZE.lock().await;
    let api = api();
    let sentence = "This device cannot play this video";
    let offline = "The media library appears to be offline. Retry once its \
                   storage is back.";
    let native = "mpv playback ended with a native media error";
    let silence = "The server does not answer. Check your connection and \
                   retry.";
    for (look, answer, reason, message, kind) in [
        (
            Some(says(200, None)),
            Some(refuses(sentence)),
            MpvEndFileReason::Error,
            sentence,
            PlaybackErrorKind::UnsupportedMedia,
        ),
        (
            Some(says(503, Some("library-offline"))),
            None,
            MpvEndFileReason::Error,
            offline,
            PlaybackErrorKind::UnsupportedMedia,
        ),
        // An earlier server has only the original.
        (
            Some(says(200, None)),
            Some(says(404, None)),
            MpvEndFileReason::Error,
            native,
            PlaybackErrorKind::UnsupportedMedia,
        ),
        (
            None,
            None,
            MpvEndFileReason::Eof,
            silence,
            PlaybackErrorKind::Connection,
        ),
    ] {
        let mut adapter = playing(&api, plays(Some("a"), json!([]))).await;
        api.show_film([look]);
        api.answer_film_requests(answer);
        adapter.handle_event(ends(reason));
        assert_eq!(adapter.snapshot.state, PlaybackState::Buffering);
        until(&mut adapter, |one| one.snapshot.last_error.is_some()).await;
        let error = adapter.snapshot.last_error.clone().unwrap();
        assert_eq!((error.message.as_str(), error.kind), (message, kind));
        assert_eq!(adapter.snapshot.state, PlaybackState::Failed);
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_form_of_the_film_starts_without_a_flicker() {
    let api = api();
    let mut adapter = playing(&api, plays(Some("a"), json!([]))).await;
    let before = adapter.playing.take();
    let source = before.as_ref().unwrap().source.clone();
    adapter.playing = Playing::new(&source, HERE, before);
    adapter.automatic_release_pause = Some(false);
    // It takes the place of what plays, whose end is none.
    adapter.handle_event(ends(MpvEndFileReason::Stop));
    adapter.handle_event(MpvEvent::StartFile {
        playlist_entry_id: 2,
    });
    assert_eq!(adapter.snapshot.end_reason, None);
    assert_eq!(adapter.snapshot.duration, Some(LONG));

    // mpv is held until its tracks are chosen. The viewer is not.
    adapter.handle_event(tells("pause", json!(true)));
    adapter.handle_event(MpvEvent::FileLoaded);
    assert_eq!(adapter.snapshot.state, PlaybackState::Buffering);
    adapter.automatic_file_loaded = None;
    let pause = PlaybackCommand::SetPaused;
    adapter.apply_command(pause(true)).unwrap();
    assert_eq!(adapter.snapshot.state, PlaybackState::Paused);
    assert_eq!(adapter.automatic_release_pause, Some(true));

    adapter.handle_event(ends(MpvEndFileReason::Stop));
    assert_eq!(adapter.snapshot.end_reason, Some(EndReason::Stopped));
}

#[tokio::test(start_paused = true)]
async fn a_jump_is_not_lost_while_mpv_opens_the_film() {
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    let mut adapter = fixture();
    adapter.playing = Playing::new(&source, HERE, None);
    begins(&mut adapter);
    let there = Duration::from_secs(1200);
    let jump = PlaybackCommand::SeekAbsolute(there);
    adapter.apply_command(jump).unwrap();
    // mpv still says where it was told to begin.
    adapter.handle_event(tells("time-pos", json!(HERE.as_secs_f64())));
    assert_eq!(adapter.snapshot.position, there);
    let deadline = Instant::now() + Duration::from_secs(5);
    let (id, seek) = (uuid::Uuid::from_u128(1), NativeAction::Seek(HERE));
    let busy = Err(ReceiverRejection::Busy);
    assert_eq!(adapter.submit_companion_control(id, seek, deadline), busy);

    // Behind another one it can be seen, although mpv is missing.
    adapter.absolute_seeks.submitted(MpvRequestId::new(1));
    opens(&mut adapter);
    let next = adapter.absolute_seeks.queued;
    assert!(matches!(next, Some(SeekTarget::Absolute(at)) if at == there));
}

#[tokio::test(start_paused = true)]
async fn what_the_viewer_chose_outlasts_every_change_of_form() {
    let api = api();
    let mut adapter = playing(&api, plays(None, subtitles())).await;
    let tracks = adapter.snapshot.tracks.clone();
    let commentary = tracks.audio[2].id.clone();
    adapter.automatic_tracks.manual_audio(commentary);
    choose(&mut adapter, "en");
    for stream in [Some("a"), None, Some("b")] {
        api.show_film([Some(says(206, None))]);
        api.answer_film_requests([plays(stream, subtitles())]);
        adapter.handle_event(ends(MpvEndFileReason::Error));
        until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
        assert_eq!(asked(&api)["audio"], 5);
        assert_eq!(asked(&api)["subtitle"], json!({"track": 3}));
        let source = goes_on(&mut adapter);
        let intent = source.track_intent().unwrap();
        assert_eq!(intent.audio_language.as_deref(), Some("es"));
        assert_eq!(intent.subtitle_language.as_deref(), Some("en"));
        assert_eq!(sound(&adapter), Some(5));
    }
}

#[tokio::test(start_paused = true)]
async fn the_last_choice_of_subtitles_counts() {
    let api = api();
    let mut adapter = playing(&api, plays(None, subtitles())).await;
    choose(&mut adapter, "es");
    assert_eq!(selected(&adapter), Some("es"), "the viewer need not wonder");
    assert!(film(&adapter).asks_for_subtitles());
    choose(&mut adapter, "en");
    assert_eq!(selected(&adapter), Some("en"));
    assert!(!film(&adapter).asks_for_subtitles());

    // Nobody answers, so that it is again as it was before both.
    let mut adapter = playing(&api, plays(None, subtitles())).await;
    choose(&mut adapter, "es");
    choose(&mut adapter, "fr");
    until(&mut adapter, |one| film(one).doubt.is_none()).await;
    assert_eq!(asked(&api)["subtitle"], json!({"track": 6}));
    assert_eq!(selected(&adapter), None);
    assert_eq!(adapter.automatic_tracks.chosen(), (None, None));

    // This one comes too late for the form that is on its way.
    api.show_film([None]);
    api.answer_film_requests([plays(Some("a"), subtitles())]);
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    choose(&mut adapter, "es");
    assert_eq!(asked(&api).get("subtitle"), None);
    goes_on(&mut adapter);
    assert_eq!(selected(&adapter), Some("es"));
    let drawn = json!({"track": 4});
    api.answer_film_requests([draws(Some("b"), subtitles(), drawn.clone())]);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["subtitle"], drawn);
    goes_on(&mut adapter);
    assert_eq!(selected(&adapter), Some("es"));
    assert_eq!(film(&adapter).before, None);
    assert!(film(&adapter).doubt.is_none());

    let deadline = Instant::now() + Duration::from_secs(5);
    let (id, hide) = (uuid::Uuid::from_u128(1), NativeAction::Subtitle(None));
    let refused = adapter.submit_companion_control(id, hide, deadline);
    assert_eq!(refused, Err(ReceiverRejection::Unsupported));
}

#[tokio::test(start_paused = true)]
async fn subtitles_from_outside_the_film_are_offered_with_its_own() {
    let api = api();
    let mut adapter = playing(&api, plays(None, subtitles())).await;
    let offered = |adapter: &MpvPlaybackAdapter| {
        let tracks = adapter.snapshot.tracks.subtitles.iter();
        let about = |track: &SubtitleTrack| {
            (track.language.clone().unwrap(), track.playable)
        };
        tracks.map(about).collect::<Vec<_>>()
    };
    let mut all = vec![
        ("en".to_string(), true),
        ("es".to_string(), false),
        ("de".to_string(), true),
        ("fr".to_string(), false),
    ];
    assert_eq!(offered(&adapter), all);
    let [english, spanish, german] =
        [0, 1, 2].map(|at| adapter.snapshot.tracks.subtitles[at].clone());
    assert!(spanish.is_forced);
    assert_eq!(german.title, None);

    // mpv has loaded the file and calls it something else.
    let mut listed = tracks();
    let list = listed.as_array_mut().unwrap();
    let address = film(&adapter).subtitles[1].address.clone();
    list.push(json!({
        "type": "sub", "id": 2, "ff-index": 0, "external": true,
        "title": "Subtitles", "external-filename": address,
        "selected": true,
    }));
    adapter.handle_event(tells("track-list", listed));
    assert_eq!(offered(&adapter), all);
    assert_eq!(adapter.mapper.subtitle_ids[&german.id], 2);
    let id = &adapter.snapshot.tracks.selected_subtitle;
    assert_eq!(id.as_ref(), Some(&german.id));

    // Only the server can draw these, and right now it does not.
    adapter.automatic_tracks.manual_subtitle(Some(english.id));
    choose(&mut adapter, "es");
    until(&mut adapter, |one| film(one).doubt.is_none()).await;
    assert_eq!(asked(&api)["subtitle"], json!({"track": 4}));
    let chosen = adapter.automatic_tracks.intent().unwrap();
    assert_eq!(chosen.subtitle_language.as_deref(), Some("en"));
    assert_eq!(selected(&adapter), Some("de"));
    assert_eq!(told(&adapter).as_deref(), Some(UNCHANGED));
    assert_eq!(adapter.snapshot.last_error, None);

    // It answers, and the film comes without them all the same.
    let mut adapter = playing(&api, plays(Some("a"), subtitles())).await;
    choose(&mut adapter, "es");
    assert_eq!(selected(&adapter), Some("es"));
    api.answer_film_requests([plays(Some("b"), subtitles())]);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    for _ in 0..2 {
        assert_eq!(told(&adapter).as_deref(), Some(ABSENT));
        assert_eq!(selected(&adapter), None);
        assert!(film(&adapter).doubt.is_none());
        if adapter.has_film_to_load() {
            goes_on(&mut adapter);
        }
    }

    // There is no mpv here to load the file.
    let mut adapter = playing(&api, plays(None, subtitles())).await;
    choose(&mut adapter, "de");
    all[2].1 = false;
    assert_eq!(offered(&adapter), all);
    let sentence = "These subtitles could not be loaded.";
    assert_eq!(told(&adapter).as_deref(), Some(sentence));
    assert_eq!(selected(&adapter), None);
}

#[tokio::test(start_paused = true)]
async fn a_doubt_about_waiting_ends_with_the_wait() {
    let api = api();
    let mut adapter = playing(&api, plays(Some("a"), json!([]))).await;
    adapter.handle_event(tells("paused-for-cache", json!(true)));
    adapter.poll_events();
    adapter.doubt_film(Doubt::Waiting, None);
    adapter.poll_events();
    assert!(film(&adapter).doubt.is_some());
    adapter.handle_event(tells("paused-for-cache", json!(false)));
    adapter.poll_events();
    assert!(film(&adapter).doubt.is_none());
}

#[test]
fn a_cover_is_no_moving_picture() {
    let picture = |track| Listing::new(Some(&node(json!([track])))).picture;
    assert!(picture(json!({"type": "video", "id": 1})));
    for still in ["albumart", "image"] {
        assert!(!picture(json!({"type": "video", "id": 1, still: true})));
    }
    assert!(!picture(json!({"type": "audio", "id": 1})));
}

#[test]
fn a_wait_is_in_doubt_only_while_nothing_moves() {
    use PlaybackState::{Buffering, Loading, Playing};
    let start = Instant::now();
    let mut watch = Watch::default();
    let mut look = |second, state, cached| {
        let now = start + Duration::from_secs(second);
        watch.look(now, state, (HERE, Duration::from_secs(cached)))
    };
    let waiting = Seen::Doubt(Doubt::Waiting);
    assert_eq!(look(0, Buffering, 0), Seen::Moves);
    assert_eq!(look(3, Buffering, 0), Seen::Still);
    assert_eq!(look(4, Buffering, 0), waiting);
    assert_eq!(look(5, Buffering, 0), Seen::Still);
    assert_eq!(look(8, Buffering, 0), waiting);
    assert_eq!(look(29, Buffering, 1), Seen::Moves);
    assert_eq!(look(33, Buffering, 1), waiting);
    assert_eq!(look(59, Buffering, 1), Seen::Doubt(Doubt::Stuck));
    assert_eq!(look(60, Playing, 1), Seen::Moves);
    assert_eq!(look(61, Loading, 0), Seen::Moves);
    assert_eq!(look(99, Loading, 0), waiting);
}

#[test]
fn a_missing_part_and_a_slow_computer_are_noticed_once() {
    let good = Sample {
        picture: true,
        size: Some((3840, 2160)),
        silent: false,
        late: false,
        shown: None,
    };
    let noticed = |samples: Vec<Sample>| {
        let mut watch = Watch::default();
        let said = samples.into_iter().enumerate().filter_map(|(at, one)| {
            watch.sample(one).map(|doubt| (at + 1, doubt))
        });
        said.collect::<Vec<_>>()
    };
    let twenty = |sample| noticed(vec![sample; 20]);
    assert_eq!(twenty(good), []);

    let silent = Sample {
        silent: true,
        ..good
    };
    let sound = Doubt::Missing(FilmTrouble::Audio);
    assert_eq!(twenty(silent), [(1, sound)]);

    let black = Sample { size: None, ..good };
    let picture = Doubt::Missing(FilmTrouble::Video);
    assert_eq!(twenty(black), [(5, picture)]);
    let only_sound = Sample {
        picture: false,
        ..black
    };
    assert_eq!(twenty(only_sound), []);

    let late = Sample { late: true, ..good };
    let slow = Doubt::Slow(3840, 2160);
    assert_eq!(twenty(late), [(8, slow.clone())]);
    // Now and then is no trouble.
    let some = (0..40).map(|at| if at % 3 == 0 { good } else { late });
    assert_eq!(noticed(some.collect()), []);
    // Nobody looks, so mpv has nobody to show its pictures to.
    let shown = |shown| Sample {
        shown: Some(shown),
        ..late
    };
    assert_eq!(twenty(shown(7)), []);
    assert_eq!(noticed((0..20).map(shown).collect()), [(9, slow)]);
}
