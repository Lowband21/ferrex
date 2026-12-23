//! What comes of a film in trouble, with a server that says what it is told.
use super::*;
use ferrex_client_core::feature::FeatureMethod;
use ferrex_player_api::testing::TestApiService;
use serde_json::{Value, json};

const FILM: &str = "00000000-0000-0000-0000-000000000051";
const HERE: Duration = Duration::from_secs(600);

/// Held by every test that depends on the size this computer can play.
pub(crate) static SIZE: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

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

pub(crate) fn refuses(sentence: &str) -> FilmReply {
    replies(422, &json!({"status": "error", "error": sentence}))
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

pub(crate) async fn opened(
    api: &TestApiService,
    answer: FilmReply,
) -> Result<PlaybackSource, String> {
    api.set_playback_ticket("ticket");
    api.answer_film_requests([answer]);
    let film = Uuid::parse_str(FILM).unwrap();
    let languages = FilmLanguages::default();
    let server = "https://ferrex.example/";
    open(Arc::new(api.clone()), server, film, HERE, languages).await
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

async fn settled(source: &PlaybackSource, doubt: Doubt) -> Verdict {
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
    let _size = SIZE.lock().await;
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
        assert!(player[all].as_array().unwrap().contains(&json!("*")));
    }

    let sentence = "This device cannot play this video";
    let error = opened(&api, refuses(sentence)).await.unwrap_err();
    assert_eq!(error, sentence);
    // A server that does not know the question still has the original.
    let source = opened(&api, says(404, None)).await.unwrap();
    assert_eq!(source.uri().as_str(), address(""));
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
    let _size = SIZE.lock().await;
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
async fn a_slow_computer_gets_a_smaller_picture_once() {
    let _size = SIZE.lock().await;
    let width = |api: &TestApiService| {
        let video = &asked(api)["device"]["players"][0]["video"][0];
        video["max_width"].as_u64().unwrap()
    };
    let api = api();
    let source = opened(&api, plays(None, json!([]))).await.unwrap();
    assert_eq!(width(&api), 8192);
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
    assert_eq!(width(&api), 8192);
    let verdict = settled(&source, Doubt::Slow(640, 480)).await;
    assert_eq!(verdict, Verdict::Stands, "there is no smaller one");
    LARGEST.store(0, Ordering::Relaxed);
}
