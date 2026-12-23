//! What an app is told to play, and when it asks again.
use super::*;
use crate::wire_contract::roots::playback::{MEDIA, converted, original};
use serde_json::{Value, json};

const NOW: FilmRecovery = FilmRecovery::Ask { after_seconds: 0 };

fn film() -> FilmPlayback {
    FilmPlayback::new(&MEDIA.to_string()).unwrap()
}

/// Asks how to play from `position_ms` on, and returns what the server reads.
fn ask(film: &mut FilmPlayback, position_ms: u64) -> Value {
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
    assert_eq!(request.path, format!("/api/v1/stream/{MEDIA}/playback"));
    serde_json::from_slice(&request.body.unwrap()).unwrap()
}

fn answer(film: &mut FilmPlayback, playback: &Playback) -> FilmStart {
    let body = serde_json::to_vec(&ApiResponse::success(playback)).unwrap();
    match film.answered(200, None, &body) {
        FilmAnswer::Play { start } => start,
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
        let start = FilmStart::default();
        let original = FilmAnswer::Play { start };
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
    assert_eq!(film.unanswered(), FilmAnswer::Play { start });
    // A film that is being converted needs the server.
    ask(&mut film, 60_000);
    answer(&mut film, &converted());
    ask(&mut film, 90_000);
    assert_eq!(film.unanswered(), FilmAnswer::NoAnswer { away: true });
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
    let answer = film.answered(422, None, body.to_string().as_bytes());
    let message = sentence.to_owned();
    assert_eq!(answer, FilmAnswer::Unplayable { message });
    assert!(matches!(
        film.answered(422, None, b"<html>"),
        FilmAnswer::Unplayable { message } if !message.is_empty()
    ));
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
        let (.., start) = read_one(&playback).unwrap();
        assert_eq!(start.subtitles.len(), 2, "{address}");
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
    let FilmAnswer::Play { start } = answer else {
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
    // A server that is away or stumbles comes back, whatever plays.
    answer(&mut film, &original());
    for (after_seconds, trouble) in [
        (0, FilmTrouble::Network),
        (2, FilmTrouble::Network),
        (5, refused(500, Some("internal"))),
        (10, refused(502, None)),
        (15, refused(500, None)),
        (15, refused(429, None)),
    ] {
        let recovery = film.stopped("media3", trouble, 9_000_000);
        assert_eq!(recovery, FilmRecovery::Ask { after_seconds });
    }
    // None of it says anything about the player.
    assert_eq!(ask(&mut film, 0).get("failed"), None);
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
    assert_eq!(tracks(start), [(1, None, false), (2, None, false)]);
    film.choose_soundtrack(Some(2));
    assert_eq!(ask(&mut film, 0)["audio"], 2);
    let FilmAnswer::Play { start } = film.unanswered() else {
        panic!()
    };
    assert_eq!(tracks(start), [(1, None, false), (2, None, true)]);

    let mut stream = converted();
    let mut german = stream.audio[0].clone();
    (german.track, german.name) = (2, "German".into());
    stream.audio.insert(0, german);
    let start = answer(&mut film, &stream);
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
