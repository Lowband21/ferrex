//! A provider on this machine that speaks the protocol of Xtream Codes, in
//! the dialect of Dispatcharr.
#![allow(dead_code, reason = "each test uses a part of it")]

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::stream;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

pub const USER: &str = "ann-at-home";
pub const PASSWORD: &str = "open-sesame";

#[derive(Default)]
struct Inside {
    films: Vec<Value>,
    series: Vec<Value>,
    /// Episodes by the key of their series: key, season and number.
    episodes: HashMap<String, Vec<(u32, u16, u16)>>,
    /// Questions by their action, in order.
    asked: Vec<String>,
    /// It answers nobody.
    down: bool,
    /// The password, if it is another one by now.
    password: Option<String>,
    /// It signs people in, and breaks off when they ask for a list.
    lists_nothing: bool,
    /// What it says about a film when somebody asks for it alone.
    details: HashMap<String, Value>,
    /// Titles that it breaks off at when somebody asks for one alone.
    broken: HashSet<String>,
    /// Posters by the key of their film.
    posters: HashMap<String, Vec<u8>>,
    /// Files by the key of their title.
    media: HashMap<String, Vec<u8>>,
    /// Ranges that somebody asked for, with the key.
    opened: Vec<(String, String)>,
    /// Streams that run now, and the most there ever were.
    running: usize,
    most: usize,
    /// So many streams break after so many bytes.
    breaks: (usize, usize),
}

/// The provider. It ends with the test.
#[derive(Clone)]
pub struct Provider {
    pub address: String,
    inside: Arc<Mutex<Inside>>,
}

impl Provider {
    pub async fn start() -> Self {
        let inside = Arc::<Mutex<Inside>>::default();
        let router = Router::new()
            .route("/player_api.php", get(answer))
            .route("/images/{file}", get(poster))
            .route("/{folder}/{user}/{password}/{file}", get(play))
            .with_state(inside.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0");
        let listener = listener.await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self {
            address: format!("http://{address}"),
            inside,
        }
    }

    /// Lists these films: key, name, section and number at TMDB.
    pub fn films(&self, films: &[(u32, &str, u32, Option<u64>)]) {
        let film = |(key, name, section, tmdb): &(
            u32,
            &str,
            u32,
            Option<u64>,
        )| {
            json!({
                "stream_id": key, "name": name, "stream_type": "movie",
                "category_id": section.to_string(), "category_ids": [section],
                "tmdb_id": tmdb.map(|id| id.to_string()).unwrap_or_default(),
                "container_extension": "mkv", "added": "1700000000",
                "is_adult": 0, "direct_source": "",
            })
        };
        self.inside.lock().unwrap().films = films.iter().map(film).collect();
    }

    pub fn series(&self, series: &[(u32, &str)]) {
        let one = |(key, name): &(u32, &str)| json!({ "series_id": key, "name": name, "category_id": "9" });
        self.inside.lock().unwrap().series = series.iter().map(one).collect();
    }

    pub fn episodes(&self, series: u32, episodes: &[(u32, u16, u16)]) {
        let mut inside = self.inside.lock().unwrap();
        inside
            .episodes
            .insert(series.to_string(), episodes.to_vec());
    }

    /// Says this about a film when somebody asks for it alone.
    pub fn details(&self, key: u32, info: Value) {
        let mut inside = self.inside.lock().unwrap();
        inside.details.insert(key.to_string(), info);
    }

    /// Breaks off when somebody asks for this title alone, or plays it.
    pub fn breaks_at(&self, key: u32) {
        self.inside.lock().unwrap().broken.insert(key.to_string());
    }

    /// Has a poster for a film that it lists.
    pub fn poster(&self, key: u32, bytes: Vec<u8>) {
        let mut inside = self.inside.lock().unwrap();
        for film in &mut inside.films {
            if film["stream_id"] == key {
                let at = format!("{}/images/{key}.png", self.address);
                film["stream_icon"] = at.into();
            }
        }
        inside.posters.insert(key.to_string(), bytes);
    }

    /// Has this file for a title.
    pub fn media(&self, key: u32, bytes: Vec<u8>) {
        self.inside
            .lock()
            .unwrap()
            .media
            .insert(key.to_string(), bytes);
    }

    /// The next `streams` break after `bytes`.
    pub fn break_next(&self, streams: usize, bytes: usize) {
        self.inside.lock().unwrap().breaks = (streams, bytes);
    }

    pub fn opened(&self) -> Vec<(String, String)> {
        self.inside.lock().unwrap().opened.clone()
    }

    /// Streams that run now, and the most there ever were.
    pub fn running(&self) -> (usize, usize) {
        let inside = self.inside.lock().unwrap();
        (inside.running, inside.most)
    }

    pub fn go_down(&self, down: bool) {
        self.inside.lock().unwrap().down = down;
    }

    /// Takes another password from now on.
    pub fn takes(&self, password: &str) {
        self.inside.lock().unwrap().password = Some(password.to_owned());
    }

    /// Signs people in, and breaks off when they ask for titles.
    pub fn lists_nothing(&self, nothing: bool) {
        self.inside.lock().unwrap().lists_nothing = nothing;
    }

    pub fn asked(&self) -> Vec<String> {
        self.inside.lock().unwrap().asked.clone()
    }
}

async fn answer(
    State(inside): State<Arc<Mutex<Inside>>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let word = |name: &str| query.get(name).map(String::as_str);
    let action = word("action").unwrap_or("sign-in").to_owned();
    let mut inside = inside.lock().unwrap();
    inside.asked.push(action.clone());
    if inside.down {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let password = inside.password.as_deref().unwrap_or(PASSWORD);
    if (word("username"), word("password")) != (Some(USER), Some(password)) {
        let error = json!({ "error": "Unauthorized" });
        return (StatusCode::UNAUTHORIZED, Json(error)).into_response();
    }
    if inside.lists_nothing && action == "get_vod_streams" {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let alone = word("vod_id").or(word("series_id"));
    if alone.is_some_and(|key| inside.broken.contains(key)) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let sections = |all: &[(u32, &str)]| {
        let one = |(key, name): &(u32, &str)| {
            json!({ "category_id": key.to_string(), "category_name": name,
                "parent_id": 0 })
        };
        Value::from(all.iter().map(one).collect::<Vec<_>>())
    };
    Json(match action.as_str() {
        "sign-in" => json!({
            "user_info": {
                // Real ones repeat the login in their answer.
                "username": USER, "password": PASSWORD, "auth": 1,
                "status": "Active", "exp_date": "4102444800",
                "active_cons": "0", "max_connections": "2",
            },
            "server_info": { "url": "127.0.0.1" },
        }),
        "get_vod_categories" => sections(&[(1, "Crime"), (2, "Cars")]),
        "get_series_categories" => sections(&[(9, "Drama")]),
        "get_vod_streams" => inside.films.clone().into(),
        "get_series" => inside.series.clone().into(),
        "get_vod_info" => {
            let film = word("vod_id").unwrap_or_default();
            // Real ones answer like this if they know nothing.
            inside.details.get(film).map_or(json!([]), |info| {
                json!({ "info": info, "movie_data": { "stream_id": film } })
            })
        }
        "get_series_info" => {
            let series = word("series_id").unwrap_or_default();
            let mut seasons: HashMap<String, Vec<Value>> = HashMap::new();
            let known = inside.episodes.get(series).cloned();
            for (key, season, number) in known.unwrap_or_default() {
                let one = json!({
                    "id": key.to_string(), "season": season,
                    "episode_num": number, "title": format!("Part {number}"),
                    "container_extension": "mkv",
                    "info": { "duration_secs": 2520 },
                });
                seasons.entry(season.to_string()).or_default().push(one);
            }
            json!({ "seasons": [], "info": {}, "episodes": seasons })
        }
        _ => json!([]),
    })
    .into_response()
}

async fn poster(
    State(inside): State<Arc<Mutex<Inside>>>,
    Path(file): Path<String>,
) -> Response {
    let mut inside = inside.lock().unwrap();
    inside.asked.push(format!("/images/{file}"));
    let key = file.trim_end_matches(".png");
    match inside.posters.get(key) {
        Some(bytes) if !inside.down => bytes.clone().into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Counts a stream for as long as its connection takes it.
struct Running(Arc<Mutex<Inside>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.lock().unwrap().running -= 1;
    }
}

async fn play(
    State(state): State<Arc<Mutex<Inside>>>,
    Path((_, user, password, file)): Path<(String, String, String, String)>,
    headers: HeaderMap,
) -> Response {
    // It takes a moment to notice that somebody has hung up.
    for _ in 0..20 {
        if state.lock().unwrap().running == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut inside = state.lock().unwrap();
    if inside.down {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    if (&*user, &*password) != (USER, PASSWORD) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let key = file.split('.').next().unwrap_or_default().to_owned();
    if inside.broken.contains(&key) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let Some(media) = inside.media.get(&key).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let range = headers.get(header::RANGE).and_then(|it| it.to_str().ok());
    let range = range.unwrap_or("bytes=0-").to_owned();
    let (from, to) = range["bytes=".len()..].split_once('-').unwrap();
    let from: usize = from.parse().unwrap();
    let last = media.len() - 1;
    let to = to.parse().unwrap_or(last).min(last);
    if from > last {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    inside.opened.push((key, range));
    inside.running += 1;
    inside.most = inside.most.max(inside.running);
    let mut stop = usize::MAX;
    // A look at the size alone never breaks.
    if inside.breaks.0 > 0 && to > from {
        inside.breaks.0 -= 1;
        stop = inside.breaks.1;
    }
    drop(inside);
    let running = Running(state);
    let head = [
        (
            header::CONTENT_RANGE,
            format!("bytes {from}-{to}/{}", media.len()),
        ),
        (header::CONTENT_LENGTH, (to - from + 1).to_string()),
        (header::CONTENT_TYPE, "video/x-matroska".to_owned()),
    ];
    let parts = stream::unfold((from, running), move |(at, running)| {
        let sent = at - from;
        let next = if sent >= stop {
            Some(Err(std::io::Error::other("the cable")))
        } else if at <= to {
            let end = (at + 16_384).min(to + 1).min(from.saturating_add(stop));
            Some(Ok(Bytes::copy_from_slice(&media[at..end])))
        } else {
            None
        };
        async move {
            let next = next?;
            if next.is_err() {
                // What was sent before it breaks has to arrive.
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let at = next.as_ref().map_or(usize::MAX, |part| at + part.len());
            Some((next, (at, running)))
        }
    });
    (StatusCode::PARTIAL_CONTENT, head, Body::from_stream(parts))
        .into_response()
}
