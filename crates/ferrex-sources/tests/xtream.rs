//! A provider on this machine that answers as Dispatcharr and its like do.

use axum::{
    Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use bytes::Bytes;
use ferrex_sources::{
    Provider, SourceError,
    offer::{Section, SectionOf},
    provider::{Item, ItemKind, Opened, Part},
    xtream::{EVERYTHING, Login, Panel, Xtream},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const USER: &str = "ann";
const PASSWORD: &str = "open sesame";
const FILM: &[u8] = b"0123456789abcdefghij";

#[derive(Default)]
struct Provides {
    /// What it answers to an action.
    answers: HashMap<&'static str, String>,
    /// Paths and headers of requests for media.
    asked: Mutex<Vec<(String, HeaderMap)>>,
}

type Shared = Arc<Provides>;

async fn questions(
    State(state): State<Shared>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let word = |name: &str| query.get(name).map(String::as_str);
    if (word("username"), word("password")) != (Some(USER), Some(PASSWORD)) {
        let error = r#"{"error":"Unauthorized"}"#;
        return (StatusCode::UNAUTHORIZED, error).into_response();
    }
    let action = word("action").unwrap_or("sign-in");
    match state.answers.get(action) {
        Some(answer) => answer.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Sends a new client on with a session, as Dispatcharr does.
async fn film(
    State(state): State<Shared>,
    Path((user, password, file)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let path = format!("/movie/{user}/{password}/{file}");
    state.asked.lock().unwrap().push((path, headers.clone()));
    match file.as_str() {
        "1.mkv" if !query.contains_key("session_id") => {
            let to = "/movie/ann/open%20sesame/1.mkv?session_id=x";
            let to = [(header::LOCATION, to)];
            (StatusCode::MOVED_PERMANENTLY, to).into_response()
        }
        "1.mkv" => ranged(&headers),
        "2.mkv" => FILM.into_response(),
        "3.mkv" => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        "4.mkv" => {
            ([(header::CONTENT_TYPE, "text/html")], "Sorry").into_response()
        }
        // To the database next door.
        "5.mkv" => {
            let to = [(header::LOCATION, "http://127.0.0.1:5432/")];
            (StatusCode::FOUND, to).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn ranged(headers: &HeaderMap) -> Response {
    let range = headers.get(header::RANGE).unwrap().to_str().unwrap();
    let (from, to) = range["bytes=".len()..].split_once('-').unwrap();
    let from: usize = from.parse().unwrap();
    let to = to.parse().unwrap_or(FILM.len() - 1).min(FILM.len() - 1);
    let range = format!("bytes {from}-{to}/{}", FILM.len());
    let head = [
        (header::CONTENT_RANGE, range),
        (header::CONTENT_TYPE, "video/x-matroska".into()),
        (header::ETAG, "\"one\"".into()),
    ];
    (StatusCode::PARTIAL_CONTENT, head, &FILM[from..=to]).into_response()
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("http://{address}")
}

/// The provider, and what it was asked.
async fn provider(
    answers: &[(&'static str, &str)],
    password: &str,
) -> (Xtream, Shared) {
    let answers = answers
        .iter()
        .map(|(action, answer)| (*action, (*answer).into()));
    let state = Arc::new(Provides {
        answers: answers.collect(),
        ..Provides::default()
    });
    let router = Router::new()
        .route("/player_api.php", get(questions))
        .route("/movie/{user}/{password}/{file}", get(film))
        .with_state(state.clone());
    let login = Login::new(&serve(router).await, USER, password).unwrap();
    (Xtream::new(Panel::new(login).await.unwrap()), state)
}

fn section(key: &str, of: SectionOf) -> Section {
    Section {
        key: key.into(),
        of,
        name: String::new(),
    }
}

fn item(key: &str) -> Item {
    let container = Some("mkv".into());
    Item {
        key: key.into(),
        kind: ItemKind::Film,
        container,
        viewer: None,
    }
}

async fn all(opened: Opened) -> Vec<u8> {
    let parts: Vec<Bytes> = opened.body.try_collect().await.unwrap();
    parts.concat()
}

const ACTIVE: &str = r#"{"user_info":{"auth":1,"status":"Active",
    "exp_date":"4102444800","active_cons":"0","max_connections":"2"},
    "server_info":{}}"#;

#[tokio::test]
async fn a_catalogue_can_be_looked_through() {
    let (provider, _) = provider(
        &[
            ("sign-in", ACTIVE),
            ("get_vod_categories", r#"[{"category_id":"3","category_name":"Crime","parent_id":0}]"#),
            ("get_series_categories", r#"[{"category_id":4,"category_name":"Drama"}]"#),
            ("get_vod_streams", r#"[{"stream_id":1,"name":"Heat (1995)","tmdb_id":"949"},
                {"stream_id":2},"what",{"stream_id":3,"name":"Ronin (1998)"}]"#),
            ("get_series", r#"{"0":{"series_id":"9","name":"The Wire"}}"#),
            ("get_series_info", r#"{"episodes":{"1":[{"id":"91","episode_num":"1","title":"The Target"}]}}"#),
        ],
        PASSWORD,
    )
    .await;
    assert_eq!(provider.account().await.unwrap().streams, Some(2));
    let sections = provider.sections().await.unwrap();
    let names: Vec<_> = sections
        .iter()
        .map(|one| (one.of, one.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [(SectionOf::Films, "Crime"), (SectionOf::Series, "Drama")]
    );

    let films: Vec<_> =
        provider.list(&sections[0]).try_collect().await.unwrap();
    assert_eq!(films.len(), 1);
    let names: Vec<_> = films[0]
        .offers
        .iter()
        .map(|one| one.name.as_str())
        .collect();
    assert_eq!(names, ["Heat (1995)", "Ronin (1998)"]);
    assert_eq!(films[0].unreadable, 2);

    let series: Vec<_> =
        provider.list(&sections[1]).try_collect().await.unwrap();
    assert_eq!(series[0].offers[0].key, "9");
    let episodes = provider.episodes("9").await.unwrap();
    assert_eq!(episodes[0].name, "The Target");
}

#[tokio::test]
async fn a_refused_login_says_so_and_shows_nothing() {
    let (provider, _) =
        provider(&[("sign-in", ACTIVE)], "wrong-password").await;
    let error = provider.account().await.unwrap_err();
    assert_eq!(error, SourceError::SignIn);
    let list = provider.list(&section(EVERYTHING, SectionOf::Films));
    let list: Result<Vec<_>, _> = list.try_collect().await;
    let error = list.unwrap_err();
    assert_eq!(error, SourceError::SignIn);
    for shown in [format!("{error} {error:?}"), format!("{provider:?}")] {
        assert!(
            !shown.contains("wrong-password") && !shown.contains(USER),
            "{shown}"
        );
    }
}

#[tokio::test]
async fn an_account_that_ended_is_not_an_empty_catalogue() {
    // Such panels answer every question with the state of the account.
    let ended = r#"{"user_info":{"auth":1,"status":"Expired"}}"#;
    let (provider, _) =
        provider(&[("sign-in", ended), ("get_vod_streams", ended)], PASSWORD)
            .await;
    let list = provider.list(&section(EVERYTHING, SectionOf::Films));
    let list: Result<Vec<_>, _> = list.try_collect().await;
    assert_eq!(list.unwrap_err(), SourceError::Ended);
}

#[tokio::test]
async fn a_list_that_breaks_off_is_an_error() {
    let broken = r#"[{"stream_id":1,"name":"Heat"},{"stream_id":2,"na"#;
    let (provider, _) = provider(
        &[("sign-in", ACTIVE), ("get_vod_streams", broken)],
        PASSWORD,
    )
    .await;
    let list = provider.list(&section("3", SectionOf::Films));
    let list: Result<Vec<_>, _> = list.try_collect().await;
    assert_eq!(list.unwrap_err(), SourceError::Unexpected);
}

#[tokio::test]
async fn a_film_opens_anywhere_and_keeps_the_login_to_itself() {
    let (provider, state) = provider(&[], PASSWORD).await;
    let opened = provider
        .open(
            &item("1"),
            Part {
                from: 5,
                to: Some(9),
            },
        )
        .await
        .unwrap();
    assert!(opened.seekable);
    assert_eq!(
        (opened.from, opened.length, opened.total),
        (5, Some(5), Some(20))
    );
    assert_eq!(opened.tag.as_deref(), Some("\"one\""));
    assert_eq!(all(opened).await, &FILM[5..=9]);
    let asked = state.asked.lock().unwrap();
    assert_eq!(asked.len(), 2, "the session is another request");
    for (_, headers) in asked.iter() {
        assert!(!headers.contains_key(header::REFERER));
        assert!(!headers.contains_key(header::AUTHORIZATION));
    }
}

#[tokio::test]
async fn each_refusal_has_its_own_reason() {
    let (provider, _) = provider(&[], PASSWORD).await;
    let middle = Part { from: 5, to: None };
    for (key, part, reason) in [
        ("2", middle, SourceError::CannotSeek),
        ("3", Part::default(), SourceError::Busy),
        ("4", Part::default(), SourceError::Unexpected),
        ("5", Part::default(), SourceError::Forbidden),
        ("6", Part::default(), SourceError::Gone),
        ("../x", Part::default(), SourceError::Unexpected),
    ] {
        let error = provider.open(&item(key), part).await.unwrap_err();
        assert_eq!(error, reason, "{key}");
    }
    // One that cannot start in the middle still plays from the beginning.
    let opened = provider.open(&item("2"), Part::default()).await.unwrap();
    assert!(!opened.seekable);
    assert_eq!(all(opened).await, FILM);
}

#[tokio::test]
async fn nobody_there_is_noticed_at_once() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let login =
        Login::new(&format!("http://{address}"), USER, PASSWORD).unwrap();
    let provider = Xtream::new(Panel::new(login).await.unwrap());
    let began = Instant::now();
    assert_eq!(
        provider.account().await.unwrap_err(),
        SourceError::Unreachable
    );
    assert!(began.elapsed() < Duration::from_secs(5));
}

/// 50,000 titles arrive in small batches, long before the last one was sent.
#[tokio::test]
async fn a_large_catalogue_arrives_a_little_at_a_time() {
    const TITLES: usize = 50_000;
    let sent = Arc::new(Mutex::new(0));
    let counted = sent.clone();
    let list = move || {
        let counted = counted.clone();
        async move {
            let rows = (0..TITLES).map(move |number| {
                *counted.lock().unwrap() = number;
                let gap = if number == 0 { '[' } else { ',' };
                let end = if number == TITLES - 1 { "]" } else { "" };
                let plot = "A long story. ".repeat(20);
                let row = format!(r#"{gap}{{"stream_id":{number},"name":"Film {number} (1995)","plot":"{plot}"}}{end}"#);
                Ok::<_, std::io::Error>(row)
            });
            Body::from_stream(stream::iter(rows))
        }
    };
    let address =
        serve(Router::new().route("/player_api.php", get(list))).await;
    let login = Login::new(&address, USER, PASSWORD).unwrap();
    let provider = Xtream::new(Panel::new(login).await.unwrap());
    let mut list = provider.list(&section(EVERYTHING, SectionOf::Films));
    let first = list.next().await.unwrap().unwrap();
    assert!(first.offers.len() < 2_000);
    assert!(
        *sent.lock().unwrap() < TITLES - 1,
        "all of it was sent at once"
    );
    let mut titles = first.offers.len();
    while let Some(batch) = list.next().await {
        titles += batch.unwrap().offers.len();
    }
    assert_eq!(titles, TITLES);
}

#[tokio::test]
async fn a_poster_leads_nowhere_else_in_the_house() {
    let posters = async |Path(name): Path<String>| match name.as_str() {
        "1.jpg" => FILM.into_response(),
        "2.jpg" => {
            // To the database next door.
            let to = [(header::LOCATION, "http://127.0.0.1:5432/")];
            (StatusCode::FOUND, to).into_response()
        }
        _ => vec![0_u8; 5 << 20].into_response(),
    };
    let router = Router::new().route("/posters/{name}", get(posters));
    let address = serve(router).await;
    let login = Login::new(&address, USER, PASSWORD).unwrap();
    let provider = Xtream::new(Panel::new(login).await.unwrap());
    let poster = provider.picture(&format!("{address}/posters/1.jpg")).await;
    assert_eq!(poster.unwrap(), FILM);
    for (at, reason) in [
        (format!("{address}/posters/2.jpg"), SourceError::Forbidden),
        (format!("{address}/large.jpg"), SourceError::Gone),
        (format!("{address}/posters/3.jpg"), SourceError::Unexpected),
        ("http://127.0.0.1:5432/1.jpg".into(), SourceError::Forbidden),
        ("file:///etc/passwd".into(), SourceError::Forbidden),
        ("1.jpg".into(), SourceError::Unexpected),
    ] {
        let error = provider.picture(&at).await.unwrap_err();
        assert_eq!(error, reason, "{at}");
    }
}
