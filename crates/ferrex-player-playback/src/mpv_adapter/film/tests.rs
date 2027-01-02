//! What the viewer sees when mpv cannot go on with a film, and what is left of
//! what they chose once it goes on. There is no mpv here; it says what each
//! test makes it say.
use super::{super::companion_controls::tests::fixture, *};
use crate::{
    automatic_tracks::AutomaticTracks,
    companion_receiver::{NativeAction, ReceiverRejection},
    contract::{DurationDelta, FilmQuality},
    film::tests::{
        BOB, FILM, OLIVE, among, draws, offers, opened, opened_from, plays,
        refuses, says, size, weighs, with,
    },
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
    plays_from(opened(api, answer).await.unwrap())
}

fn plays_from(source: PlaybackSource) -> MpvPlaybackAdapter {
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
    // A film waits two minutes for a server that is away.
    for _ in 0..1500 {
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

fn pick(adapter: &mut MpvPlaybackAdapter, file: &str) {
    let command = PlaybackCommand::PickSource(file.into());
    adapter.apply_command(command).unwrap();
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
    assert!(adapter.snapshot.last_position_sequence.is_none());
    assert!(adapter.snapshot.last_seek_completion_sequence.is_none());
    assert!(adapter.snapshot.last_seek_landing.is_none());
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
    let _size = size();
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
    assert!(adapter.snapshot.last_position_sequence.is_none());
    assert!(adapter.snapshot.last_seek_completion_sequence.is_none());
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
async fn source_roles_follow_original_indices_and_reordered_stream_names() {
    use ferrex_presentation::track_selection::AudioTrackRole;
    let api = api();
    for stream in [None, Some("converted")] {
        let mut reply = plays(stream, json!([]));
        let mut body: Value = serde_json::from_slice(&reply.body).unwrap();
        body["data"]["source"]["audio"] = json!([
            {"index": 1, "default": true, "channels": 6},
            {"index": 2, "matches_default": true, "channels": 2},
            {"index": 5, "commentary": true}
        ]);
        reply.body = body.to_string().into_bytes();
        let mut adapter = playing(&api, reply).await;
        if stream.is_some() {
            let mut offered = stream_tracks();
            offered[3]["default"] = true.into();
            adapter.handle_event(tells("track-list", offered));
            adapter.poll_events();
        }
        let tracks = &adapter.snapshot.tracks.audio;
        let first = usize::from(stream.is_some());
        assert!(tracks[first].is_default);
        assert!(!tracks[first + 1].is_default);
        assert_eq!(tracks[first + 1].role, AudioTrackRole::Main);
        assert_eq!(tracks[(first + 2) % 3].role, AudioTrackRole::Commentary);
    }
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
async fn a_preview_follows_the_same_film_back_to_original_quality() {
    let api = api();
    let mut adapter = playing(&api, plays(Some("a"), json!([]))).await;
    let selected = film(&adapter).source.clone();
    let session = uuid::Uuid::from_u128(7);
    let scene = |adapter: &MpvPlaybackAdapter| {
        adapter.scene_source(&selected, session, 1_800, 3_200)
    };
    assert!(scene(&adapter).is_none());

    api.answer_film_requests([plays(None, json!([]))]);
    adapter
        .apply_command(PlaybackCommand::ChooseQuality(FilmQuality::Original))
        .unwrap();
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert!(
        scene(&adapter).is_none(),
        "the replacement is still pending"
    );
    let direct = goes_on(&mut adapter);
    adapter.handle_event(MpvEvent::PlaybackRestart);
    adapter.handle_event(tells("time-pos", json!(HERE.as_secs_f64())));
    assert_eq!(selected.original_session(), Some(session));
    assert!(selected.scene_source(session, 1_800, 3_200).is_none());
    let clip = scene(&adapter).unwrap();
    assert_eq!(clip.uri(), direct.uri());
    assert_ne!(clip.uri(), selected.uri());
    assert_eq!(clip.headers(), direct.headers());
    assert_eq!(clip.video_interval, Some((1_800, 1_400)));
    assert!(clip.original_session().is_none());

    // Even an identical server session number cannot cross film ownership.
    let other = opened(&api, plays(None, json!([]))).await.unwrap();
    assert_eq!(other.original_session(), Some(session));
    assert!(
        adapter
            .scene_source(&other, session, 1_800, 3_200)
            .is_none()
    );
    assert!(
        adapter
            .scene_source(&selected, uuid::Uuid::new_v4(), 1_800, 3_200)
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn a_chosen_quality_comes_or_the_viewer_hears_that_it_does_not() {
    let api = api();
    let choose = |adapter: &mut MpvPlaybackAdapter, quality| {
        let command = PlaybackCommand::ChooseQuality(quality);
        adapter.apply_command(command).unwrap();
    };
    let settled = |one: &MpvPlaybackAdapter| film(one).doubt.is_none();
    let mut adapter = playing(&api, plays(Some("a"), json!([]))).await;
    // Nobody answers.
    choose(&mut adapter, FilmQuality::P720);
    until(&mut adapter, settled).await;
    assert_eq!(asked(&api)["quality"], "720p");
    assert_eq!(told(&adapter).as_deref(), Some(NO_OTHER));
    assert!(!adapter.has_film_to_load());

    // It has that already.
    let notice = adapter.snapshot.notice.clone();
    api.answer_film_requests([plays(Some("a"), json!([]))]);
    choose(&mut adapter, FilmQuality::P1080);
    until(&mut adapter, settled).await;
    assert_eq!(adapter.snapshot.notice, notice);
    assert!(!adapter.has_film_to_load());

    // Subtitles that mpv is about to load are another matter.
    let mut other = playing(&api, plays(Some("a"), subtitles())).await;
    let playing = other.playing.as_mut().unwrap();
    let german = playing.subtitles[1].id.clone();
    (playing.before, playing.wanted) = (Some(None), Some(german));
    choose(&mut other, FilmQuality::P720);
    until(&mut other, settled).await;
    assert_eq!(told(&other).as_deref(), Some(NO_OTHER));
    assert!(film(&other).before.is_some());

    // The last choice counts, though another form waits for mpv.
    api.answer_film_requests([plays(Some("b"), json!([]))]);
    choose(&mut adapter, FilmQuality::P720);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    api.answer_film_requests([plays(Some("c"), json!([]))]);
    choose(&mut adapter, FilmQuality::P480);
    assert!(!adapter.has_film_to_load());
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["quality"], "480p");
    goes_on(&mut adapter);
    assert!(film(&adapter).doubt.is_none());

    // An interrupted film goes on first.
    api.show_film([Some(says(410, Some("playback-ended")))]);
    api.answer_film_requests([plays(Some("d"), json!([]))]);
    adapter.handle_event(ends(MpvEndFileReason::Eof));
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    choose(&mut adapter, FilmQuality::P1080);
    goes_on(&mut adapter);
    api.answer_film_requests([plays(Some("e"), json!([]))]);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["quality"], "1080p");
}

#[tokio::test(start_paused = true)]
async fn a_picked_source_takes_over_where_its_cut_begins() {
    let api = api();
    let first = among(Some(FILM), plays(None, subtitles()));
    let mut adapter = playing(&api, first).await;
    // Both have a number here that is another track elsewhere.
    let spanish = adapter.snapshot.tracks.audio[1].id.clone();
    adapter.automatic_tracks.manual_audio(spanish);
    choose(&mut adapter, "en");
    let before = adapter.snapshot.clone();

    // The film goes on until the other one is there.
    api.answer_film_requests([among(Some(OLIVE), plays(Some("a"), json!([])))]);
    pick(&mut adapter, OLIVE);
    assert_eq!(adapter.snapshot.state, before.state);
    assert!(!film(&adapter).interrupted);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(adapter.snapshot.state, before.state);
    let sent = asked(&api);
    assert_eq!(sent["pick"], OLIVE);
    assert_eq!(sent["position"], 600.0);
    assert_eq!((sent.get("audio"), sent.get("subtitle")), (None, None));

    // Only the languages mean the same in both.
    let source = goes_on(&mut adapter);
    assert_eq!(film(&adapter).position, HERE);
    let intent = source.track_intent().unwrap();
    assert_eq!(intent.audio_language.as_deref(), Some("es"));
    assert_eq!(intent.subtitle_language.as_deref(), Some("en"));
    assert_eq!(adapter.automatic_tracks.chosen(), (None, None));
    assert_eq!(film(&adapter).film.chosen(), (None, None));
    assert_eq!(told(&adapter), None);

    // The place in one cut means nothing in the other.
    let bob = among(Some(BOB), plays(None, json!([])));
    api.answer_film_requests([with(bob, "starts_at", json!(12.5))]);
    pick(&mut adapter, BOB);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    goes_on(&mut adapter);
    let begins = Duration::from_millis(12_500);
    assert_eq!(film(&adapter).position, begins);
    assert!(film(&adapter).doubt.is_none());
    assert_eq!(told(&adapter), None);
}

#[tokio::test(start_paused = true)]
async fn the_viewer_hears_when_a_picked_source_does_not_come() {
    let api = api();
    let settled = |one: &MpvPlaybackAdapter| film(one).doubt.is_none();
    let first = among(Some(FILM), plays(None, json!([])));
    let mut adapter = playing(&api, first.clone()).await;
    // It plays already.
    pick(&mut adapter, FILM);
    assert!(settled(&adapter));

    pick(&mut adapter, OLIVE);
    until(&mut adapter, settled).await;
    assert_eq!(asked(&api)["pick"], OLIVE);
    assert_eq!(told(&adapter).as_deref(), Some(NO_SOURCE));
    let sentence = "Nothing comes from Aunt Olive right now.";
    api.answer_film_requests([offers(BOB, sentence)]);
    pick(&mut adapter, OLIVE);
    until(&mut adapter, settled).await;
    assert_eq!(told(&adapter).as_deref(), Some(sentence));
    assert_eq!(adapter.snapshot.last_error, None);
    assert!(!adapter.has_film_to_load());

    // The last pick counts, and that is to stay with what plays.
    let notice = adapter.snapshot.notice.clone();
    pick(&mut adapter, OLIVE);
    pick(&mut adapter, FILM);
    api.answer_film_requests([first]);
    until(&mut adapter, settled).await;
    assert_eq!(asked(&api)["pick"], FILM);
    assert_eq!(adapter.snapshot.notice, notice);
    assert!(!adapter.has_film_to_load());

    // An interrupted film asks anyway, and then for this one.
    api.show_film([Some(says(503, Some("internal")))]);
    api.answer_film_requests([among(Some(BOB), plays(None, json!([])))]);
    adapter.handle_event(ends(MpvEndFileReason::Error));
    pick(&mut adapter, BOB);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["pick"], BOB);
}

#[tokio::test(start_paused = true)]
async fn whoever_begins_a_party_goes_on_with_the_cut_that_all_of_them_see() {
    let api = api();
    let party = |adapter: &mut MpvPlaybackAdapter| {
        adapter.apply_command(PlaybackCommand::WatchTogether)
    };
    let source = opened(&api, among(Some(BOB), plays(None, subtitles())));
    let source = source.await.unwrap();
    let mut adapter = plays_from(source.clone());
    let before = adapter.snapshot.state;
    let open = source.film().unwrap();
    assert!(open.watch_together(true));
    assert!(!open.watch_together(true), "that is no news");
    assert!(open.sources().is_empty(), "nobody picks for the others");

    // What plays goes on, and the other one comes at the same place.
    api.answer_film_requests([among(Some(FILM), plays(None, json!([])))]);
    party(&mut adapter).unwrap();
    assert_eq!(adapter.snapshot.state, before);
    until(&mut adapter, MpvPlaybackAdapter::has_film_to_load).await;
    assert_eq!(asked(&api)["together"], true);
    assert_eq!(asked(&api)["position"], 600.0);
    goes_on(&mut adapter);
    assert_eq!(film(&adapter).position, HERE);
    assert!(film(&adapter).film.is_current() && open.plays_own_file());
    assert_eq!(told(&adapter), None);
    // Whoever leaves the party goes on with that.
    assert!(!open.watch_together(false) && !open.watch_together(true));

    // They hear it if there is no such file.
    let first = among(Some(BOB), plays(None, json!([])));
    let mut adapter = playing(&api, first).await;
    assert!(film(&adapter).film.watch_together(true));
    let sentence = "The file on this server is not there.";
    api.answer_film_requests([refuses(sentence)]);
    party(&mut adapter).unwrap();
    until(&mut adapter, |one| film(one).doubt.is_none()).await;
    assert_eq!(told(&adapter).as_deref(), Some(sentence));
    assert_eq!(adapter.snapshot.last_error, None);
    assert!(!adapter.has_film_to_load());
}

#[tokio::test(start_paused = true)]
async fn a_film_that_breaks_off_can_leave_an_offer() {
    let api = api();
    let sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has it \
                    in 720p.";
    let first = among(Some(OLIVE), plays(None, json!([])));
    let source = opened(&api, first).await.unwrap();
    let mut adapter = plays_from(source.clone());
    api.show_film([Some(says(503, Some("internal")))]);
    api.answer_film_requests([offers(BOB, sentence)]);
    adapter.handle_event(ends(MpvEndFileReason::Error));
    until(&mut adapter, |one| one.snapshot.last_error.is_some()).await;
    let error = adapter.snapshot.last_error.clone().unwrap();
    assert_eq!(error.message, sentence);
    let offer = source.film().unwrap().offer().unwrap();
    assert_eq!(offer.label(), "Play from Uncle Bob");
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

#[tokio::test(start_paused = true)]
async fn what_mpv_loads_while_it_waits_shows_a_slow_connection() {
    let api = api();
    let answer = weighs(None, 12_000_000, 12_000_000);
    let source = opened_from("https://slower.example/", &api, answer).await;
    let mut adapter = plays_from(source.unwrap());
    adapter.handle_event(tells("paused-for-cache", json!(true)));
    let start = Instant::now() + Duration::from_secs(1);
    let mut doubts = (0..10).map(|half| {
        // The average of the last two seconds, of which there is one at first.
        let rate = if half < 2 {
            250_000
        } else {
            500_000 + half / 2
        };
        let state = json!({
            "cache-duration": f64::from(half) * 0.15,
            "underrun": true,
            "raw-input-rate": rate,
        });
        adapter.handle_event(tells("demuxer-cache-state", state));
        let now = start + Duration::from_millis(500) * half as u32;
        adapter.film_loads(now)
    });
    assert_eq!(doubts.by_ref().take(8).flatten().count(), 0);
    assert_eq!(doubts.next(), Some(Some(Doubt::Connection)));
    drop(doubts);
    // Nobody is asked about a film that the viewer has paused.
    adapter.handle_event(tells("paused-for-cache", json!(false)));
    adapter.handle_event(tells("pause", json!(true)));
    let later = start + Duration::from_secs(60);
    assert_eq!(adapter.film_loads(later), None);
    assert_ne!(film(&adapter).watch.loads, Some(later));
}

#[test]
fn what_comes_is_counted_from_what_mpv_says_about_it() {
    let mut now = Instant::now();
    let mut received = Received::default();
    assert_eq!(received.bytes(now), None);
    received.note(now, 0);
    let mut before = 0;
    let mut look = |seconds, speed: u64, is_seen: bool| {
        now += Duration::from_secs(seconds);
        let said = (before + speed) / 2;
        before = speed;
        for later in [0, 250].into_iter().filter(|_| is_seen) {
            received.note(now + Duration::from_millis(later), said);
        }
        received.bytes(now).unwrap()
    };
    for speed in [30_000, 31_000, 30_500] {
        look(1, speed, true);
    }
    // The connection becomes slow, and nobody sees the first look after that.
    let mut all = look(1, 500, false);
    for (n, seconds) in [1, 1, 1, 1, 1, 1, 4, 1, 1, 1].into_iter().enumerate() {
        // A large picture takes four seconds.
        let speed = 490 + n as u64 * 3;
        let more = look(seconds, speed, true) - all;
        all += more;
        if n > 3 {
            let came = seconds * speed;
            assert!(more.abs_diff(came) < came / 10, "{n}: {more}, not {came}");
        }
    }
    // More is likely to come, but not for ever.
    let mut later = |ms| {
        let now = now + Duration::from_millis(ms);
        received.bytes(now).unwrap() - all
    };
    let [soon, likely, late] = [500, 2_000, 60_000].map(&mut later);
    assert!((230..290).contains(&soon) && (920..1_160).contains(&likely));
    assert_eq!(likely, late);
    // It did not, and what is said stays said.
    received.note(now + Duration::from_secs(60), before / 2);
    let now = now + Duration::from_secs(60);
    assert!(received.bytes(now).unwrap() - all <= likely + 60);
}

#[tokio::test(start_paused = true)]
async fn a_slow_connection_matters_more_than_whether_anything_comes() {
    let api = api();
    let answer = weighs(None, 12_000_000, 12_000_000);
    let source = opened_from("https://silent.example/", &api, answer).await;
    let mut adapter = plays_from(source.unwrap());
    adapter.handle_event(tells("paused-for-cache", json!(true)));
    adapter.poll_events();
    adapter.doubt_film(Doubt::Waiting, None);
    let start = Instant::now() + Duration::from_secs(1);
    let mut seconds = (0..).map(|second| start + Duration::from_secs(second));
    let mut silence = seconds.by_ref().take(9);
    let doubt = silence.find_map(|now| adapter.film_loads(now)).unwrap();
    assert!(matches!(doubt, Doubt::Unmeasured { .. }));
    // Meanwhile mpv gets a part of what the connection carries.
    adapter.doubt_film(doubt, None);
    let now = seconds.next().unwrap();
    assert_eq!(adapter.film_loads(now), None);
    assert_eq!(film(&adapter).watch.loads, Some(now));
    // Whatever the viewer chose comes first.
    adapter.doubt_film(Doubt::Quality, None);
    for later in seconds.take(100) {
        assert_eq!(adapter.film_loads(later), None);
    }
    assert_eq!(film(&adapter).watch.loads, Some(now));
}

#[tokio::test(start_paused = true)]
async fn a_film_that_goes_on_after_a_doubt_is_looked_after_as_before() {
    let api = api();
    let answer = weighs(None, 12_000_000, 12_000_000);
    let source = opened_from("https://lost.example/", &api, answer).await;
    let mut adapter = plays_from(source.unwrap());
    // Nobody answers.
    adapter.doubt_film(Doubt::Missing(FilmTrouble::Audio), None);
    until(&mut adapter, |one| film(one).doubt.is_none()).await;
    adapter.handle_event(tells("paused-for-cache", json!(true)));
    let start = Instant::now() + Duration::from_secs(1);
    let mut silence = (0..9).map(|second| start + Duration::from_secs(second));
    assert!(silence.any(|now| adapter.film_loads(now).is_some()));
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

#[tokio::test(start_paused = true)]
async fn replacement_cursor_waits_for_a_post_restart_frame_even_while_paused() {
    use crate::contract::{FilmReload, NativePositionSample};
    for paused in [false, true] {
        let mut adapter = playing(&api(), plays(None, json!([]))).await;
        adapter.playing.as_mut().unwrap().again = true;
        adapter.mapper.first_restart = None;
        adapter.mapper.seeking = false;
        adapter.record(PlaybackEvent::StateChanged(PlaybackState::Loading));
        let start = adapter.snapshot.last_sequence.unwrap();
        adapter.begin_film_reload();
        assert!(adapter.snapshot.last_position_sequence.is_none());
        adapter.record(PlaybackEvent::PositionChanged(HERE));
        adapter.confirm_film_reload();
        assert_eq!(
            adapter.snapshot.film_reload,
            Some(FilmReload::Pending(start))
        );
        let restart = Instant::now();
        adapter.mapper.first_restart = Some((adapter.next_sequence, restart));
        adapter.confirm_film_reload();
        assert_eq!(
            adapter.snapshot.film_reload,
            Some(FilmReload::Pending(start))
        );
        let actual = HERE + Duration::from_millis(42);
        if paused {
            adapter.mapper.paused = true;
            adapter.snapshot.native_sample = Some(NativePositionSample {
                position: actual,
                requested_at: restart,
                sampled_at: restart,
                uncertainty: Duration::ZERO,
            });
        } else {
            adapter.record(PlaybackEvent::PositionChanged(actual));
        }
        adapter.confirm_film_reload();
        assert_eq!(
            adapter.snapshot.film_reload,
            Some(FilmReload::Confirmed(start))
        );
        assert_eq!(adapter.snapshot.position, actual);
        assert!(adapter.snapshot.last_seek_completion_sequence.is_none());
        assert!(adapter.snapshot.last_position_sequence > Some(start));
    }
}
