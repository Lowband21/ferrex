//! What comes of a film in trouble, with a server that says what it is told.
use super::*;
use ferrex_client_core::feature::FeatureMethod;
use ferrex_player_api::testing::TestApiService;
use serde_json::{Value, json};

pub(crate) const FILM: &str = "00000000-0000-0000-0000-000000000051";
/// The files of two others who share the same title.
pub(crate) const OLIVE: &str = "00000000-0000-0000-0000-0000000000a2";
pub(crate) const BOB: &str = "00000000-0000-0000-0000-0000000000a3";
const HERE: Duration = Duration::from_secs(600);

/// Held by every test that depends on the size this computer can play. One
/// that fails keeps it, since nothing is dropped then.
pub(crate) fn size() -> tokio::sync::MutexGuard<'static, ()> {
    static SIZE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    for _ in 0..600 {
        if let Ok(guard) = SIZE.try_lock() {
            return guard;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("another test has failed")
}

/// The answer that mpv is to play the original, or the stream of this name.
/// The film has three soundtracks.
pub(crate) fn plays(stream: Option<&str>, subtitles: Value) -> FilmReply {
    draws(stream, subtitles, Value::Null)
}

/// The same with these subtitles in the picture.
pub(crate) fn draws(
    stream: Option<&str>,
    subtitles: Value,
    drawn: Value,
) -> FilmReply {
    let sounds = [(5, "Commentary"), (1, "en"), (2, "es")];
    let mut answer = json!({
        "session": Uuid::from_u128(7),
        "player": "mpv",
        "method": "original",
        "source": {"audio": [{"index": 1}, {"index": 2}, {"index": 5}]},
        "subtitles": subtitles,
        "subtitle": drawn,
        "qualities": ["original"],
    });
    if let Some(stream) = stream {
        let part = format!("?transcode_session={stream}&asset=main.m3u8");
        let sound = |(track, name)| {
            json!({
                "track": track, "name": name, "codec": "aac", "channels": 2,
                "original": false,
            })
        };
        answer["method"] = json!("video_converted");
        answer["stream"] = json!(part);
        answer["audio"] = sounds.map(sound).into();
    }
    replies(200, &json!({"status": "success", "data": answer}))
}

/// The same with bits per second: those of the film, and those of what plays.
pub(crate) fn weighs(
    stream: Option<&str>,
    film: u64,
    playing: u64,
) -> FilmReply {
    let mut reply = plays(stream, json!([]));
    let mut body = serde_json::from_slice::<Value>(&reply.body).unwrap();
    body["data"]["source"] = json!({
        "container": "matroska",
        "bit_rate": film,
        "video": [],
    });
    body["data"]["video"] = json!({
        "codec": "h264",
        "width": 1920,
        "height": 1080,
        "original": stream.is_none(),
        "hdr": false,
        "bit_rate": playing,
    });
    reply.body = body.to_string().into_bytes();
    reply
}

pub(crate) fn refuses(sentence: &str) -> FilmReply {
    replies(422, &json!({"status": "error", "error": sentence}))
}

/// An answer that also names all sources of the title. This file plays, if any.
pub(crate) fn among(plays: Option<&str>, mut reply: FilmReply) -> FilmReply {
    let source = |file, name: &str, cut: &str, about: &str| {
        json!({
            "file": file, "name": name, "cut": cut, "about": about,
            "plays": plays == Some(file),
        })
    };
    let mut body = serde_json::from_slice::<Value>(&reply.body).unwrap();
    body["data"]["sources"] = json!([
        source(FILM, "This server", "1 h 57 min", "1080p · HEVC"),
        source(OLIVE, "Aunt Olive", "1 h 57 min", "4K HDR · HEVC · 62 Mb/s"),
        source(BOB, "Uncle Bob", "Director's cut, 2 h 11 min", ""),
    ]);
    reply.body = body.to_string().into_bytes();
    reply
}

/// The same with one more field.
pub(crate) fn with(mut reply: FilmReply, name: &str, it: Value) -> FilmReply {
    let mut body = serde_json::from_slice::<Value>(&reply.body).unwrap();
    body["data"][name] = it;
    reply.body = body.to_string().into_bytes();
    reply
}

/// Nothing plays unless the viewer agrees to this file.
pub(crate) fn offers(file: &str, sentence: &str) -> FilmReply {
    with(among(None, refuses(sentence)), "offer", json!(file))
}

pub(crate) fn replies(status: u16, body: &Value) -> FilmReply {
    FilmReply {
        status,
        body: body.to_string().into_bytes(),
        ..FilmReply::default()
    }
}

pub(crate) fn says(status: u16, media_error: Option<&str>) -> FilmReply {
    FilmReply {
        status,
        media_error: media_error.map(str::to_owned),
        ..FilmReply::default()
    }
}

/// From another server each time, though all have the same address: what a film
/// shows and what the viewer chooses holds for the next one from its server.
pub(crate) async fn opened(
    api: &TestApiService,
    answer: FilmReply,
) -> Result<PlaybackSource, Refusal> {
    static SERVERS: AtomicUsize = AtomicUsize::new(0);
    let server = SERVERS.fetch_add(1, Ordering::Relaxed);
    let server = format!("https://ferrex.example/{server}/..");
    opened_from(&server, api, answer).await
}

pub(crate) async fn opened_from(
    server: &str,
    api: &TestApiService,
    answer: FilmReply,
) -> Result<PlaybackSource, Refusal> {
    api.set_playback_ticket("ticket");
    api.answer_film_requests([answer]);
    let film = Uuid::parse_str(FILM).unwrap();
    let languages = FilmLanguages::default();
    let api = Arc::new(api.clone());
    open(api, server, film, HERE, languages, None, false).await
}

fn api() -> TestApiService {
    TestApiService::new("https://ferrex.example")
}

fn address(part: &str) -> String {
    format!("https://ferrex.example/api/v1/stream/{FILM}{part}")
}

fn stream(name: &str) -> String {
    address(&format!("?transcode_session={name}&asset=main.m3u8"))
}

/// What the server was asked last.
fn asked(api: &TestApiService) -> Value {
    let request = api.film_requests().pop().unwrap();
    assert_eq!(request.method, FeatureMethod::Post);
    serde_json::from_slice(&request.body.unwrap()).unwrap()
}

pub(crate) async fn settled(source: &PlaybackSource, doubt: Doubt) -> Verdict {
    settled_at(source, doubt, HERE).await
}

async fn settled_at(
    source: &PlaybackSource,
    doubt: Doubt,
    position: Duration,
) -> Verdict {
    let (wake, woken) = mpsc::sync_channel(1);
    let film = source.film().unwrap();
    let languages = FilmLanguages::default();
    let mut settling =
        film.settle(source.clone(), doubt, position, languages, wake);
    loop {
        if let Some(verdict) = settling.verdict() {
            woken.try_recv().expect("mpv's owner is woken");
            return verdict;
        }
        sleep(Duration::from_millis(10)).await;
    }
}

fn next(verdict: Verdict) -> PlaybackSource {
    match verdict {
        Verdict::Play(source) => *source,
        verdict => panic!("{verdict:?}"),
    }
}

#[tokio::test]
async fn a_film_opens_in_the_form_the_server_names() {
    let _size = size();
    let api = api();
    let files = json!([{
        "choice": {"file": "film.de.srt"},
        "delivery": {
            "from": "file",
            "address": "?subtitle=film.de.srt&format=srt",
            "format": "srt",
        },
    }]);
    let source = opened(&api, plays(Some("a"), files)).await.unwrap();
    assert_eq!(source.uri().as_str(), stream("a"));
    assert_eq!(
        source.headers()[0].value.expose_secret(),
        "Bearer ticket",
        "the ticket is for every part of the film"
    );
    let film = source.film().unwrap();
    let FilmSubtitleSource::File { address: part, .. } =
        &film.start().subtitles[0].source
    else {
        panic!("{:?}", film.start())
    };
    let file = address("?subtitle=film.de.srt&format=srt");
    assert_eq!(film.address(part).unwrap().as_str(), file);

    let asked = asked(&api);
    assert_eq!(asked["position"], 600.0);
    let player = &asked["device"]["players"][0];
    assert_eq!(player["name"], "mpv");
    for all in ["containers", "subtitles"] {
        assert_eq!(
            player[all].as_array().unwrap().contains(&json!("*")),
            !cfg!(ferrex_webos)
        );
    }

    let sentence = "This device cannot play this video";
    let error = opened(&api, refuses(sentence)).await.unwrap_err();
    assert_eq!(error, Refusal::from(sentence));
    // A server that does not know the question still has the original.
    let source = opened(&api, says(404, None)).await.unwrap();
    assert_eq!(source.uri().as_str(), address(""));
}

#[tokio::test]
async fn a_scene_keeps_the_original_ticket_and_isolates_the_parent_session() {
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    let session = source.original_session().unwrap();
    assert!(source.scene_source(Uuid::new_v4(), 1_800, 3_200).is_none());
    assert!(source.scene_source(session, 3_200, 3_200).is_none());
    let clip = source.scene_source(session, 1_800, 3_200).unwrap();
    assert_eq!(clip.uri(), source.uri());
    assert_eq!(clip.headers(), source.headers());
    assert_eq!(clip.video_interval, Some((1_800, 1_400)));
    assert_eq!(clip.title(), Some("Extra scene"));
    assert!(
        clip.original_session().is_none() && clip.episode_sequence().is_none()
    );
    assert!(clip.scene_source(session, 200, 500).is_none());
    assert!(source.video_interval.is_none());
    assert_eq!(source.original_session(), Some(session));

    let converted =
        opened(&api, plays(Some("other"), json!([]))).await.unwrap();
    assert!(converted.original_session().is_none());
    assert!(converted.scene_source(session, 1_800, 3_200).is_none());
    let legacy = opened(&api, says(404, None)).await.unwrap();
    assert!(legacy.original_session().is_none());
    assert!(legacy.scene_source(session, 1_800, 3_200).is_none());
}

#[tokio::test]
async fn the_server_hears_when_nobody_plays_the_film_any_more() {
    let api = api();
    let source = opened(&api, plays(Some("a"), json!([]))).await.unwrap();
    api.show_film([Some(says(410, Some("playback-ended")))]);
    api.answer_film_requests([plays(Some("b"), json!([]))]);
    let again = next(settled(&source, Doubt::Short).await);
    drop(source);
    tokio::task::yield_now().await;
    assert_eq!(api.film_requests().len(), 2, "it goes on");
    drop(again);
    tokio::task::yield_now().await;
    let last = api.film_requests().pop().unwrap();
    assert_eq!(last.method, FeatureMethod::Delete);
}

#[tokio::test(start_paused = true)]
async fn an_early_end_is_one_unless_the_server_had_a_part_in_it() {
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    // The server is away, and comes back.
    api.show_film([None]);
    api.answer_film_requests([plays(None, json!([]))]);
    let source = next(settled(&source, Doubt::Short).await);
    assert_eq!(source.uri().as_str(), address(""));
    assert_eq!(asked(&api).get("failed"), None);
    // What files say about their length is wrong at times. It is over where
    // it ends once more.
    api.show_film([Some(says(206, None)), Some(says(206, None))]);
    api.answer_film_requests([plays(None, json!([]))]);
    let source = next(settled(&source, Doubt::Short).await);
    assert_eq!(settled(&source, Doubt::Short).await, Verdict::Stands);
    assert_eq!(api.film_requests().len(), 3);

    let source = opened(&api, plays(Some("a"), json!([]))).await.unwrap();
    api.show_film([Some(says(410, Some("playback-ended")))]);
    api.answer_film_requests([plays(Some("b"), json!([]))]);
    let source = next(settled(&source, Doubt::Short).await);
    assert_eq!(source.uri().as_str(), stream("b"));
    // Its parts were missing for some other reason. Once that is ruled out,
    // the film has no more to show.
    api.show_film([Some(says(200, None)), Some(says(200, None))]);
    api.answer_film_requests([plays(Some("c"), json!([]))]);
    let source = next(settled(&source, Doubt::Short).await);
    assert_eq!(source.uri().as_str(), stream("c"));
    assert_eq!(settled(&source, Doubt::Short).await, Verdict::Stands);
}

#[tokio::test(start_paused = true)]
async fn what_mpv_gives_up_on_comes_in_another_form() {
    let _size = size();
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    api.show_film([Some(says(206, None))]);
    api.answer_film_requests([plays(Some("a"), json!([]))]);
    let source = next(settled(&source, Doubt::Failed).await);
    assert_eq!(source.uri().as_str(), stream("a"));
    let failed = json!([{"player": "mpv", "method": "original"}]);
    assert_eq!(asked(&api)["failed"], failed);

    let sentence = "This device cannot play this video";
    api.show_film([Some(says(200, None))]);
    api.answer_film_requests([refuses(sentence)]);
    let verdict = settled(&source, Doubt::Failed).await;
    assert_eq!(verdict, Verdict::GiveUp(Some(sentence.into())));

    // An earlier server has only the original.
    let source = opened(&api, says(404, None)).await.unwrap();
    api.show_film([Some(says(206, None))]);
    api.answer_film_requests([says(404, None)]);
    let verdict = settled(&source, Doubt::Failed).await;
    assert_eq!(verdict, Verdict::GiveUp(None));
}

#[tokio::test(start_paused = true)]
async fn a_wait_goes_on_until_the_server_is_back() {
    let api = api();
    let source = opened(&api, plays(Some("a"), json!([]))).await.unwrap();
    api.show_film([Some(says(200, None))]);
    assert_eq!(settled(&source, Doubt::Waiting).await, Verdict::Stands);
    assert_eq!(api.film_requests().len(), 1, "the server only is slow");

    let back = tokio::spawn({
        let api = api.clone();
        async move {
            sleep(Duration::from_secs(20)).await;
            api.answer_film_requests([plays(Some("b"), json!([]))]);
        }
    });
    let since = tokio::time::Instant::now();
    let source = next(settled(&source, Doubt::Waiting).await);
    assert_eq!(source.uri().as_str(), stream("b"));
    back.await.unwrap();
    assert!(since.elapsed() < Duration::from_secs(40));

    // Then it stays away.
    let elsewhere = Duration::from_secs(5000);
    let verdict = settled_at(&source, Doubt::Stuck, elsewhere).await;
    assert_eq!(verdict, Verdict::GiveUp(None));
}

#[tokio::test(start_paused = true)]
async fn playback_stays_as_it_is_when_nothing_is_better() {
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    let silent = || Doubt::Missing(FilmTrouble::Audio);
    assert_eq!(settled(&source, silent()).await, Verdict::GiveUp(None));
    api.answer_film_requests([plays(None, json!([]))]);
    assert_eq!(settled(&source, silent()).await, Verdict::Stands);

    source
        .film()
        .unwrap()
        .choose(Some(FilmSubtitleChoice::Track(3)));
    let verdict = settled(&source, Doubt::Subtitles).await;
    assert_eq!(verdict, Verdict::GiveUp(None));
    api.answer_film_requests([plays(None, json!([]))]);
    let verdict = settled(&source, Doubt::Subtitles).await;
    assert_eq!(verdict, Verdict::Stands);
    api.answer_film_requests([plays(Some("a"), json!([]))]);
    next(settled(&source, Doubt::Subtitles).await);
    assert_eq!(asked(&api)["subtitle"], json!({"track": 3}));
}

#[tokio::test(start_paused = true)]
async fn a_film_waits_for_a_server_that_restarts() {
    let lost = || RepositoryError::Unanswered("connection refused".into());
    let says = |status| RepositoryError::HttpStatus {
        status,
        detail: String::new(),
    };
    let api = api();
    let begun = tokio::time::Instant::now();
    api.lose_playback_tickets([lost(), lost(), says(502), says(503)]);
    let source = opened(&api, plays(Some("a"), json!([]))).await.unwrap();
    // The server says how to play it once it is back.
    assert_eq!(source.uri().as_str(), stream("a"));
    assert_eq!(begun.elapsed().as_secs(), 1 + 2 + 4 + 5);

    // It decides about these, so nobody waits.
    for error in [says(401), says(403), says(404), says(501)] {
        let begun = tokio::time::Instant::now();
        let expired =
            matches!(&error, RepositoryError::HttpStatus { status: 401, .. });
        api.lose_playback_tickets([error]);
        let refusal = opened(&api, plays(None, json!([]))).await.unwrap_err();
        assert_eq!(begun.elapsed(), Duration::ZERO);
        assert_eq!(refusal.message == EXPIRED, expired);
    }

    // It does not come back.
    let begun = tokio::time::Instant::now();
    api.lose_playback_tickets(std::iter::repeat_with(lost).take(100));
    let refusal = opened(&api, plays(None, json!([]))).await.unwrap_err();
    assert!(refusal.message.contains("Check your connection"));
    let waited = begun.elapsed();
    assert!(waited >= PATIENCE && waited < PATIENCE * 2, "{waited:?}");
}

#[tokio::test(start_paused = true)]
async fn what_mpv_is_not_admitted_to_does_not_play() {
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    let film = source.film().unwrap();
    assert!(film.choose_quality(FilmQuality::P480));
    api.set_playback_ticket_error("The server is busy");
    api.answer_film_requests([plays(Some("a"), json!([]))]);
    let verdict = settled(&source, Doubt::Quality).await;
    assert_eq!(verdict, Verdict::GiveUp(None));
    let playback = lock(&film.film.playback).clone();
    assert_eq!(playback.plays().unwrap().stream, None);
    assert_eq!(playback.quality(), FilmQuality::Auto);
}

#[tokio::test(start_paused = true)]
async fn a_title_goes_on_from_the_source_that_the_viewer_picks() {
    let api = api();
    let first = among(Some(FILM), plays(None, json!([])));
    let source = opened(&api, first).await.unwrap();
    let film = source.film().unwrap();
    let marks = |film: &OpenFilm| {
        let sources = film.sources().into_iter();
        sources.map(|one| one.plays).collect::<Vec<_>>()
    };
    assert_eq!(marks(film), [true, false, false]);
    assert!(film.plays(FILM) && film.plays_own_file());

    // mpv gets it anew, though the original has the same address.
    assert!(film.pick(OLIVE));
    api.answer_film_requests([among(Some(OLIVE), plays(None, json!([])))]);
    let olive = next(settled(&source, Doubt::Source(OLIVE.into())).await);
    let sent = asked(&api);
    assert_eq!(sent["pick"], OLIVE);
    assert_eq!(sent["position"], 600.0);
    assert_eq!(sent["still_playing"], true);
    assert_eq!(olive.uri(), source.uri());
    assert_eq!(olive.starts_at(), None, "the same place in the same cut");
    let film = olive.film().unwrap();
    assert_eq!(marks(film), [false, true, false]);
    assert!(film.goes_on_as(source.film().unwrap()));
    assert!(!film.has_file_of(source.film().unwrap()));
    assert!(!film.plays_own_file());

    // The other cut has places of its own.
    assert!(film.pick(BOB));
    let bob = among(Some(BOB), plays(Some("a"), json!([])));
    api.answer_film_requests([with(bob, "starts_at", json!(12.5))]);
    let bob = next(settled(&olive, Doubt::Source(BOB.into())).await);
    assert_eq!(bob.starts_at(), Some(Duration::from_millis(12_500)));
    assert_eq!(bob.uri().as_str(), stream("a"));

    // One that stops takes another along, without anybody picking it.
    api.show_film([Some(says(503, Some("internal")))]);
    api.answer_film_requests([among(Some(FILM), plays(None, json!([])))]);
    let back = next(settled(&bob, Doubt::Failed).await);
    assert_eq!(asked(&api).get("pick"), None);
    assert!(back.film().unwrap().plays_own_file());

    // A single file is nothing to choose from.
    let alone = opened(&api, plays(None, json!([]))).await.unwrap();
    assert!(alone.film().unwrap().sources().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_pick_that_comes_to_nothing_leaves_the_film_as_it_is() {
    let api = api();
    let first = among(Some(FILM), plays(None, json!([])));
    let source = opened(&api, first.clone()).await.unwrap();
    let film = source.film().unwrap();
    let picks = async |file: &str, answer: Option<FilmReply>| {
        assert!(film.pick(file));
        api.answer_film_requests(answer);
        settled(&source, Doubt::Source(file.into())).await
    };
    // Nobody answers. Or the server does, only not with that file.
    assert_eq!(picks(OLIVE, None).await, Verdict::GiveUp(None));
    let same = first.clone();
    assert_eq!(picks(OLIVE, Some(same)).await, Verdict::GiveUp(None));
    let sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has \
                    another cut (2 h 11 min).";
    let refused = offers(BOB, sentence);
    let verdict = picks(OLIVE, Some(refused)).await;
    assert_eq!(verdict, Verdict::GiveUp(Some(sentence.into())));
    assert_eq!(film.offer(), None, "the film goes on");
    assert!(film.sources()[0].plays);
    // Going back to what plays is a pick as well, and that one comes.
    assert_eq!(picks(FILM, Some(first)).await, Verdict::Stands);
}

#[tokio::test(start_paused = true)]
async fn a_film_that_does_not_play_can_come_from_somebody_else() {
    let api = api();
    let server = "https://offers.example/";
    let sentence = "The file on this server is not there. Aunt Olive has it \
                    in 4K HDR.";
    let refused = opened_from(server, &api, offers(OLIVE, sentence)).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.message, sentence);
    let offer = refused.offer.unwrap();
    assert_eq!(offer.label(), "Play from Aunt Olive");
    let own = Offer {
        file: FILM.into(),
        name: "This server".into(),
    };
    assert_eq!(own.label(), "Play from this server");

    // The viewer agrees, and it opens where it was to begin.
    api.answer_film_requests([among(Some(OLIVE), plays(None, json!([])))]);
    let file = Uuid::parse_str(FILM).unwrap();
    let service = Arc::new(api.clone());
    let languages = FilmLanguages::default();
    let pick = Some(offer.file.as_str());
    let source = open(service, server, file, HERE, languages, pick, false);
    let source = source.await.unwrap();
    assert_eq!(asked(&api)["pick"], OLIVE);
    assert_eq!(asked(&api)["position"], 600.0);

    // Later nothing comes from there any more either.
    api.show_film([Some(says(503, Some("internal")))]);
    api.answer_film_requests([offers(BOB, sentence)]);
    let verdict = settled(&source, Doubt::Failed).await;
    assert_eq!(verdict, Verdict::GiveUp(Some(sentence.into())));
    let offer = source.film().unwrap().offer().unwrap();
    assert_eq!(offer.file, BOB);
    assert_eq!(offer.name, "Uncle Bob");

    // Sources alone are no offer.
    let refused = among(None, refuses(sentence));
    let refused = opened(&api, refused).await.unwrap_err();
    assert_eq!(refused.offer, None);
}

#[tokio::test(start_paused = true)]
async fn the_server_is_not_called_silent_when_it_says_what_is_wrong() {
    let api = api();
    let source = opened(&api, plays(Some("a"), json!([]))).await.unwrap();
    let gives_up = |verdict| match verdict {
        Verdict::GiveUp(said) => said,
        verdict => panic!("{verdict:?}"),
    };
    for (status, error, about) in [
        (503, "library-offline", "offline"),
        (404, "file-missing", "missing"),
        (403, "file-inaccessible", "cannot access"),
    ] {
        api.show_film([Some(says(status, Some(error)))]);
        let said = gives_up(settled(&source, Doubt::Waiting).await).unwrap();
        assert!(said.contains(about), "{said}");
    }

    api.set_playback_ticket_error("Unauthorized. Please login again");
    api.show_film([None]);
    let said = gives_up(settled(&source, Doubt::Waiting).await);
    assert_eq!(said.as_deref(), Some(EXPIRED));
}

#[tokio::test(start_paused = true)]
async fn a_slow_connection_gets_less_of_the_film_until_it_recovers() {
    let api = api();
    let server = "https://slow.example/";
    let (film, less) = (12_000_000, 2_500_000);
    let opened = |answer| opened_from(server, &api, answer);
    let source = opened(weighs(None, film, film)).await.unwrap();
    let start = Instant::now();
    let loads = |source: &PlaybackSource, second: u64, loading| {
        let now = start + Duration::from_secs(second);
        source.film().unwrap().loads(now, loading)
    };
    // Four million bits a second come in while it waits.
    let waits = |second: u64| FilmLoading {
        waiting: true,
        position_ms: 600_000,
        loaded_ms: Some(600_000),
        received: Some(second * 500_000),
        pace: None,
    };
    let said = (0..5).filter_map(|second| {
        loads(&source, second, waits(second)).map(|doubt| (second, doubt))
    });
    assert_eq!(said.collect::<Vec<_>>(), [(4, Doubt::Connection)]);
    api.answer_film_requests([weighs(Some("a"), film, less)]);
    let source = next(settled(&source, Doubt::Connection).await);
    assert_eq!(source.uri().path(), format!("/api/v1/stream/{FILM}"));
    assert_eq!(asked(&api)["connection"], 4_000_000);
    assert_eq!(asked(&api)["still_playing"], true);

    // The next film begins with what the last one learned.
    let source = opened(weighs(Some("b"), film, less)).await.unwrap();
    assert_eq!(asked(&api)["connection"], 4_000_000);

    let plays = FilmLoading {
        waiting: false,
        position_ms: 610_000,
        loaded_ms: Some(640_000),
        received: Some(0),
        pace: None,
    };
    let mut seconds = 5..1000;
    let mut measure = || {
        let doubt = seconds.find_map(|second| loads(&source, second, plays));
        assert!(matches!(doubt, Some(Doubt::Unmeasured { .. })), "{doubt:?}");
        doubt.unwrap()
    };
    // It is still too slow, or gone.
    api.carry_film(1_000_000, 2_000);
    let count = api.film_requests().len();
    for _ in 0..2 {
        let verdict = settled(&source, measure()).await;
        assert_eq!(verdict, Verdict::Stands);
    }
    assert_eq!(api.film_requests().len(), count);
    // What it carries now is no reason for anything else.
    api.carry_film(7_000_000, 500);
    api.answer_film_requests([weighs(Some("b"), film, less)]);
    let verdict = settled(&source, measure()).await;
    assert_eq!(verdict, Verdict::Stands, "that plays already");
    assert_eq!(asked(&api).get("connection"), None);
}

#[tokio::test(start_paused = true)]
async fn a_slow_computer_gets_a_smaller_picture_once() {
    let _size = size();
    let width = |api: &TestApiService| {
        let video = &asked(api)["device"]["players"][0]["video"][0];
        video["max_width"].as_u64().unwrap()
    };
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    assert_eq!(
        width(&api),
        u64::from(report(SIZES[0]).players[0].video[0].max_width)
    );
    api.answer_film_requests([plays(Some("a"), json!([]))]);
    let source = next(settled(&source, Doubt::Slow(3840, 2160)).await);
    assert_eq!(width(&api), 1920);

    // The server has made it no smaller, and would not do so next time.
    let asked = api.film_requests().len();
    let verdict = settled(&source, Doubt::Slow(3840, 2160)).await;
    assert_eq!(verdict, Verdict::Stands);
    assert_eq!(api.film_requests().len(), asked);

    // The next film starts from there, unless that is not to be had.
    api.answer_film_requests([refuses("There is no converter")]);
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    assert_eq!(
        width(&api),
        u64::from(report(SIZES[0]).players[0].video[0].max_width)
    );
    let verdict = settled(&source, Doubt::Slow(640, 480)).await;
    assert_eq!(verdict, Verdict::Stands, "there is no smaller one");
    LARGEST.store(0, Ordering::Relaxed);
}
