//! A small TMDB that knows a few films and series.

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use ferrex_core::infra::media::providers::{
    TmdbApiProvider, tmdb_api_provider::MetadataChoice,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::net::TcpListener;

/// Its number, its title, the year, how many minutes it takes, and who made
/// it. Without a year or a length, nobody has written it down.
type Film = (u64, &'static str, u16, u32, &'static str);

const FILMS: [Film; 14] = [
    (14784, "The Fall", 2006, 117, "Tarsem Singh"),
    (621191, "The Fall", 2019, 7, "Jonathan Glazer"),
    (841, "Dune", 1984, 137, "David Lynch"),
    (438631, "Dune", 2021, 155, "Denis Villeneuve"),
    (1366, "Rocky", 1976, 119, "John G. Avildsen"),
    (78, "Blade Runner", 1982, 117, "Ridley Scott"),
    (335984, "Blade Runner 2049", 2017, 164, "Denis Villeneuve"),
    (329865, "Arrival", 2016, 116, "Denis Villeneuve"),
    (530915, "1917", 2019, 119, "Sam Mendes"),
    (14161, "2012", 2009, 158, "Roland Emmerich"),
    (77338, "The Intouchables", 2011, 113, "Olivier Nakache"),
    (161, "Ocean's Eleven", 2001, 116, "Steven Soderbergh"),
    (91961, "Night Train Home", 1961, 84, "Somebody Else"),
    (91962, "Quiet Water", 0, 0, "Somebody Else"),
];

/// What a film is called in another country.
const ELSEWHERE: [(u64, &str); 1] = [(77338, "Ziemlich beste Freunde")];

/// Its number, its title, the year, and how many episodes each season has.
type Series = (u64, &'static str, u16, &'static [u16]);

const SERIES: [Series; 4] = [
    (2316, "The Office", 2005, &[6, 22]),
    (2996, "The Office", 2001, &[6, 6]),
    (91974, "Harbour Lights", 1974, &[2]),
    (91975, "Lantern Street", 1998, &[6, 22]),
];

/// How many episodes a series has outside its seasons.
const SPECIALS: [(u64, u16); 1] = [(91975, 2)];

/// Nobody has sent in a picture of these.
const NO_PICTURES: [u64; 11] = [
    78, 161, 14161, 77338, 91961, 91962, 91974, 91975, 329865, 335984, 530915,
];

fn picture(kind: &str, id: u64) -> Value {
    if NO_PICTURES.contains(&id) {
        Value::Null
    } else {
        format!("/{kind}{id}.jpg").into()
    }
}

/// The key that it gave out at first.
pub const KEY: &str = "the-first-key-of-this-account";

pub struct Tmdb {
    /// What it was asked for, such as `/search/movie The Fall`, or in the case
    /// of a wrong key `refused /search/movie`.
    pub asked: Mutex<Vec<String>>,
    /// Optional responses for additional metadata endpoints on this server.
    pub extra: Mutex<HashMap<String, Value>>,
    /// The only key that it accepts.
    pub key: Mutex<&'static str>,
    /// Whoever holds this keeps all others waiting for their answers.
    pub silence: tokio::sync::Mutex<()>,
}

type Here = State<Arc<Tmdb>>;

/// Starts one and lets a server ask it.
pub async fn open(provider: &TmdbApiProvider) -> Result<Arc<Tmdb>> {
    let tmdb = Arc::new(Tmdb {
        asked: Mutex::default(),
        extra: Mutex::default(),
        key: Mutex::new(KEY),
        silence: tokio::sync::Mutex::default(),
    });
    let router = Router::new()
        .route("/search/{kind}", get(search))
        .route("/movie/{id}", get(film))
        .route("/tv/{id}", get(series))
        .route("/tv/{id}/season/{season}", get(season))
        .route("/tv/{id}/season/{season}/episode/{number}", get(episode))
        .route("/authentication", get(StatusCode::OK))
        .fallback(extra)
        .layer(middleware::from_fn_with_state(Arc::clone(&tmdb), key))
        .with_state(Arc::clone(&tmdb));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, router).await });
    provider.ask_at(&address);
    provider.choose(MetadataChoice {
        api_key: Some(KEY.into()),
        ..MetadataChoice::default()
    });
    Ok(tmdb)
}

async fn extra(State(tmdb): Here, request: Request) -> Answer {
    let path = request.uri().path();
    let data = tmdb.extra.lock().unwrap().get(path).cloned();
    let answer = data.ok_or(StatusCode::NOT_FOUND)?;
    tmdb.asked.lock().unwrap().push(path.into());
    Ok(Json(answer))
}

async fn key(
    State(tmdb): Here,
    Query(query): Query<HashMap<String, String>>,
    request: Request,
    next: Next,
) -> Response {
    let accepted = *tmdb.key.lock().unwrap();
    if query.get("api_key").is_some_and(|key| key == accepted) {
        let answer = next.run(request).await;
        drop(tmdb.silence.lock().await);
        return answer;
    }
    let what = format!("refused {}", request.uri().path());
    tmdb.asked.lock().unwrap().push(what);
    let why = "Invalid API key: You must be granted a valid key.";
    let body = json!({
        "success": false, "status_code": 7, "status_message": why,
    });
    (StatusCode::UNAUTHORIZED, Json(body)).into_response()
}

type Answer = Result<Json<Value>, StatusCode>;

async fn search(
    State(tmdb): Here,
    Path(kind): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Json<Value> {
    let name = query.get("query").cloned().unwrap_or_default();
    let what = format!("/search/{kind} {name}");
    tmdb.asked.lock().unwrap().push(what);
    let years = ["year", "primary_release_year", "first_air_date_year"];
    let year = years.iter().find_map(|name| query.get(*name)?.parse().ok());
    // It does not mind if somebody leaves out an apostrophe.
    let letters = |text: &str| {
        let text = text.to_lowercase();
        text.replace(|one: char| !one.is_alphanumeric(), "")
    };
    let said = letters(&name);
    let fits = |id: u64, title: &'static str, from: u16| {
        let mut names = elsewhere(id).chain([title]);
        names.any(|name| letters(name).contains(&said))
            && year.is_none_or(|year: u16| year == from)
    };
    let results: Vec<_> = if kind == "movie" {
        let films = FILMS.iter().filter(|film| fits(film.0, film.1, film.2));
        films.map(short_film).collect()
    } else {
        let series = SERIES.iter().filter(|one| fits(one.0, one.1, one.2));
        series.map(short_series).collect()
    };
    Json(json!({
        "page": 1, "total_pages": 1, "total_results": results.len(),
        "results": results,
    }))
}

fn elsewhere(id: u64) -> impl Iterator<Item = &'static str> {
    let names = ELSEWHERE.iter().filter(move |one| one.0 == id);
    names.map(|one| one.1)
}

fn short_film(&(id, title, year, ..): &Film) -> Value {
    let known = format!("{year}-05-05");
    json!({
        "id": id, "title": title, "original_title": title,
        "original_language": "en", "overview": "", "adult": false,
        "video": false, "release_date": if year == 0 { "" } else { &known },
        "genre_ids": [], "popularity": 1.0, "vote_average": 7.0,
        "vote_count": 100, "poster_path": picture("poster", id),
        "backdrop_path": picture("wide", id),
    })
}

fn short_series(&(id, name, year, _): &Series) -> Value {
    json!({
        "id": id, "name": name, "original_name": name,
        "original_language": "en", "overview": "", "adult": false,
        "first_air_date": format!("{year}-05-05"), "origin_country": ["US"],
        "genre_ids": [], "popularity": 1.0, "vote_average": 7.0,
        "vote_count": 100, "poster_path": picture("poster", id),
        "backdrop_path": picture("wide", id),
    })
}

fn with(mut one: Value, more: Value) -> Json<Value> {
    if let (Some(one), Value::Object(more)) = (one.as_object_mut(), more) {
        one.extend(more);
    }
    Json(one)
}

async fn film(State(tmdb): Here, Path(id): Path<u64>) -> Answer {
    tmdb.asked.lock().unwrap().push(format!("/movie/{id}"));
    let film = FILMS.iter().find(|film| film.0 == id);
    let film = film.ok_or(StatusCode::NOT_FOUND)?;
    let elsewhere = elsewhere(id).map(|name| json!({"title": name}));
    Ok(with(
        short_film(film),
        json!({
            "belongs_to_collection": null, "budget": 0, "revenue": 0,
            "genres": [{"id": 18, "name": "Drama"}], "homepage": "",
            "imdb_id": format!("tt{:07}", id), "production_companies": [],
            "production_countries": [], "runtime": film.3,
            "spoken_languages": [
                {"english_name": "English", "iso_639_1": "en", "name": "English"}
            ],
            "status": "Released", "tagline": "",
            "credits": {"id": id, "cast": [], "crew": [
                {"job": "Director", "name": film.4}
            ]},
            "alternative_titles": {
                "titles": elsewhere.collect::<Vec<_>>()
            },
        }),
    ))
}

async fn series(State(tmdb): Here, Path(id): Path<u64>) -> Answer {
    tmdb.asked.lock().unwrap().push(format!("/tv/{id}"));
    let one = SERIES.iter().find(|one| one.0 == id);
    let one = one.ok_or(StatusCode::NOT_FOUND)?;
    let seasons = one.3.iter().zip(1..);
    let seasons = seasons.chain(specials(id).map(|count| (count, 0)));
    let seasons = seasons.map(|(count, number)| {
        json!({
            "id": id * 100 + number, "season_number": number,
            "name": format!("Season {number}"), "overview": "",
            "air_date": null, "episode_count": count, "poster_path": null,
            "vote_average": 0.0,
        })
    });
    Ok(with(
        short_series(one),
        json!({
            "created_by": [], "episode_run_time": [25], "genres": [],
            "homepage": "", "in_production": false, "languages": ["en"],
            "last_air_date": null, "last_episode_to_air": null,
            "next_episode_to_air": null, "networks": [],
            "number_of_episodes": one.3.iter().sum::<u16>(),
            "number_of_seasons": one.3.len(), "production_companies": [],
            "production_countries": [], "seasons": seasons.collect::<Vec<_>>(),
            "spoken_languages": [
                {"english_name": "English", "iso_639_1": "en", "name": "English"}
            ],
            "status": "Ended", "tagline": "", "type": "Scripted",
        }),
    ))
}

fn about_episode(series: &Series, season: u16, number: u16) -> Value {
    let id = series.0 * 10_000 + u64::from(season * 100 + number);
    json!({
        "id": id, "season_number": season, "episode_number": number,
        "name": format!("{} S{season}E{number}", series.0), "overview": "",
        "air_date": "2005-05-05", "production_code": "", "runtime": 25,
        "still_path": null, "vote_average": 7.0, "vote_count": 10,
        "show_id": series.0, "crew": [], "guest_stars": [],
    })
}

fn specials(id: u64) -> Option<&'static u16> {
    let specials = SPECIALS.iter().find(|one| one.0 == id);
    specials.map(|one| &one.1)
}

/// How many episodes a season has.
fn season_of(id: u64, season: u16) -> Option<(&'static Series, u16)> {
    let one = SERIES.iter().find(|one| one.0 == id)?;
    let count = match usize::from(season).checked_sub(1) {
        Some(at) => one.3.get(at),
        None => specials(id),
    };
    Some((one, *count?))
}

async fn season(Path((id, season)): Path<(u64, u16)>) -> Answer {
    let (one, count) = season_of(id, season).ok_or(StatusCode::NOT_FOUND)?;
    let episodes = (1..=count).map(|number| about_episode(one, season, number));
    Ok(Json(json!({
        "_id": format!("{id}-{season}"),
        "id": id * 100 + u64::from(season), "season_number": season,
        "name": format!("Season {season}"), "overview": "",
        "air_date": "2005-05-05", "poster_path": null, "vote_average": 0.0,
        "episodes": episodes.collect::<Vec<_>>(),
    })))
}

async fn episode(Path((id, season, number)): Path<(u64, u16, u16)>) -> Answer {
    let (one, count) = season_of(id, season).ok_or(StatusCode::NOT_FOUND)?;
    if !(1..=count).contains(&number) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(about_episode(one, season, number)))
}
