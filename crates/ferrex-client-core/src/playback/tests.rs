//! What an app is told to play, and when it asks again.
use super::*;
use crate::wire_contract::roots::playback::{MEDIA, converted, original};
use ferrex_api_types::types::playback::plan::Reason;
use serde_json::{Value, json};

const NOW: FilmRecovery = FilmRecovery::Ask { after_seconds: 0 };

fn film() -> FilmPlayback {
    FilmPlayback::new(&MEDIA.to_string()).unwrap()
}

/// Asks how to play from `position_ms` on, and returns what the server reads.
fn ask(film: &mut FilmPlayback, position_ms: u64) -> Value {
    let path = format!("/api/v1/stream/{MEDIA}/playback");
    ask_at(film, &path, position_ms)
}

fn ask_at(film: &mut FilmPlayback, path: &str, position_ms: u64) -> Value {
    let device = json!({
        "players": [{"name": "media3", "containers": ["matroska"]}],
        "screen": {"width": 1920, "height": 1080},
        "audio_channels": 2,
    });
    let device = serde_json::from_value(device).unwrap();
    let languages = FilmLanguages {
        audio_language: Some("de".into()),
        ..FilmLanguages::default()
    };
    let request = film.request(device, languages, position_ms).unwrap();
    assert_eq!(request.method, FeatureMethod::Post);
    assert_eq!(request.path, path);
    serde_json::from_slice(&request.body.unwrap()).unwrap()
}

fn answer(film: &mut FilmPlayback, playback: &Playback) -> FilmStart {
    let body = serde_json::to_vec(&ApiResponse::success(playback)).unwrap();
    match film.answered(200, None, &body) {
        FilmAnswer::Play { start, .. } => start,
        other => panic!("{other:?}"),
    }
}

fn refused(status: u16, media_error: Option<&str>) -> FilmTrouble {
    FilmTrouble::Refused {
        status,
        media_error: media_error.map(str::to_owned),
    }
}

#[test]
fn description_is_requested_only_on_devices_that_want_it() {
    let mut film = film();
    let original = ask(&mut film, 0);
    assert!(original["kept"].get("prefer_audio_description").is_none());
    let device = serde_json::from_value(original["device"].clone()).unwrap();
    let languages = FilmLanguages {
        prefer_audio_description: true,
        ..FilmLanguages::default()
    };
    let request = film.request(device, languages, 0).unwrap();
    let sent: Value = serde_json::from_slice(&request.body.unwrap()).unwrap();
    assert_eq!(sent["kept"], json!({"prefer_audio_description": true}));
}

#[test]
fn a_new_request_takes_over_from_the_last() {
    let mut film = film();
    assert_eq!(film.closed(), None);
    let asked = ask(&mut film, 90_500);
    assert_eq!(asked["position"], 90.5);
    assert_eq!(asked["kept"], json!({"audio_language": "de"}));
    assert_eq!(asked["device"]["players"][0]["name"], "media3");
    assert_eq!(asked.get("replaces"), None);

    let start = answer(&mut film, &original());
    assert_eq!((start.stream, start.note), (None, None));
    let session = original().session;
    assert_eq!(ask(&mut film, 0)["replaces"], json!(session));

    let start = answer(&mut film, &converted());
    let session = converted().session;
    let stream = format!("?transcode_session={session}&asset=main.m3u8");
    assert_eq!(start.stream, Some(stream));
    assert_eq!(start.note, converted().note);
    let about = |film: &FilmPlayback, sound| {
        let lines = film.details(sound).into_iter();
        lines.map(|one| one.label).collect::<Vec<_>>()
    };
    let lines = ["Original", "Picture", "Sound", "Subtitles", "Why", "Player"];
    assert_eq!(about(&film, None), lines);
    assert_eq!(about(&film, Some(1)), lines);
    assert!(!about(&film, Some(9)).contains(&"Sound".to_owned()));
    let close = film.closed().unwrap();
    assert_eq!(close.method, FeatureMethod::Delete);
    let path = format!("/api/v1/stream/{MEDIA}/playback/{session}");
    assert_eq!(close.path, path);
}

#[test]
fn the_original_does_not_depend_on_an_answer() {
    let responses: [(u16, &[u8]); 5] = [
        (404, b"Not found"),
        (405, b""),
        (500, b"{}"),
        (503, b"busy"),
        (200, b"<html>"),
    ];
    for (status, body) in responses {
        let mut film = film();
        ask(&mut film, 0);
        let original = FilmAnswer::Play {
            start: FilmStart::default(),
            same: false,
        };
        assert_eq!(film.answered(status, None, body), original, "{status}");
        // When it does not play, only the server can help.
        assert_eq!(film.stopped("media3", FilmTrouble::Video, 0), NOW);
        ask(&mut film, 0);
        let again = film.answered(status, None, body);
        let away = status == 503;
        assert_eq!(again, FilmAnswer::NoAnswer { away }, "{status}");
        // It may have been a decoder that another app was using.
        film.start_over();
        ask(&mut film, 0);
        assert_eq!(film.answered(status, None, body), original, "{status}");
    }
    // Nor does it when the server answered before.
    let mut film = film();
    ask(&mut film, 0);
    let start = answer(&mut film, &original());
    ask(&mut film, 60_000);
    let same = true;
    assert_eq!(film.unanswered(), FilmAnswer::Play { start, same });
    // A film that is being converted needs the server.
    ask(&mut film, 60_000);
    answer(&mut film, &converted());
    ask(&mut film, 90_000);
    assert_eq!(film.unanswered(), FilmAnswer::NoAnswer { away: true });
}

/// Two files that can play a title, the first of them playing.
fn sources() -> (Vec<TitleSource>, [String; 2]) {
    let files = [0xa1, 0xa2].map(Uuid::from_u128);
    let source = |file, name: &str, cut: &str, plays| TitleSource {
        file,
        name: name.into(),
        cut: Some(cut.into()),
        about: "1080p · HEVC".into(),
        plays,
        trouble: None,
    };
    let all = vec![
        source(files[0], "This server", "1 h 57 min", true),
        source(files[1], "Uncle Bob", "2 h 11 min", false),
    ];
    (all, files.map(|file| file.to_string()))
}

#[test]
fn a_picked_file_is_named_once_and_starts_where_its_cut_does() {
    let mut film = film();
    assert!(ask(&mut film, 600_000).get("pick").is_none());
    let (all, [_, longer]) = sources();
    let playback = Playback {
        sources: all,
        ..original()
    };
    assert_eq!(answer(&mut film, &playback).starts_at_ms, None);
    let known = film.sources().to_vec();
    assert_eq!(known.len(), 2);
    assert_eq!((&*known[1].name, &known[1].file), ("Uncle Bob", &longer));

    // Its tracks have other numbers, and this device may well play it.
    film.choose_soundtrack(Some(1));
    film.stopped("media3", FilmTrouble::Video, 600_000);
    film.stopped("media3", FilmTrouble::Video, 600_000);
    film.pick(&longer).unwrap();
    let asked = ask(&mut film, 610_000);
    assert_eq!(asked["pick"], longer);
    assert!(asked.get("audio").is_none() && asked.get("failed").is_none());
    let playback = Playback {
        starts_at: Some(12.5),
        sources: with_playing(1),
        ..playback
    };
    assert_eq!(answer(&mut film, &playback).starts_at_ms, Some(12_500));
    let asked = ask(&mut film, 900_000);
    assert!(asked.get("pick").is_none(), "it is known now");
    assert!(
        asked.get("audio").is_none(),
        "that was one of the other file"
    );
    // Whoever has jumped on since stays there, whatever was saved before.
    assert_eq!(answer(&mut film, &playback).starts_at_ms, None);
    assert!(film.pick("not a file").is_err());
}

/// The same two files with this one playing.
fn with_playing(at: usize) -> Vec<TitleSource> {
    let mut all = sources().0;
    for (n, one) in all.iter_mut().enumerate() {
        one.plays = n == at;
    }
    all
}

#[test]
fn two_originals_are_not_the_same_film_to_a_player() {
    let mut film = film();
    ask(&mut film, 0);
    let playing = |at| Playback {
        sources: with_playing(at),
        ..original()
    };
    let answered = |film: &mut FilmPlayback, at| {
        let body = ApiResponse::success(playing(at));
        let body = serde_json::to_vec(&body).unwrap();
        match film.answered(200, None, &body) {
            FilmAnswer::Play { same, .. } => same,
            other => panic!("{other:?}"),
        }
    };
    assert!(!answered(&mut film, 0));
    ask(&mut film, 60_000);
    assert!(answered(&mut film, 0), "nothing has changed");
    // Under the address of the film there is another file from now on, with
    // or without a pick.
    ask(&mut film, 60_000);
    assert!(!answered(&mut film, 1));
    // One file alone is the film itself.
    let mut film = self::film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    ask(&mut film, 60_000);
    assert_eq!(film.unanswered(), {
        let start = film.current.as_ref().unwrap().start.clone();
        FilmAnswer::Play { start, same: true }
    });
}

#[test]
fn a_pick_that_nobody_answers_changes_nothing() {
    let (_, [_, longer]) = sources();
    let mut film = film();
    ask(&mut film, 0);
    let playback = Playback {
        sources: with_playing(0),
        starts_at: Some(30.0),
        ..original()
    };
    answer(&mut film, &playback);
    film.choose_soundtrack(Some(1));
    film.pick(&longer).unwrap();
    ask(&mut film, 60_000);
    // The viewer has to hear that it came to nothing.
    assert_eq!(film.unanswered(), FilmAnswer::NoAnswer { away: true });
    let asked = ask(&mut film, 70_000);
    assert!(asked.get("pick").is_none(), "nobody wants it any more");
    assert_eq!(asked["audio"], 1, "that is still a track of what plays");

    // The player breaks off later, and the server is away. The film goes on
    // where it was, and not where it once began.
    film.stopped("media3", FilmTrouble::Network, 2_700_000);
    ask(&mut film, 2_700_000);
    match film.unanswered() {
        FilmAnswer::Play { start, .. } => assert_eq!(start.starts_at_ms, None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn others_who_watch_along_see_the_same_cut() {
    let (_, [own, longer]) = sources();
    let media: Uuid = own.parse().unwrap();
    let mut film = FilmPlayback::new(&own).unwrap();
    let path = format!("/api/v1/stream/{media}/playback");
    assert!(ask_at(&mut film, &path, 0).get("together").is_none());
    let playback = |at| Playback {
        sources: with_playing(at),
        ..original()
    };
    film.pick(&longer).unwrap();
    ask_at(&mut film, &path, 0);
    // A party begins while the longer cut is on its way to the screen.
    assert!(!film.watch_together(true), "nothing else plays yet");
    answer(&mut film, &playback(1));
    assert_eq!(film.file(), longer);
    let loading = FilmLoading {
        waiting: false,
        position_ms: 1_000,
        loaded_ms: None,
        received: None,
        pace: None,
    };
    assert_eq!(film.loading(100_000, loading), FilmAdvice::Ask);
    assert!(film.watch_together(true));
    film.pick(&longer).unwrap();
    let asked = ask_at(&mut film, &path, 60_000);
    assert_eq!(asked["together"], true);
    assert!(asked.get("pick").is_none());
    // The request gets lost, so somebody has to ask once more, but not all
    // the time.
    film.unanswered();
    assert_eq!(film.loading(100_100, loading), FilmAdvice::GoOn);
    assert_eq!(film.loading(200_000, loading), FilmAdvice::Ask);
    ask_at(&mut film, &path, 60_000);
    film.answered(404, None, b"");
    assert_eq!(film.loading(200_100, loading), FilmAdvice::GoOn);
    // Without the cut that the others watch, this one ends.
    let mut without = film.clone();
    ask_at(&mut without, &path, 60_000);
    let refusal = br#"{"status":"error","error":"Not there."}"#;
    let refused = without.answered(422, None, refusal);
    let message = "Not there.".to_owned();
    assert_eq!(
        refused,
        FilmAnswer::Unplayable {
            message,
            ends: true
        }
    );
    assert_eq!(without.loading(900_000, loading), FilmAdvice::GoOn);
    ask_at(&mut film, &path, 60_000);
    answer(&mut film, &playback(0));
    assert_eq!(film.loading(300_000, loading), FilmAdvice::GoOn);
    assert!(film.sources().is_empty(), "there is nothing to pick");
    assert_eq!(film.file(), own);
    assert!(film.plays_own_file() && !film.watch_together(true));
    let refusal = json!({
        "status": "error", "error": "No", "data": {"offer": longer},
    });
    film.answered(422, None, refusal.to_string().as_bytes());
    assert_eq!(film.offered(), None);

    let mut next = film.next(0, &longer).unwrap();
    let path = format!("/api/v1/stream/{longer}/playback");
    assert_eq!(ask_at(&mut next, &path, 0)["together"], true);
    // Whoever leaves goes on with what plays.
    assert!(!film.watch_together(false));
    let path = format!("/api/v1/stream/{media}/playback");
    assert!(ask_at(&mut film, &path, 0).get("together").is_none());
}

#[test]
fn a_refusal_can_offer_another_file() {
    let (all, [_, longer]) = sources();
    let body = json!({
        "status": "error",
        "data": {"reasons": [], "offer": longer, "sources": all},
        "error": "The file on this server is not there. Uncle Bob has another \
                  cut (2 h 11 min).",
    });
    let mut film = film();
    ask(&mut film, 0);
    let refused = film.answered(422, None, body.to_string().as_bytes());
    assert!(matches!(
        refused,
        FilmAnswer::Unplayable { message, .. } if message.contains("Bob")
    ));
    assert_eq!(film.offered(), Some(longer));
    assert_eq!(film.sources().len(), 2);
    ask(&mut film, 0);
    answer(&mut film, &original());
    assert_eq!((film.offered(), film.sources().len()), (None, 0));
}

#[test]
fn a_pick_outlives_the_answer_to_an_older_request() {
    let (_, [_, longer]) = sources();
    let playback = Playback {
        sources: with_playing(0),
        ..original()
    };
    let refusal = br#"{"status":"error","error":"No"}"#;
    // Whatever comes of the older one.
    type Answer = fn(&mut FilmPlayback, &Playback);
    let answers: [Answer; 3] = [
        |film, playback| drop(answer(film, playback)),
        |film, _| drop(film.unanswered()),
        |film, _| drop(film.answered(422, None, br#"{"error":"No"}"#)),
    ];
    for later in answers {
        let mut film = film();
        ask(&mut film, 0);
        answer(&mut film, &playback);
        ask(&mut film, 60_000);
        film.pick(&longer).unwrap();
        later(&mut film, &playback);
        // The app hears that there is something left to ask.
        let loading = FilmLoading {
            waiting: false,
            position_ms: 61_000,
            loaded_ms: None,
            received: None,
            pace: None,
        };
        assert_eq!(film.loading(100_000, loading), FilmAdvice::Ask);
        assert_eq!(ask(&mut film, 61_000)["pick"], longer);
        film.answered(422, None, refusal);
        assert!(ask(&mut film, 61_000).get("pick").is_none());
    }
}

#[test]
fn what_goes_on_after_a_refusal_keeps_its_mark() {
    let mut film = film();
    ask(&mut film, 0);
    let playback = Playback {
        sources: with_playing(1),
        ..original()
    };
    answer(&mut film, &playback);
    assert!(!film.plays_own_file());
    let marks = |film: &FilmPlayback| {
        let all = film.sources().iter();
        all.map(|one| one.plays).collect::<Vec<_>>()
    };
    let nobody: Vec<TitleSource> = sources()
        .0
        .into_iter()
        .map(|one| TitleSource {
            plays: false,
            ..one
        })
        .collect();
    for all in [json!([]), json!(nobody)] {
        ask(&mut film, 60_000);
        let body = json!({
            "status": "error",
            "data": {"reasons": [], "sources": all},
            "error": "This server does not convert videos.",
        });
        film.answered(422, None, body.to_string().as_bytes());
        assert_eq!(marks(&film), [false, true], "{body}");
    }
    let one = self::film();
    assert!(one.plays_own_file());
}

#[test]
fn a_refusal_says_why() {
    let sentence = "This device cannot play this video: AV1 cannot be \
                    played here";
    let body = json!({
        "status": "error",
        "data": {"reasons": [{"kind": "video_codec", "detail": "AV1"}]},
        "error": sentence,
    });
    let mut film = film();
    ask(&mut film, 0);
    let refused = film.answered(422, None, body.to_string().as_bytes());
    let message = sentence.to_owned();
    let ends = false;
    assert_eq!(refused, FilmAnswer::Unplayable { message, ends });
    assert!(matches!(
        film.answered(422, None, b"<html>"),
        FilmAnswer::Unplayable { message, .. } if !message.is_empty()
    ));
    assert!(!film.busy());

    let body = json!({
        "status": "error",
        "data": {"reasons": [{"kind": "video_codec"}, {"kind": "server_busy"}]},
        "error": "The server is busy",
    });
    film.answered(422, None, body.to_string().as_bytes());
    assert!(film.busy());
    ask(&mut film, 0);
    answer(&mut film, &original());
    assert!(!film.busy());
}

#[test]
fn an_answer_only_adds_to_the_address_of_the_film() {
    for address in [
        "https://example.org/",
        "//example.org/",
        "/api/v1/stream/other",
        "?asset=a b",
        "?asset=a#b",
        "",
    ] {
        let read_one = |playback: &Playback| {
            let body = ApiResponse::success(playback);
            read(200, None, &serde_json::to_vec(&body).unwrap())
        };
        let mut playback = original();
        playback.subtitles[2].delivery = SubtitleDelivery::File {
            address: address.into(),
            format: FilmSubtitleFormat::Srt,
        };
        let read = read_one(&playback).unwrap();
        assert_eq!(read.start.subtitles.len(), 2, "{address}");
        playback.stream = Some(address.into());
        let refused = read_one(&playback).unwrap_err();
        assert_eq!(refused, ResponseError::Malformed, "{address}");
    }
}

#[test]
fn a_later_server_may_know_other_kinds_of_film() {
    let mut film = film();
    ask(&mut film, 0);
    let mut body =
        serde_json::to_value(ApiResponse::success(converted())).unwrap();
    body["data"]["source"]["video"][0]["transfer"] = json!("new");
    body["data"]["source"]["subtitles"][0]["form"] = json!("new");
    let answer = film.answered(200, None, body.to_string().as_bytes());
    let FilmAnswer::Play { start, .. } = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(start.stream, converted().stream);
}

#[test]
fn what_did_not_play_is_reported() {
    let mut film = film();
    assert_eq!(
        film.stopped("media3", FilmTrouble::Audio, 0),
        FilmRecovery::GiveUp
    );
    ask(&mut film, 0);
    answer(&mut film, &original());
    assert_eq!(film.stopped("media3", FilmTrouble::Audio, 800), NOW);
    let first =
        json!({"player": "media3", "method": "original", "part": "audio"});
    assert_eq!(ask(&mut film, 800)["failed"], json!([first]));
    answer(&mut film, &converted());
    assert_eq!(film.stopped("media3", FilmTrouble::Unknown, 900), NOW);
    let second = json!({"player": "media3", "method": "video_converted"});
    // The server counts them, so equal ones stay apart.
    answer(&mut film, &converted());
    assert_eq!(film.stopped("media3", FilmTrouble::Unknown, 900), NOW);
    let failed = json!([first, second, second]);
    assert_eq!(ask(&mut film, 900)["failed"], failed);
}

#[test]
fn a_player_that_worked_gets_another_chance() {
    let hour = 3_600_000;
    // It began earlier in the film, or the viewer went back since.
    for from in [0, 2 * hour] {
        let mut film = film();
        ask(&mut film, from);
        answer(&mut film, &original());
        // The screen went away, or another app took the decoder.
        assert_eq!(film.stopped("media3", FilmTrouble::Video, hour), NOW);
        assert_eq!(ask(&mut film, hour).get("failed"), None);
        answer(&mut film, &original());
        // It is this part of the film after all.
        let near = hour + 900;
        assert_eq!(film.stopped("media3", FilmTrouble::Video, near), NOW);
        let failed = ask(&mut film, hour)["failed"].clone();
        assert_eq!(failed.as_array().map(Vec::len), Some(1));
    }
}

#[test]
fn a_stream_that_ends_is_asked_for_again() {
    let ended = || refused(410, Some("playback-ended"));
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    // The original is gone when the server says so.
    assert_eq!(film.stopped("media3", ended(), 0), FilmRecovery::GiveUp);

    answer(&mut film, &converted());
    for after_seconds in [0, 2, 5, 5, 5, 5] {
        let recovery = film.stopped("media3", ended(), 5_000);
        assert_eq!(recovery, FilmRecovery::Ask { after_seconds });
    }
    assert_eq!(film.stopped("media3", ended(), 5_000), FilmRecovery::GiveUp);
    // Unless the viewer wants more, or it is somewhere else in the film.
    film.start_over();
    assert_eq!(film.stopped("media3", ended(), 5_000), NOW);
    for (status, error) in [
        (503, Some("conversion-failed")),
        (416, Some("conversion-changed")),
        (404, None),
    ] {
        let position = u64::from(status) * 1_000_000;
        let trouble = refused(status, error);
        assert_eq!(film.stopped("media3", trouble, position), NOW, "{status}");
    }
    for (status, error) in [
        (401, None),
        (404, Some("media-not-found")),
        (503, Some("library-offline")),
    ] {
        let trouble = refused(status, error);
        let recovery = film.stopped("media3", trouble, 0);
        assert_eq!(recovery, FilmRecovery::GiveUp, "{status}");
    }
    // A server that stumbles comes back, whatever plays.
    answer(&mut film, &original());
    for (after_seconds, trouble) in [
        (0, refused(500, Some("internal"))),
        (2, refused(500, None)),
        (5, refused(429, None)),
        (10, refused(500, None)),
        (15, refused(500, None)),
        (15, refused(500, None)),
    ] {
        let recovery = film.stopped("media3", trouble, 9_000_000);
        assert_eq!(recovery, FilmRecovery::Ask { after_seconds });
    }
    // None of it says anything about the player.
    assert_eq!(ask(&mut film, 0).get("failed"), None);
}

#[test]
fn a_film_waits_for_a_server_that_restarts() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &converted());
    let mut away = [FilmTrouble::Network, refused(502, None)]
        .into_iter()
        .cycle();
    let mut stopped = |film: &mut FilmPlayback| {
        film.stopped("media3", away.next().unwrap(), 5_000)
    };
    for after_seconds in [0, 2, 5, 10, 10, 10, 10, 10] {
        let recovery = stopped(&mut film);
        assert_eq!(recovery, FilmRecovery::Ask { after_seconds });
    }
    // It is back and has to make the stream again. Nothing of that was tried.
    let forgotten = refused(404, Some("playback-ended"));
    assert_eq!(film.stopped("media3", forgotten, 5_000), NOW);
    assert_eq!(ask(&mut film, 5_000).get("failed"), None);

    // It does not come back.
    let mut waited = 57;
    while let FilmRecovery::Ask { after_seconds } = stopped(&mut film) {
        waited += after_seconds;
    }
    assert_eq!(waited, 117);
}

#[test]
fn a_soundtrack_chosen_by_hand_stays_whatever_plays() {
    let mut film = film();
    let tracks = |start: FilmStart| {
        let tracks = start.soundtracks.into_iter();
        tracks
            .map(|one| (one.track, one.name, one.chosen))
            .collect::<Vec<_>>()
    };
    assert_eq!(ask(&mut film, 0).get("audio"), None);
    let start = answer(&mut film, &original());
    assert!(start.soundtracks[0].is_default);
    assert!(start.soundtracks[1].visual_impaired);
    assert!(start.soundtracks[2].matches_default);
    assert_eq!(
        tracks(start),
        [(1, None, false), (2, None, false), (5, None, false)]
    );
    film.choose_soundtrack(Some(2));
    assert_eq!(ask(&mut film, 0)["audio"], 2);
    let FilmAnswer::Play { start, .. } = film.unanswered() else {
        panic!()
    };
    assert_eq!(
        tracks(start),
        [(1, None, false), (2, None, true), (5, None, false)]
    );

    let mut stream = converted();
    let mut german = stream.audio[0].clone();
    (german.track, german.name) = (2, "German".into());
    stream.audio.insert(0, german);
    let start = answer(&mut film, &stream);
    assert!(start.soundtracks[0].visual_impaired);
    assert!(start.soundtracks[1].is_default);
    assert_eq!(start.soundtracks[1].channels, Some(6));
    let (german, english) = (Some("German".into()), Some("English".into()));
    assert_eq!(tracks(start), [(2, german, true), (1, english, false)]);
    // The server does not know every track that a player finds.
    film.choose_soundtrack(None);
    assert_eq!(ask(&mut film, 0).get("audio"), None);
}

#[test]
fn only_subtitles_in_the_picture_take_a_request() {
    let mut film = film();
    ask(&mut film, 0);
    let start = answer(&mut film, &original());
    assert_eq!(start.drawn, None);
    let [pictures, drawn, file] = &start.subtitles[..] else {
        panic!("{start:?}")
    };
    assert_eq!(pictures.source, FilmSubtitleSource::Player { name: None });
    assert_eq!(drawn.source, FilmSubtitleSource::Server);
    assert!(
        file.forced
            && matches!(&file.source,
        FilmSubtitleSource::File { address, .. } if address.starts_with('?'))
    );

    let choice = |one: &FilmSubtitle| Some(one.choice.clone());
    assert!(!film.choose_subtitle(choice(pictures)));
    assert!(!film.choose_subtitle(choice(file)));
    // The player has what it needs to go on, even without the server.
    assert!(matches!(film.unanswered(), FilmAnswer::Play { .. }));
    assert!(film.choose_subtitle(choice(drawn)));
    assert_eq!(film.unanswered(), FilmAnswer::NoAnswer { away: true });
    assert_eq!(ask(&mut film, 0)["subtitle"], json!({"track": 4}));
    let start = answer(&mut film, &converted());
    assert_eq!(start.drawn, Some(FilmSubtitleChoice::Track(4)));
    // They are there until the server makes another picture.
    assert!(!film.choose_subtitle(start.drawn));
    assert!(film.choose_subtitle(None));
    assert!(film.choose_subtitle(Some(FilmSubtitleChoice::Off)));
    assert_eq!(ask(&mut film, 0)["subtitle"], "off");
}

/// Says every second for `seconds` how the film loads, until there is advice.
/// Returns when that was.
fn load(
    film: &mut FilmPlayback,
    from_s: u64,
    seconds: u64,
    mut loading: impl FnMut(u64) -> FilmLoading,
) -> Option<(u64, FilmAdvice)> {
    (from_s..from_s + seconds).find_map(|now| {
        let advice = film.loading(now * 1000, loading(now - from_s));
        (advice != FilmAdvice::GoOn).then_some((now, advice))
    })
}

fn plays(_: u64) -> FilmLoading {
    FilmLoading {
        position_ms: 60_000,
        loaded_ms: Some(75_000),
        ..FilmLoading::default()
    }
}

/// What the server is told next, when the film loads like this.
fn asks(
    film: &mut FilmPlayback,
    from_s: u64,
    seconds: u64,
    loading: impl FnMut(u64) -> FilmLoading,
) -> (u64, Value) {
    let (at, advice) = load(film, from_s, seconds, loading).unwrap();
    assert_eq!(advice, FilmAdvice::Ask);
    (at, ask(film, 60_000))
}

/// When the app is to measure the connection, and with how many bytes.
fn measures(
    film: &mut FilmPlayback,
    from_s: u64,
    seconds: u64,
    loading: impl FnMut(u64) -> FilmLoading,
) -> (u64, u64) {
    match load(film, from_s, seconds, loading) {
        Some((at, FilmAdvice::Measure { bytes, .. })) => (at, bytes),
        other => panic!("{other:?}"),
    }
}

/// The original at another rate than the 62 Mb/s it takes here.
fn original_of(bit_rate: u64) -> Playback {
    let mut playback = original();
    playback.source.as_mut().unwrap().bit_rate = Some(bit_rate);
    playback
}

/// Waits while so many bytes come in a second.
fn waits(bytes: u64) -> impl FnMut(u64) -> FilmLoading {
    move |second| FilmLoading {
        waiting: true,
        position_ms: 60_000,
        received: Some(second * bytes),
        ..FilmLoading::default()
    }
}

#[test]
fn a_connection_is_too_slow_when_the_film_waits_although_it_comes() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    assert_eq!(load(&mut film, 0, 60, plays), None);
    assert_eq!(load(&mut film, 60, 30, waits(9_000_000)), None);
    // An app that sleeps does not see how much time it takes.
    for minute in 1..10 {
        let loading = waits(1_000)(minute);
        let advice = film.loading(91_000 + minute * 60_000, loading);
        assert_eq!(advice, FilmAdvice::GoOn);
    }
    let (at, asked) = asks(&mut film, 700, 30, waits(1_000_000));
    assert_eq!(at, 704);
    assert_eq!(asked["connection"], 8_000_000);
    assert_eq!(asked["still_playing"], true);
    // It goes on until the answer is there.
    assert_eq!(load(&mut film, 705, 5, waits(1_000_000)), None);
    answer(&mut film, &converted());

    // Now and then it is measured.
    let (at, _) = measures(&mut film, 705, 100, plays);
    assert_eq!(at, 724);
    assert!(!film.measured(at * 1000, 3_000_000, 2_500));
    let (at, bytes) = measures(&mut film, at, 100, plays);
    assert_eq!(at, 764);
    // Enough for more of the film, though not for all of it.
    assert!(film.measured(at * 1000, bytes, 1_000));
    assert_eq!(ask(&mut film, 60_000)["connection"], bytes * 8);
    answer(&mut film, &converted());
    let (at, _) = measures(&mut film, at, 100, plays);
    assert_eq!(at, 844);
    // 80 Mb/s for 62.
    assert!(film.measured(at * 1000, 25_000_000, 2_500));
    assert_eq!(ask(&mut film, 60_000).get("connection"), None);
    answer(&mut film, &original());

    // A connection that does this again is measured less often.
    let (at, _) = asks(&mut film, 850, 30, waits(1_000_000));
    assert_eq!(at, 854);
    answer(&mut film, &converted());
    assert_eq!(measures(&mut film, 855, 200, plays).0, 1014);
}

#[test]
fn the_connection_is_measured_while_a_player_waits_in_silence() {
    let silent = |_| FilmLoading {
        waiting: true,
        ..FilmLoading::default()
    };
    let broke_off = |second: u64| FilmLoading {
        received: Some(second.min(2) * 1_000_000),
        ..silent(second)
    };
    let kinds: [&dyn Fn(u64) -> FilmLoading; 2] = [&silent, &broke_off];
    for waits in kinds {
        let mut film = film();
        ask(&mut film, 0);
        answer(&mut film, &original());
        // Nothing comes, or more than enough: the server takes its time.
        let mut from = 0;
        for bytes in [0, 30_000_000] {
            let goes_on = |second| waits(from + second);
            let (at, _) = measures(&mut film, from, 60, goes_on);
            assert!((3..=40).contains(&(at - from)), "{at}");
            assert!(!film.measured(at * 1000, bytes, 2_500));
            from = at;
        }
        let goes_on = |second| waits(from + second);
        let (at, _) = measures(&mut film, from, 60, goes_on);
        assert!(film.measured(at * 1000, 1_000_000, 2_500));
        // The player took as much for itself.
        assert_eq!(ask(&mut film, 0)["connection"], 6_400_000);
    }
}

#[test]
fn what_loads_meanwhile_counts_when_the_connection_is_measured() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original_of(5_000_000));
    let (_, asked) = asks(&mut film, 0, 30, waits(250_000));
    assert_eq!(asked["connection"], 2_000_000);
    answer(&mut film, &converted());
    // It loads far ahead, and leaves half of 6 Mb/s to the measurement.
    let loads = |second: u64| FilmLoading {
        received: Some(second * 375_000),
        ..plays(second)
    };
    let (at, bytes) = measures(&mut film, 4, 60, loads);
    // No more than it takes to tell.
    assert!((2_000_000..3_000_000).contains(&bytes), "{bytes}");
    let goes_on = |second| loads(at - 4 + second);
    assert_eq!(load(&mut film, at, 4, goes_on), None);
    assert!(film.measured((at + 3) * 1000, 937_500, 2_500));
    assert_eq!(ask(&mut film, 60_000).get("connection"), None);
}

#[test]
fn the_server_hears_of_what_it_missed() {
    let error = |film: &mut FilmPlayback| film.answered(500, None, b"");
    let lost = |film: &mut FilmPlayback| film.unanswered();
    let ways: [&dyn Fn(&mut FilmPlayback) -> FilmAnswer; 2] = [&error, &lost];
    for miss in ways {
        // The film itself. It plays all the same.
        let mut film = film();
        ask(&mut film, 0);
        let mut at = 0;
        for pause in [2, 4, 8, 16] {
            assert!(matches!(miss(&mut film), FilmAnswer::Play { .. }));
            let (next, asked) = asks(&mut film, at, 60, plays);
            assert_eq!(next - at, pause);
            assert_eq!(asked["still_playing"], true);
            at = next;
        }
        answer(&mut film, &original());
        assert_eq!(load(&mut film, at, 600, plays), None);

        // The viewer's limit. Another begins while this one is under way.
        film.allow(Some(4_000_000));
        let (at, asked) = asks(&mut film, 700, 1, plays);
        assert_eq!(asked["limit"], 4_000_000);
        let goes_on = miss(&mut film);
        assert!(matches!(goes_on, FilmAnswer::Play { same: true, .. }));
        let (at, asked) = asks(&mut film, at, 5, plays);
        assert_eq!((at, &asked["limit"]), (702, &json!(4_000_000)));
        film.allow(Some(1_500_000));
        assert_eq!(load(&mut film, at, 5, plays), None);
        answer(&mut film, &converted());
        let (_, asked) = asks(&mut film, 710, 1, plays);
        assert_eq!(asked["limit"], 1_500_000);
        answer(&mut film, &converted());
        film.allow(None);
        let (_, asked) = asks(&mut film, 711, 1, plays);
        assert_eq!(asked.get("limit"), None);
        answer(&mut film, &original());

        // A slow connection, and that it has recovered.
        let (at, _) = asks(&mut film, 720, 9, waits(1_000_000));
        miss(&mut film);
        let (next, asked) = asks(&mut film, at, 9, waits(1_000_000));
        assert_eq!((next - at, &asked["connection"]), (2, &json!(8_000_000)));
        answer(&mut film, &converted());
        let (at, _) = measures(&mut film, at, 60, plays);
        assert!(film.measured(at * 1000, 30_000_000, 2_500));
        assert_eq!(ask(&mut film, 60_000).get("connection"), None);
        assert!(matches!(miss(&mut film), FilmAnswer::NoAnswer { .. }));
        let (next, asked) = asks(&mut film, at, 9, plays);
        assert_eq!((next - at, asked.get("connection")), (2, None));
    }
    // An older server does not know the question.
    let responses: [(u16, &[u8]); 3] =
        [(404, b"Not found"), (405, b""), (200, b"<html>")];
    for (status, body) in responses {
        let mut film = film();
        ask(&mut film, 0);
        film.answered(status, None, body);
        assert_eq!(load(&mut film, 0, 600, plays), None, "{status}");
    }
}

#[test]
fn a_film_that_stopped_is_not_judged_by_its_connection() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    film.stopped("mpv", FilmTrouble::Network, 60_000);
    assert_eq!(load(&mut film, 20, 5, waits(1_000_000)), None);
    // It only seemed to have stopped.
    film.went_on();
    assert!(load(&mut film, 30, 5, waits(1_000_000)).is_some());
}

#[test]
fn a_connection_too_slow_for_anything_is_what_the_viewer_hears_about() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    assert_eq!(film.note(), None);
    asks(&mut film, 0, 30, waits(30_000));
    let made = answer(&mut film, &converted()).note;
    assert!(made.is_some());
    assert_eq!(film.note().as_deref(), Some("Connection too slow"));
    // Nobody looks any more once the viewer has chosen.
    let mut chosen = film.clone();
    assert!(chosen.choose_quality(FilmQuality::P480));
    assert_eq!(chosen.note(), made);
    // Once more gets through, what the server made is worth a word.
    let (at, _) = measures(&mut film, 5, 100, plays);
    film.measured(at * 1000, 500_000, 2_500);
    assert_eq!(film.note(), made);
}

#[test]
fn a_player_that_counts_seconds_shows_a_slow_connection_too() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    // Four seconds of film come every eight.
    let pieces = |second| FilmLoading {
        waiting: true,
        loaded_ms: Some(second / 8 * 4_000),
        ..FilmLoading::default()
    };
    let (at, _) = measures(&mut film, 0, 8, pieces);
    film.measured(at * 1000, 0, 0);
    let goes_on = |second| pieces(at + second);
    let (_, asked) = asks(&mut film, at, 30, goes_on);
    let speed = asked["connection"].as_u64().unwrap();
    assert!((20_000_000..35_000_000).contains(&speed), "{speed}");
}

#[test]
fn a_slow_server_is_not_taken_for_a_slow_connection() {
    // A little less than the film takes comes, once the server has begun.
    let made = converted();
    let bytes = made.video.as_ref().unwrap().bit_rate.unwrap() / 8;
    for (silence, doubt) in [(0, 7), (5, 12)] {
        let mut film = film();
        ask(&mut film, 0);
        answer(&mut film, &made);
        let begins = |second: u64| waits(bytes)(second.saturating_sub(silence));
        let (at, _) = measures(&mut film, 0, 30, begins);
        assert_eq!(at, doubt);
        assert!(!film.measured(at * 1000, 30_000_000, 2_500));
        // It is not doubted all the time.
        let (at, _) = measures(&mut film, at, 60, begins);
        assert_eq!(at, doubt + 20);
        assert!(film.measured(at * 1000, bytes, 2_000));
        assert_eq!(ask(&mut film, 60_000)["connection"], bytes * 8);
    }
}

#[test]
fn a_film_that_plays_faster_takes_more() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original_of(5_000_000));
    assert_eq!(load(&mut film, 0, 30, waits(1_000_000)), None);
    let faster = |second| FilmLoading {
        pace: Some(200),
        ..waits(1_000_000)(30 + second)
    };
    let (_, asked) = asks(&mut film, 30, 30, faster);
    assert_eq!(asked["connection"], 4_000_000);
    answer(&mut film, &converted());
    // A player that loads the film again says nothing about its speed.
    assert_eq!(load(&mut film, 40, 1, plays), None);
    let at = |pace| {
        move |second| FilmLoading {
            pace: Some(pace),
            ..plays(second)
        }
    };
    let (_, asked) = asks(&mut film, 41, 1, at(100));
    assert_eq!(asked["connection"], 8_000_000);
    answer(&mut film, &converted());
    // Whoever watches with others is sometimes a little faster.
    assert_eq!(load(&mut film, 42, 5, at(105)), None);
}

#[test]
fn a_slow_connection_is_left_to_those_that_can_do_more() {
    let adapts = || {
        let device = json!({
            "players": [{
                "name": "media3",
                "stream": {"video": [], "audio": [], "adaptive": true},
            }],
            "screen": {"width": 1920, "height": 1080},
            "audio_channels": 2,
        });
        serde_json::from_value::<FilmDevice>(device).unwrap()
    };
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    load(&mut film, 0, 30, waits(100_000)).unwrap();
    film.request(adapts(), FilmLanguages::default(), 0).unwrap();
    // The player has several qualities now, and picks one itself.
    answer(&mut film, &converted());
    assert_eq!(load(&mut film, 10, 15, waits(100_000)), None);

    // A server that cannot make less is not asked all the time.
    let mut film = FilmPlayback::new(&MEDIA.to_string()).unwrap();
    ask(&mut film, 0);
    answer(&mut film, &original());
    asks(&mut film, 0, 30, waits(100_000));
    let body = ApiResponse::success(original());
    let body = serde_json::to_vec(&body).unwrap();
    assert!(matches!(
        film.answered(200, None, &body),
        FilmAnswer::Play { same: true, .. }
    ));
    assert_eq!(load(&mut film, 10, 200, waits(100_000)), None);
}

#[test]
fn the_next_film_starts_with_what_this_one_showed() {
    let next = "00000000-0000-4000-8000-000000000502";
    let request = |film: &mut FilmPlayback, position_ms| {
        ask_at(
            film,
            &format!("/api/v1/stream/{next}/playback"),
            position_ms,
        )
    };
    let mut film = film();
    film.allow(Some(25_000_000));
    let asked = ask(&mut film, 0);
    assert_eq!(asked["limit"], 25_000_000);
    assert_eq!(asked.get("still_playing"), None);
    answer(&mut film, &original());
    load(&mut film, 0, 30, waits(1_000_000)).unwrap();

    let mut soon = film.next(60_000, next).unwrap();
    let asked = request(&mut soon, 0);
    assert_eq!(
        (&asked["connection"], &asked["limit"]),
        (&json!(8_000_000), &json!(25_000_000))
    );
    let mut later = film.next(3_600_000, next).unwrap();
    let asked = request(&mut later, 0);
    assert_eq!(
        (asked.get("connection"), &asked["limit"]),
        (None, &json!(25_000_000))
    );

    // Whoever chose a quality keeps it.
    assert!(film.choose_quality(FilmQuality::P720));
    assert!(!film.choose_quality(FilmQuality::P720));
    assert_eq!(ask(&mut film, 0)["quality"], "720p");
    answer(&mut film, &converted());
    assert_eq!(load(&mut film, 40, 60, waits(1_000)), None);
    let soon = film.next(120_000, next).unwrap();
    // Even if that did not open, and is tried again.
    let mut again = soon.next(700_000, next).unwrap();
    assert_eq!(request(&mut again, 0)["quality"], "720p");
    // Asked for again because it stopped, it has to start again.
    film.stopped("media3", FilmTrouble::Network, 0);
    assert_eq!(ask(&mut film, 0).get("still_playing"), None);
}

#[test]
fn another_network_gets_the_original_first() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    // Nothing was wrong with the last one.
    film.moved();
    assert_eq!(load(&mut film, 0, 9, plays), None);

    asks(&mut film, 10, 9, waits(1_000_000));
    answer(&mut film, &converted());
    film.moved();
    let (_, asked) = asks(&mut film, 20, 1, plays);
    assert_eq!(asked.get("connection"), None);
    answer(&mut film, &original());
    // This one has to prove too slow as well.
    let (_, asked) = asks(&mut film, 30, 9, waits(500_000));
    assert_eq!(asked["connection"], 4_000_000);
}

#[test]
fn the_original_is_tried_again_for_whoever_asks_for_it() {
    use FilmQuality::{Auto, Original};
    for before in [Auto, Original] {
        let mut film = film();
        ask(&mut film, 0);
        answer(&mut film, &original());
        film.choose_quality(before);
        assert!(!film.choose_quality(before));
        let fails = |film: &mut FilmPlayback, known: usize| {
            let trouble = FilmTrouble::Video;
            assert_eq!(film.stopped("media3", trouble, 0), NOW);
            let failed = ask(film, 0)["failed"].as_array().map(Vec::len);
            assert_eq!(failed, Some(known));
            answer(film, &converted());
        };
        fails(&mut film, 1);
        fails(&mut film, 2);
        // However often they ask. What failed of the converted ones still did.
        for _ in 0..TRIES {
            assert!(film.choose_quality(Original));
            let asked = ask(&mut film, 0);
            assert_eq!(asked["quality"], "original");
            assert_eq!(asked["failed"][0]["method"], "video_converted");
            assert_eq!(asked["failed"][1], json!(null));
            answer(&mut film, &original());
            assert!(!film.choose_quality(Original));
            assert!(film.insists());
            fails(&mut film, 2);
            assert!(!film.insists());
        }
    }
}

#[test]
fn a_quality_that_the_server_does_not_give_is_not_chosen() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    assert!(film.choose_quality(FilmQuality::P480));
    ask(&mut film, 0);
    // The original goes on, which is not what the viewer asked for.
    let nothing = FilmAnswer::NoAnswer { away: true };
    assert_eq!(film.unanswered(), nothing);
    assert_eq!(film.quality(), FilmQuality::Auto);

    // Nor is one that the app could not even ask for.
    assert!(film.choose_quality(FilmQuality::P480));
    film.kept();
    assert_eq!(film.quality(), FilmQuality::Auto);

    // A film that stopped gets it once the server is back.
    assert!(film.choose_quality(FilmQuality::P480));
    film.stopped("media3", FilmTrouble::Network, 0);
    ask(&mut film, 0);
    assert_eq!(film.unanswered(), nothing);
    assert_eq!(ask(&mut film, 0)["quality"], "480p");
}

#[test]
fn a_quality_that_the_server_cannot_make_now_can_be_chosen_again() {
    use FilmQuality::{Auto, Original, P720, P1080};
    let busy = Playback {
        note: Some("The server is busy with other films".into()),
        reasons: vec![Reason {
            kind: ReasonKind::ServerBusy,
            detail: None,
        }],
        ..original()
    };
    for (before, left) in [(Auto, Auto), (Original, Original), (P1080, Auto)] {
        let mut film = film();
        ask(&mut film, 0);
        answer(&mut film, &original());
        film.choose_quality(before);
        ask(&mut film, 0);
        answer(&mut film, &original());
        for _ in 0..2 {
            assert!(film.choose_quality(P720));
            assert_eq!(ask(&mut film, 0)["quality"], "720p");
            answer(&mut film, &busy);
            assert_eq!(film.quality(), left);
            assert_eq!(film.note(), busy.note);
        }
        // Another one was chosen before the answer came.
        assert!(film.choose_quality(P720));
        ask(&mut film, 0);
        assert!(film.choose_quality(P1080));
        answer(&mut film, &busy);
        assert_eq!(film.quality(), P1080);
    }
}

#[test]
fn what_was_chosen_at_home_does_not_hold_on_mobile_data() {
    use FilmQuality::{Auto, Original, P480, P720};
    for (chosen, left) in [(Original, Auto), (P720, Auto), (P480, P480)] {
        let mut film = film();
        ask(&mut film, 0);
        answer(&mut film, &original());
        assert!(film.choose_quality(chosen));
        ask(&mut film, 0);
        answer(&mut film, &converted());
        assert_eq!(load(&mut film, 0, 9, plays), None);
        film.allow(Some(1_500_000));
        asks(&mut film, 10, 1, plays);
        film.unanswered();
        let (_, asked) = asks(&mut film, 11, 5, plays);
        assert_eq!(asked["limit"], 1_500_000);
        assert_eq!(asked["quality"], json!(left));
        answer(&mut film, &converted());
        // Unless they choose it here.
        assert!(film.choose_quality(Original));
        assert_eq!(ask(&mut film, 0)["quality"], json!(Original));
        answer(&mut film, &original());
        film.allow(Some(1_500_000));
        assert_eq!(film.quality(), Original);
        assert_eq!(load(&mut film, 20, 60, plays), None);
    }
}

#[test]
fn a_film_ends_where_it_takes_more_than_the_viewer_allows() {
    let refuse = |film: &mut FilmPlayback| match film.answered(422, None, b"{}")
    {
        FilmAnswer::Unplayable { ends, .. } => ends,
        other => panic!("{other:?}"),
    };
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    film.allow(Some(4_000_000));
    asks(&mut film, 0, 1, plays);
    assert!(refuse(&mut film));
    assert_eq!(ask(&mut film, 0).get("still_playing"), None);
    // What plays by now is within the limit, or the viewer allows more.
    answer(&mut film, &converted());
    film.choose_quality(FilmQuality::P720);
    ask(&mut film, 0);
    assert!(!refuse(&mut film));
    assert_eq!(film.quality(), FilmQuality::Auto);
    film.allow(Some(10_000_000));
    asks(&mut film, 1, 1, plays);
    assert!(!refuse(&mut film));
    assert_eq!(load(&mut film, 2, 60, plays), None);
}

#[test]
fn a_connection_that_carries_what_the_viewer_allows_does_not_matter() {
    let mut film = film();
    ask(&mut film, 0);
    answer(&mut film, &original());
    asks(&mut film, 0, 30, waits(1_000_000));
    answer(&mut film, &converted());
    film.allow(Some(4_000_000));
    let (_, asked) = asks(&mut film, 4, 1, plays);
    assert_eq!(
        (asked.get("connection"), &asked["limit"]),
        (None, &json!(4_000_000))
    );
    answer(&mut film, &converted());
    // Nor is it measured with data that costs money.
    assert_eq!(load(&mut film, 5, 600, plays), None);
    film.allow(None);
    let (_, asked) = asks(&mut film, 605, 1, plays);
    assert_eq!(asked["connection"], 8_000_000);
    answer(&mut film, &converted());
    measures(&mut film, 606, 30, plays);
}
