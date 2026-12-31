//! A provider on this machine that speaks the protocol of Xtream Codes, in
//! the dialect of Dispatcharr.
#![allow(dead_code, reason = "each test uses a part of it")]

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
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

    pub fn go_down(&self, down: bool) {
        self.inside.lock().unwrap().down = down;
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
    if (word("username"), word("password")) != (Some(USER), Some(PASSWORD)) {
        let error = json!({ "error": "Unauthorized" });
        return (StatusCode::UNAUTHORIZED, Json(error)).into_response();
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
