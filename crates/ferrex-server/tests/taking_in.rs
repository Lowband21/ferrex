//! Titles of a provider come into the library, join what is there, and leave
//! again without taking anybody's history along.

use anyhow::{Context, Result, bail, ensure};
use axum::http::Method;
use ferrex_console::{
    libraries::{How, Kind, LIBRARIES, LIBRARY, Libraries, Library},
    origins::{
        self, About, Comparison, Offer, Origin, Overview, Standing, Unsure,
    },
    review::Candidate,
};
use ferrex_core::{
    api::{
        routes::v1,
        types::channels::{
            CaughtUpBehavior, ChannelProgressPolicy, CollectionProcessing,
            PersonalChannelDraft, PersonalChannelPreviewRequest,
            PersonalChannelSource, SourceEntry, SourceOrder, TurnLength,
        },
    },
    database::catalog_projection::{publish, stage_next},
};
use ferrex_model::{MediaID, SeriesID};
use ferrex_server::infra::origins::{
    refresh::watch,
    take::{Taken, round},
};
use provider::{PASSWORD, Provider, USER};
use scanned::{Scanned, film};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, time::Duration};
use tmdb::Tmdb;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/provider.rs"]
mod provider;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

const THE_FALL: i64 = 14784;
const DUNE: i64 = 841;
const ROCKY: i64 = 1366;
const BLADE_RUNNER: i64 = 78;
const NINETEEN: i64 = 530915;
const LANTERN_STREET: i64 = 91975;
/// These three have the same director.
const DUNE_AGAIN: i64 = 438631;
const ARRIVAL: i64 = 329865;
const BLADE_RUNNER_2049: i64 = 335984;

impl Scanned {
    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<T> {
        let request = self.console.server.method(method, path);
        let bearer = &self.console.bearer;
        let answer = request.json(&body).add_header("authorization", bearer);
        let answer = answer.await;
        let status = answer.status_code();
        let mut body: Value = answer.json();
        ensure!(status.is_success(), "{path}: {status} {body}");
        Ok(serde_json::from_value(body["data"].take())?)
    }

    async fn connect(&self, provider: &Provider) -> Result<Uuid> {
        let wanted = json!({
            "kind": "xtream", "name": "Provider", "address": provider.address,
            "user": USER, "password": PASSWORD,
        });
        let all: Vec<Origin> =
            self.send(Method::POST, origins::ORIGINS, wanted).await?;
        Ok(all.first().context("it is not there")?.id)
    }

    /// Looks through the catalogue, and then takes in what is wanted.
    async fn take(&self, origin: Uuid) -> Result<Taken> {
        let state = &self.console.state;
        let stop = CancellationToken::new();
        ensure!(state.origins().refresh(origin, &stop), "somebody else does");
        while state.origins().refreshing(origin).is_some() {
            sleep(Duration::from_millis(20)).await;
        }
        let taken = round(state, origin, &stop).await?;
        self.rest().await?;
        Ok(taken)
    }

    /// Adds a library for films that has no folder.
    async fn without_folder(&self, name: &str) -> Result<Library> {
        let wanted = json!({
            "name": name, "kind": "films", "folders": [], "on": true,
            "watches": true, "regular": true, "every_minutes": 60,
        });
        let all: Libraries = self.post(LIBRARIES, wanted).await?;
        assert!(all.from_sources, "the console offers it");
        let new = all.all.into_iter().find(|one| one.name == name);
        new.context("it is not there")
    }

    /// Films that people see: their number, and whether this server has the
    /// file that plays.
    async fn films(&self) -> Result<Vec<(i64, bool)>> {
        Ok(sqlx::query_as(
            "SELECT film.tmdb_id, file.origin_id IS NULL
             FROM ferrex.movie_references film
             JOIN ferrex.media_files file ON file.id = film.file_id
             WHERE file.is_available AND file.tombstoned_at IS NULL
             ORDER BY film.tmdb_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    async fn id_of(&self, tmdb: i64) -> Result<Uuid> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM ferrex.movie_references WHERE tmdb_id = $1",
        )
        .bind(tmdb)
        .fetch_one(&self.pool)
        .await?)
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn titles_come_and_go_and_their_history_stays(
    pool: PgPool,
) -> Result<()> {
    let house = Scanned::open(
        &pool,
        &[
            (Kind::Films, &["The Fall (2006)/The Fall (2006).mkv"]),
            (
                Kind::Series,
                &["Lantern Street (1998)/Season 01/Lantern Street S01E01.mkv"],
            ),
        ],
    )
    .await?;
    house.rest().await?;
    assert_eq!(house.films().await?, [(THE_FALL, true)]);

    let provider = Provider::start().await;
    let dune = (1, "EN - Dune (1984)", 1, Some(DUNE as u64));
    // It has the number of another film for this one.
    let rocky = (2, "Rocky (1976)", 1, Some(BLADE_RUNNER as u64));
    // This server has it already.
    let fall = (3, "The Fall (2006) [4K]", 1, Some(THE_FALL as u64));
    // Its number leads to a film with another name, and nothing is called so.
    let nobody = (4, "Nothing Like This (1999)", 1, Some(ROCKY as u64));
    // No rule wants it.
    let other = (5, "Blade Runner (1982)", 2, Some(BLADE_RUNNER as u64));
    provider.films(&[dune, rocky, fall, nobody, other]);
    provider.series(&[(9, "Harbour Lights (1974)")]);
    provider.episodes(9, &[(91, 1, 1), (92, 1, 2)]);
    let origin = house.connect(&provider).await?;
    assert_eq!(house.take(origin).await?, Taken::default(), "no rule yet");

    let rules = json!([
        { "series": false, "library": house.libraries[0], "sections": ["1"] },
        { "series": true, "library": house.libraries[1] },
    ]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    let taken = house.take(origin).await?;
    let expected = Taken {
        added: 5,
        doubtful: 1,
        ..Taken::default()
    };
    assert_eq!(taken, expected);
    // One entry for each title, and the file of this server plays.
    let films = [(DUNE, false), (ROCKY, false), (THE_FALL, true)];
    let mut films = films.to_vec();
    films.sort_unstable();
    assert_eq!(house.films().await?, films);
    let sources: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.media_files WHERE media_id = $1",
    )
    .bind(house.id_of(THE_FALL).await?)
    .fetch_one(&pool)
    .await?;
    assert_eq!(sources, 2, "the provider's file has joined the film");
    let episodes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.episode_references episode
         JOIN ferrex.series show ON show.id = episode.series_id
         JOIN ferrex.media_files file ON file.id = episode.file_id
         WHERE show.title = 'Harbour Lights' AND file.origin_id = $1",
    )
    .bind(origin)
    .fetch_one(&pool)
    .await?;
    assert_eq!(episodes, 2);

    // The path goes to every player.
    let files: Vec<(String, String)> = sqlx::query_as(
        "SELECT file_path, filename FROM ferrex.media_files
         WHERE origin_id IS NOT NULL",
    )
    .fetch_all(&pool)
    .await?;
    let host = provider.address.trim_start_matches("http://");
    for (path, name) in &files {
        for secret in [host, USER, PASSWORD] {
            assert!(!path.contains(secret), "{path}");
        }
        assert!(!name.contains('['), "people read {name}");
    }
    assert!(files.iter().any(|(_, name)| name == "Dune (1984).mkv"));

    // Somebody has to say who the fourth one is.
    let path = origins::OFFERS.replace("{id}", &origin.to_string());
    let doubtful: Vec<Offer> = house
        .send(Method::GET, &format!("{path}?only=doubtful"), json!(null))
        .await?;
    let names: Vec<_> = doubtful.iter().map(|one| &*one.title).collect();
    assert_eq!(names, ["Nothing Like This"]);
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");

    // Ann is in the middle of it when the provider takes it back.
    let film_id = house.id_of(DUNE).await?;
    sqlx::query(
        "INSERT INTO ferrex.user_watch_progress
             (user_id, media_uuid, media_type, position, duration,
              last_watched, updated_at)
         SELECT id, $1, 0, 600, 8220, 1, 1 FROM ferrex.users LIMIT 1",
    )
    .bind(film_id)
    .execute(&pool)
    .await?;
    let position = async || -> Result<f32> {
        Ok(sqlx::query_scalar(
            "SELECT position FROM ferrex.user_watch_progress
             WHERE media_uuid = $1",
        )
        .bind(film_id)
        .fetch_one(&pool)
        .await?)
    };
    provider.films(&[rocky, fall, nobody, other]);
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            left: 1,
            ..Taken::default()
        }
    );
    assert_eq!(house.films().await?, [(ROCKY, false), (THE_FALL, true)]);
    assert_eq!(position().await?, 600.0);

    // It comes back, and then this server gets a copy of its own.
    provider.films(&[dune, rocky, fall, nobody, other]);
    assert_eq!(house.take(origin).await?.added, 1);
    assert_eq!(house.id_of(DUNE).await?, film_id, "the same film as before");
    let own = house.folder.join("Films/Dune (1984)/Dune (1984).mkv");
    fs::create_dir_all(own.parent().context("a folder")?)?;
    film(&own, 2)?;
    house.scan().await?;
    assert_eq!(house.id_of(DUNE).await?, film_id);
    assert!(
        house.films().await?.contains(&(DUNE, true)),
        "its own plays"
    );
    assert_eq!(position().await?, 600.0);
    Ok(())
}

/// TMDB says who made these films, and that is the same person.
fn made_by_one(tmdb: &Tmdb, films: [i64; 3]) {
    let name = "Denis Villeneuve";
    let mut replies = tmdb.extra.lock().unwrap();
    for film in films {
        let director = json!({
            "id": 137427, "name": name, "original_name": name,
            "adult": false, "gender": 2, "popularity": 1.0,
            "known_for_department": "Directing", "department": "Directing",
            "job": "Director", "profile_path": null,
            "credit_id": format!("{film}-137427"),
        });
        let credits = json!({ "id": film, "cast": [], "crew": [director] });
        replies.insert(format!("/movie/{film}/credits"), credits);
    }
}

/// Does what the server otherwise does a moment later.
async fn settle(pool: &PgPool) -> Result<()> {
    let mut connection = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut connection).await? {
        publish(pool, staged).await?;
    }
    Ok(())
}

/// Places where people look for something to watch, and whether each has the
/// film or, for channels, the series.
async fn places(
    house: &Scanned,
    film: Uuid,
    [neighbour, another]: [Uuid; 2],
    series: Uuid,
) -> Result<Vec<(&'static str, bool)>> {
    let has = |answer: &Value, title: Uuid| {
        answer.to_string().contains(&title.to_string())
    };
    let mut found = Vec::new();
    let order = |genres: Value| {
        json!({
            "schema_version": 1, "request_id": Uuid::now_v7(),
            "expected": null, "filters": {
                "genres": genres, "sort": "title", "order": "ascending",
            },
        })
    };
    let all: Value = house
        .post(v1::libraries::ALL_INDICES, order(json!(["Drama"])))
        .await?;
    found.push(("a genre", has(&all, film)));
    // The same question, saved as a collection that fills itself.
    let wanted = json!({
        "schema_version": 1,
        "input": { "kind": "expression", "query": all["normalized_query"] },
    });
    let smart: Value =
        house.post(v1::collections::BROWSE_PREVIEW, wanted).await?;
    found.push(("a smart collection", has(&smart, film)));
    let words = json!({ "text": "Dune", "fields": ["title"] });
    let search: Value = house.post(v1::media::SEARCH, words).await?;
    found.push(("search", has(&search, film)));

    // From a film that is here over the one who made it to the other one.
    let source = json!({ "source": { "work": { "Movie": neighbour } } });
    let about: Value = house.post(v1::discovery::CONNECTIONS, source).await?;
    let actions = about["actions"].as_array().context("no actions")?;
    let groups = about["groups"].as_array().into_iter().flatten();
    let people =
        groups.flat_map(|one| one["items"].as_array().into_iter().flatten());
    let ways = actions.iter().chain(
        people.filter(|one| one.to_string().contains("Denis Villeneuve")),
    );
    let mut connected = has(&about, film);
    for way in ways {
        if connected || way["request"].is_null() {
            continue;
        }
        let there: Value = house
            .post(v1::discovery::CONNECTIONS, way["request"].clone())
            .await?;
        connected = has(&there, film);
    }
    found.push(("Connections", connected));
    // Two people pick a film each, and look for one between them.
    let picks = json!({
        "source": { "work": { "Movie": neighbour } },
        "other": { "work": { "Movie": another } },
    });
    let between: Value = house.post(v1::discovery::CONNECTIONS, picks).await?;
    found.push(("picks for two", has(&between["groups"], film)));

    let home: Value = house.console.get(v1::home::ROOT).await;
    found.push(("Continue Watching", has(&home, film)));

    let channel = PersonalChannelPreviewRequest {
        channel_id: None,
        expected_definition_revision: None,
        draft: PersonalChannelDraft {
            title: "Evenings".into(),
            source_order: SourceOrder::Ordered,
            turn_length: TurnLength::OneItem,
            sources: vec![SourceEntry {
                source_id: Uuid::now_v7(),
                source: PersonalChannelSource::Series {
                    media_id: MediaID::Series(SeriesID(series)),
                },
                collection_processing: CollectionProcessing::AfterEpisode,
                progress_policy: ChannelProgressPolicy::Ordinary,
                independent_start: None,
                caught_up: CaughtUpBehavior::Wait,
            }],
        },
    };
    let path = format!(
        "{}?personal_channels_version=1&collection_source_version=1",
        v1::channels::PERSONAL_PREVIEW
    );
    let preview: Result<Value> = house.post(&path, json!(channel)).await;
    let episodes: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM ferrex.episode_references WHERE series_id = $1",
    )
    .bind(series)
    .fetch_all(&house.pool)
    .await?;
    let plays = preview.is_ok_and(|preview| {
        episodes.iter().any(|episode| has(&preview, *episode))
    });
    found.push(("a channel", plays));
    Ok(found)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_from_elsewhere_is_everywhere_like_any_other(
    pool: PgPool,
) -> Result<()> {
    let mut house = Scanned::open(&pool, &[]).await?;
    made_by_one(&house.tmdb, [DUNE_AGAIN, ARRIVAL, BLADE_RUNNER_2049]);
    let films = [
        "Blade Runner 2049 (2017)/Blade Runner 2049 (2017).mkv",
        "Arrival (2016)/Arrival (2016).mkv",
    ];
    house.add(Kind::Films, &films).await?;
    let one = "Lantern Street (1998)/Season 01/Lantern Street S01E01.mkv";
    house.add(Kind::Series, &[one]).await?;
    house.rest().await?;
    let provider = Provider::start().await;
    provider.films(&[(1, "Dune (2021)", 1, Some(DUNE_AGAIN as u64))]);
    provider.series(&[(9, "Harbour Lights (1974)")]);
    provider.episodes(9, &[(91, 1, 1), (92, 1, 2)]);
    let origin = house.connect(&provider).await?;
    let rules = json!([
        { "series": false, "library": house.libraries[0] },
        { "series": true, "library": house.libraries[1] },
    ]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            added: 3,
            ..Taken::default()
        }
    );
    settle(&pool).await?;
    let film = house.id_of(DUNE_AGAIN).await?;
    let picks = [
        house.id_of(BLADE_RUNNER_2049).await?,
        house.id_of(ARRIVAL).await?,
    ];
    let series: Uuid = sqlx::query_scalar(
        "SELECT id FROM ferrex.series WHERE title = 'Harbour Lights'",
    )
    .fetch_one(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO ferrex.user_watch_progress
             (user_id, media_uuid, media_type, position, duration,
              last_watched, updated_at)
         SELECT id, $1, 0, 600, 9300, 1000, 1000 FROM ferrex.users",
    )
    .bind(film)
    .execute(&pool)
    .await?;

    let everywhere = [
        ("a genre", true),
        ("a smart collection", true),
        ("search", true),
        ("Connections", true),
        ("picks for two", true),
        ("Continue Watching", true),
        ("a channel", true),
    ];
    let seen = places(&house, film, picks, series).await?;
    assert_eq!(seen, everywhere);

    // A provider that is away changes nothing of that, and nobody waits for
    // it: all of this comes from here.
    let asked = provider.asked().len();
    provider.go_down(true);
    let seen = places(&house, film, picks, series).await?;
    assert_eq!(seen, everywhere);
    assert_eq!(provider.asked().len(), asked, "nobody asked it");
    provider.go_down(false);

    // Once it no longer offers them, they are gone from every place.
    provider.films(&[]);
    provider.series(&[]);
    // So few titles less are an ordinary day, and not a fault.
    assert_eq!(house.take(origin).await?.left, 3);
    settle(&pool).await?;
    let seen = places(&house, film, picks, series).await?;
    let nowhere = everywhere.map(|(place, _)| (place, false));
    assert_eq!(seen, nowhere);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_copy_of_ones_own_brings_a_title_home(pool: PgPool) -> Result<()> {
    let house = Scanned::open(
        &pool,
        &[
            (Kind::Films, &["The Fall (2006)/The Fall (2006).mkv"]),
            (
                Kind::Series,
                &["Lantern Street (1998)/Season 01/Lantern Street S01E01.mkv"],
            ),
        ],
    )
    .await?;
    house.rest().await?;
    // What the provider has goes into libraries of its own.
    let apart = [("movies", Uuid::now_v7()), ("tvshows", Uuid::now_v7())];
    for (kind, id) in apart {
        sqlx::query(
            "INSERT INTO ferrex.libraries (id, name, library_type, paths)
             VALUES ($1, 'From elsewhere: ' || $2, $2, '{}')",
        )
        .bind(id)
        .bind(kind)
        .execute(&pool)
        .await?;
    }
    let provider = Provider::start().await;
    provider.films(&[(1, "Dune (1984)", 1, Some(DUNE as u64))]);
    provider.series(&[(9, "Harbour Lights (1974)")]);
    provider.episodes(9, &[(91, 1, 1), (92, 1, 2)]);
    let origin = house.connect(&provider).await?;
    let rules = json!([
        { "series": false, "library": apart[0].1 },
        { "series": true, "library": apart[1].1 },
    ]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    assert_eq!(house.take(origin).await?.added, 3);

    // Somebody is in the middle of the film and of the second episode.
    let watched = "SELECT id FROM ferrex.movie_references WHERE tmdb_id = 841
         UNION ALL
         SELECT episode.id FROM ferrex.episode_references episode
         JOIN ferrex.series show ON show.id = episode.series_id
         WHERE show.title = 'Harbour Lights' AND episode.episode_number = 2";
    let watched: Vec<Uuid> =
        sqlx::query_scalar(watched).fetch_all(&pool).await?;
    for (id, kind) in watched.iter().zip([0_i16, 3]) {
        sqlx::query(
            "INSERT INTO ferrex.user_watch_progress
                 (user_id, media_uuid, media_type, position, duration,
                  last_watched, updated_at)
             SELECT id, $1, $2, 600, 2520, 1, 1 FROM ferrex.users LIMIT 1",
        )
        .bind(id)
        .bind(kind)
        .execute(&pool)
        .await?;
    }
    // A child sees only what came from elsewhere.
    let child = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO ferrex.users (id, username, display_name)
         VALUES ($1, 'dora', 'Dora')",
    )
    .bind(child)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO ferrex.account_content_policies (account_id, all_libraries)
         VALUES ($1, false)
         ON CONFLICT (account_id) DO UPDATE SET all_libraries = false",
    )
    .bind(child)
    .execute(&pool)
    .await?;
    let show = async |library: Uuid| {
        sqlx::query(
            "INSERT INTO ferrex.account_library_grants (account_id, library_id)
             VALUES ($1, $2)",
        )
        .bind(child)
        .bind(library)
        .execute(&pool)
        .await
    };
    for (_, library) in apart {
        show(library).await?;
    }

    // Then this server gets the film and the first episode itself.
    for path in [
        "Films/Dune (1984)/Dune (1984).mkv",
        "Series/Harbour Lights (1974)/Season 01/Harbour Lights S01E01.mkv",
    ] {
        let path = house.folder.join(path);
        fs::create_dir_all(path.parent().context("a folder")?)?;
        film(&path, 2)?;
    }
    house.scan().await?;
    // The child would lose both, so they stay where they are.
    assert_eq!(house.take(origin).await?, Taken::default());
    for library in &house.libraries {
        show(*library).await?;
    }
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            joined: 3,
            ..Taken::default()
        }
    );

    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.media_files WHERE library_id = ANY($1)",
    )
    .bind(apart.map(|(_, id)| id))
    .fetch_one(&pool)
    .await?;
    assert_eq!(left, 0, "everything has come over");
    let titles: Vec<(String, i64)> = sqlx::query_as(
        "SELECT title, count(*) FROM (
             SELECT title FROM ferrex.movie_references
             UNION ALL SELECT title FROM ferrex.series) every
         GROUP BY title ORDER BY title",
    )
    .fetch_all(&pool)
    .await?;
    let once = ["Dune", "Harbour Lights", "Lantern Street", "The Fall"];
    assert_eq!(titles, once.map(|title| (title.to_owned(), 1)));
    // One series, with an episode from here and one from there.
    let episodes: Vec<(i32, bool, i64)> = sqlx::query_as(
        "SELECT episode.episode_number::int, file.origin_id IS NULL,
                (SELECT count(*) FROM ferrex.episode_file_memberships member
                 WHERE member.episode_id = episode.id)
         FROM ferrex.episode_references episode
         JOIN ferrex.series show ON show.id = episode.series_id
         JOIN ferrex.media_files file ON file.id = episode.file_id
         WHERE show.title = 'Harbour Lights' ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(episodes, [(1, true, 2), (2, false, 1)]);
    // Nobody has to look for where they were.
    let positions: Vec<(String, f32)> = sqlx::query_as(
        "SELECT title.name, watched.position
         FROM ferrex.user_watch_progress watched
         JOIN (
             SELECT id, title AS name FROM ferrex.movie_references
             UNION ALL
             SELECT id, episode_number::text FROM ferrex.episode_references
         ) title ON title.id = watched.media_uuid
         ORDER BY title.name",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(positions, [("2".into(), 600.0), ("Dune".into(), 600.0)]);
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn somebody_can_say_who_a_title_is(pool: PgPool) -> Result<()> {
    let house = Scanned::open(
        &pool,
        &[
            (Kind::Films, &["1917 (2019)/1917 (2019).mkv"]),
            (
                Kind::Series,
                &["Lantern Street (1998)/Season 01/Lantern Street S01E01.mkv"],
            ),
        ],
    )
    .await?;
    house.rest().await?;
    let provider = Provider::start().await;
    let unknown = (1, "Nothing Like This (1999)", 1, None);
    let wrong = (2, "Dune (1984)", 1, Some(DUNE as u64));
    provider.films(&[unknown, wrong]);
    provider.series(&[(9, "Harbour Lights (1974)")]);
    provider.episodes(9, &[(91, 1, 1), (92, 1, 2)]);
    let origin = house.connect(&provider).await?;
    let rules = json!([
        { "series": false, "library": house.libraries[0] },
        { "series": true, "library": house.libraries[1] },
    ]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            added: 3,
            doubtful: 1,
            ..Taken::default()
        }
    );
    assert_eq!(house.films().await?, [(DUNE, false), (NINETEEN, true)]);

    let offers = origins::OFFERS.replace("{id}", &origin.to_string());
    let decide = async |name: &str, series: bool, tmdb: i64| -> Result<()> {
        let path = format!("{offers}?series={series}&words={name}");
        let found: Vec<Offer> =
            house.send(Method::GET, &path, json!(null)).await?;
        let offer = found.first().context("no such offer")?.id;
        let one = |path: &str| {
            let path = path.replace("{id}", &origin.to_string());
            path.replace("{offer}", &offer.to_string())
        };
        // Whoever decides looks for the title first.
        let path = format!("{}?for={tmdb}", one(origins::TITLES));
        let titles: Vec<Candidate> =
            house.send(Method::GET, &path, json!(null)).await?;
        ensure!(
            titles.iter().any(|one| one.tmdb == tmdb as u64),
            "{titles:?}"
        );
        let wanted = json!({ "tmdb": tmdb });
        house.send(Method::PUT, &one(origins::OFFER), wanted).await
    };
    decide("Nothing", false, ROCKY).await?;
    house.take(origin).await?;
    let mut films = [(DUNE, false), (ROCKY, false), (NINETEEN, true)];
    assert_eq!(house.films().await?, films);

    // Ann is in the middle of it when somebody notices what it really is.
    let film = house.id_of(DUNE).await?;
    sqlx::query(
        "INSERT INTO ferrex.user_watch_progress
             (user_id, media_uuid, media_type, position, duration,
              last_watched, updated_at)
         SELECT id, $1, 0, 600, 8220, 1, 1 FROM ferrex.users LIMIT 1",
    )
    .bind(film)
    .execute(&pool)
    .await?;
    decide("Dune", false, DUNE_AGAIN).await?;
    house.take(origin).await?;
    films[0].0 = DUNE_AGAIN;
    films.sort_unstable();
    assert_eq!(house.films().await?, films);
    let position: f32 = sqlx::query_scalar(
        "SELECT position FROM ferrex.user_watch_progress WHERE media_uuid = $1",
    )
    .bind(house.id_of(DUNE_AGAIN).await?)
    .fetch_one(&pool)
    .await?;
    assert_eq!(position, 600.0);

    // Every episode goes over to the other series, and joins what is there.
    // Whoever is in the middle of one goes along with it.
    sqlx::query(
        "INSERT INTO ferrex.user_watch_progress
             (user_id, media_uuid, media_type, position, duration,
              last_watched, updated_at)
         SELECT ferrex.users.id, episode.id, 3, 300, 2520, 1, 1
         FROM ferrex.users, ferrex.episode_references episode
         WHERE episode.episode_number = 2",
    )
    .execute(&pool)
    .await?;
    decide("Harbour", true, LANTERN_STREET).await?;
    house.take(origin).await?;
    let episodes = async || -> Result<Vec<(String, i16, bool)>> {
        Ok(sqlx::query_as(
            "SELECT show.title, episode.episode_number, file.origin_id IS NULL
             FROM ferrex.episode_references episode
             JOIN ferrex.series show ON show.id = episode.series_id
             JOIN ferrex.media_files file ON file.media_id = episode.id
             WHERE file.is_available
             ORDER BY show.title, episode.episode_number, file.origin_id IS NULL",
        )
        .fetch_all(&pool)
        .await?)
    };
    let lantern = |number, own| ("Lantern Street".to_owned(), number, own);
    let expected = [lantern(1, false), lantern(1, true), lantern(2, false)];
    assert_eq!(episodes().await?, expected);
    let place: (String, f32) = sqlx::query_as(
        "SELECT show.title, watched.position
         FROM ferrex.user_watch_progress watched
         JOIN ferrex.episode_references episode
           ON episode.id = watched.media_uuid
         JOIN ferrex.series show ON show.id = episode.series_id
         WHERE episode.episode_number = 2",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(place, ("Lantern Street".into(), 300.0));
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");

    // Under another name it may be another film, so nobody finds it under the
    // old one for long.
    provider.films(&[unknown, (2, "Nobody Knows This (2001)", 1, None)]);
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            left: 1,
            doubtful: 1,
            ..Taken::default()
        }
    );
    assert_eq!(house.films().await?, [(ROCKY, false), (NINETEEN, true)]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_unclear_title_says_what_it_could_be(pool: PgPool) -> Result<()> {
    let own = "The Fall (2006)/The Fall (2006).mkv";
    let house = Scanned::open(&pool, &[(Kind::Films, &[own])]).await?;
    house.rest().await?;
    let provider = Provider::start().await;
    provider.films(&[
        (1, "The Fall", 1, None),
        (2, "Dune", 1, None),
        (3, "Rocky (1976)", 1, None),
        (4, "Nothing Like This (1999)", 1, None),
    ]);
    // It lists neither of them with a number, and knows more when somebody
    // asks for one alone.
    let story = "A stuntman tells a girl a story.";
    let long = json!({ "duration_secs": 117 * 60, "plot": story });
    provider.details(1, long);
    provider.details(2, json!({ "tmdb_id": DUNE.to_string() }));
    let origin = house.connect(&provider).await?;
    let rules = json!([{ "series": false, "library": house.libraries[0] }]);
    let at = |route: &str| route.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &at(origins::RULES), rules).await?;
    let taken = house.take(origin).await?;
    let first = Taken {
        added: 1,
        doubtful: 3,
        settled: 1,
        ..Taken::default()
    };
    assert_eq!(taken, first, "a number has settled one of three");
    let second = Taken {
        added: 1,
        ..Taken::default()
    };
    assert_eq!(house.take(origin).await?, second);
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");

    // Two titles wait, and each says why.
    let nothing = || json!(null);
    let unclear = async || -> Result<Vec<Offer>> {
        house.send(Method::GET, origins::UNCLEAR, json!(null)).await
    };
    let mut open = unclear().await?;
    open.sort_by(|a, b| a.title.cmp(&b.title));
    let [nobody, fall] = &open[..] else {
        panic!("{open:?}");
    };
    assert_eq!(nobody.title, "Nothing Like This");
    assert_eq!(nobody.doubt.clone().unwrap().why, Unsure::Nothing);
    let doubt = fall.doubt.clone().context("no doubt")?;
    assert_eq!((doubt.why, doubt.namesakes), (Unsure::Several, 2));
    assert_eq!(doubt.minutes, Some(117));
    let likely = doubt.likely.context("only one is as long")?;
    assert_eq!((likely.tmdb, likely.year), (THE_FALL as u64, Some(2006)));

    // Whoever compares them sees first what fits, and what is there already.
    let of = |route: &str, offer: Uuid| {
        at(route).replace("{offer}", &offer.to_string())
    };
    let compared: Comparison = house
        .send(Method::GET, &of(origins::COMPARE, fall.id), nothing())
        .await?;
    assert_eq!((&*compared.from, compared.minutes), ("Provider", Some(117)));
    assert_eq!(compared.sections, ["Crime"]);
    assert_eq!(compared.story.as_deref(), Some(story));
    let could = compared.candidates.iter();
    let could = could.map(|one| (one.tmdb, one.here.is_some()));
    assert_eq!(
        could.collect::<Vec<_>>(),
        [(THE_FALL as u64, true), (621_191, false)]
    );
    // The provider is asked once, until somebody wants to know it anew.
    let longer = "A stuntman in a hospital tells a girl a story.";
    let long = json!({ "duration_secs": 117 * 60, "plot": longer });
    provider.details(1, long);
    for (again, story) in [("", story), ("?again=true", longer)] {
        let path = of(origins::COMPARE, fall.id) + again;
        let compared: Comparison =
            house.send(Method::GET, &path, nothing()).await?;
        assert_eq!(compared.story.as_deref(), Some(story), "{again}");
    }
    let overview: Overview = house
        .send(Method::GET, &at(origins::OVERVIEW), nothing())
        .await?;
    let newest = overview.newest.iter().map(|one| &*one.title);
    let mut newest: Vec<_> = newest.collect();
    newest.sort_unstable();
    assert_eq!(newest, ["Dune", "Rocky"]);
    assert_eq!((overview.came_today, overview.unclear.len()), (2, 2));
    assert_eq!(overview.waits, None, "it answers");

    // Somebody decides. The source then stands behind the file of this house.
    let wanted = json!({ "tmdb": THE_FALL });
    let _: Value = house
        .send(Method::PUT, &of(origins::OFFER, fall.id), wanted)
        .await?;
    assert_eq!(house.take(origin).await?.added, 1);
    assert_eq!(unclear().await?.len(), 1);
    let about: About = house
        .send(Method::GET, &of(origins::OFFER, fall.id), nothing())
        .await?;
    let library = house.libraries[0];
    let beside = Standing::In {
        library,
        beside_own: true,
    };
    assert_eq!(about.offer.standing, Some(beside));
    assert_eq!(about.minutes, Some(117));
    let here = about.here.context("it is here")?;
    let plays = here.plays.iter().map(|one| one.from.as_deref());
    assert_eq!(here.library, library);
    assert_eq!(plays.collect::<Vec<_>>(), [None, Some("Provider")]);

    // Without its source, only what nothing else plays is away.
    let off = json!({ "enabled": false });
    let _: Value = house.send(Method::PUT, &at(origins::SWITCH), off).await?;
    let overview: Overview = house
        .send(Method::GET, &at(origins::OVERVIEW), nothing())
        .await?;
    let waits = overview.waits.context("it is off")?;
    assert_eq!((waits.films, waits.series), (2, 0));
    let mut away: Vec<_> = waits.titles.iter().map(|one| &*one.title).collect();
    away.sort_unstable();
    assert_eq!(away, ["Dune", "Rocky"]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_correction_leaves_history_where_it_was(pool: PgPool) -> Result<()> {
    let own = "1917 (2019)/1917 (2019).mkv";
    let house = Scanned::open(&pool, &[(Kind::Films, &[own])]).await?;
    house.rest().await?;
    let provider = Provider::start().await;
    provider.films(&[(1, "1917 (2019)", 1, Some(NINETEEN as u64))]);
    let origin = house.connect(&provider).await?;
    let rules = json!([{ "series": false, "library": house.libraries[0] }]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    assert_eq!(house.take(origin).await?.added, 1);
    let film = house.id_of(NINETEEN).await?;
    begin(&pool, film).await?;
    // The disk with the film of this house is away when somebody notices that
    // the provider's is another one.
    sqlx::query(
        "UPDATE ferrex.media_files
         SET is_available = false, tombstoned_at = now()
         WHERE origin_id IS NULL",
    )
    .execute(&pool)
    .await?;
    let offer: Uuid = sqlx::query_scalar("SELECT id FROM ferrex.origin_offers")
        .fetch_one(&pool)
        .await?;
    let path = origins::OFFER.replace("{id}", &origin.to_string());
    let path = path.replace("{offer}", &offer.to_string());
    let wanted = json!({ "tmdb": ROCKY });
    house.send::<()>(Method::PUT, &path, wanted).await?;
    house.take(origin).await?;
    assert_eq!(house.films().await?, [(ROCKY, false)]);
    // Nobody can say which of the two somebody has seen.
    assert_eq!(places_in(&pool).await?, [(film, 600.0)]);
    sqlx::query(
        "UPDATE ferrex.media_files
         SET is_available = true, tombstoned_at = NULL",
    )
    .execute(&pool)
    .await?;
    assert_eq!(house.films().await?, [(ROCKY, false), (NINETEEN, true)]);
    assert_eq!(house.id_of(NINETEEN).await?, film);
    // A provider that changes its mind about the number changes nothing. Who
    // a person says that it is counts as long as it has the same name.
    provider.films(&[(1, "1917 (2019)", 1, Some(BLADE_RUNNER as u64))]);
    assert_eq!(house.take(origin).await?, Taken::default());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn entries_of_one_name_are_decided_one_by_one(
    pool: PgPool,
) -> Result<()> {
    let own = "1917 (2019)/1917 (2019).mkv";
    let house = Scanned::open(&pool, &[(Kind::Films, &[own])]).await?;
    house.rest().await?;
    let provider = Provider::start().await;
    let alike = |key| (key, "Dune (1984)", 1, Some(DUNE as u64));
    provider.films(&[alike(1), alike(2)]);
    let origin = house.connect(&provider).await?;
    let rules = json!([{ "series": false, "library": house.libraries[0] }]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    assert_eq!(house.take(origin).await?.added, 2);
    assert_eq!(house.films().await?, [(DUNE, false), (NINETEEN, true)]);

    let offer: Uuid = sqlx::query_scalar(
        "SELECT id FROM ferrex.origin_offers WHERE key = '2'",
    )
    .fetch_one(&pool)
    .await?;
    let path = origins::OFFER.replace("{id}", &origin.to_string());
    let path = path.replace("{offer}", &offer.to_string());
    let wanted = json!({ "tmdb": DUNE_AGAIN });
    house.send::<()>(Method::PUT, &path, wanted).await?;
    house.take(origin).await?;
    let films = [(DUNE, false), (DUNE_AGAIN, false), (NINETEEN, true)];
    assert_eq!(house.films().await?, films);
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");
    Ok(())
}

/// Everybody's places, by the title that each of them is in.
async fn places_in(pool: &PgPool) -> Result<Vec<(Uuid, f32)>> {
    Ok(sqlx::query_as(
        "SELECT media_uuid, position FROM ferrex.user_watch_progress",
    )
    .fetch_all(pool)
    .await?)
}

/// Somebody is ten minutes into a film.
async fn begin(pool: &PgPool, film: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO ferrex.user_watch_progress
             (user_id, media_uuid, media_type, position, duration,
              last_watched, updated_at)
         SELECT id, $1, 0, 600, 8220, 1, 1 FROM ferrex.users LIMIT 1",
    )
    .bind(film)
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_key_that_means_another_film_takes_nothing_along(
    pool: PgPool,
) -> Result<()> {
    let own = "1917 (2019)/1917 (2019).mkv";
    let house = Scanned::open(&pool, &[(Kind::Films, &[own])]).await?;
    house.rest().await?;
    let provider = Provider::start().await;
    let dune = (1, "Dune (1984)", 1, Some(DUNE as u64));
    provider.films(&[dune]);
    let origin = house.connect(&provider).await?;
    let rules = json!([{ "series": false, "library": house.libraries[0] }]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    assert_eq!(house.take(origin).await?.added, 1);
    let film = house.id_of(DUNE).await?;
    begin(&pool, film).await?;

    // The provider sorts its films anew, and calls another one by the number
    // that this one had. Nobody has seen anything of that.
    provider.films(&[(1, "Rocky (1976)", 1, Some(ROCKY as u64))]);
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            left: 1,
            added: 1,
            ..Taken::default()
        }
    );
    assert_eq!(house.films().await?, [(ROCKY, false), (NINETEEN, true)]);
    assert_eq!(places_in(&pool).await?, [(film, 600.0)]);

    // Then it has the old one under it again, with everybody's place.
    provider.films(&[dune]);
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            left: 1,
            added: 1,
            ..Taken::default()
        }
    );
    assert_eq!(house.films().await?, [(DUNE, false), (NINETEEN, true)]);
    assert_eq!(house.id_of(DUNE).await?, film);
    assert_eq!(places_in(&pool).await?, [(film, 600.0)]);
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_provider_that_counts_anew_moves_nobody(pool: PgPool) -> Result<()> {
    let own = "Lantern Street (1998)/Season 01/Lantern Street S01E01.mkv";
    let house = Scanned::open(&pool, &[(Kind::Series, &[own])]).await?;
    house.rest().await?;
    let provider = Provider::start().await;
    provider.series(&[(9, "Harbour Lights (1974)")]);
    provider.episodes(9, &[(91, 1, 1), (92, 1, 2)]);
    let origin = house.connect(&provider).await?;
    let rules = json!([{ "series": true, "library": house.libraries[0] }]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    assert_eq!(house.take(origin).await?.added, 2);
    // Every episode with its file, and the key that the provider has for it.
    let episodes = async || -> Result<(Vec<(Uuid, Uuid)>, Vec<String>)> {
        let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT episode.id, file.id, offer.key
             FROM ferrex.episode_references episode
             JOIN ferrex.series show ON show.id = episode.series_id
             JOIN ferrex.media_files file ON file.id = episode.file_id
             JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
             WHERE show.title = 'Harbour Lights' AND file.is_available
             ORDER BY episode.episode_number",
        )
        .fetch_all(&pool)
        .await?;
        let split = |(episode, file, key)| ((episode, file), key);
        Ok(rows.into_iter().map(split).unzip())
    };
    let (known, keys) = episodes().await?;
    assert_eq!(keys, ["91", "92"]);

    // It had them the wrong way round. Whoever was in the middle of one is
    // still in the middle of that one.
    provider.episodes(9, &[(91, 1, 2), (92, 1, 1)]);
    sqlx::query(
        "UPDATE ferrex.origin_offers SET episodes_at = NULL
         WHERE kind = 'series'",
    )
    .execute(&pool)
    .await?;
    house.take(origin).await?;
    let now = (known, vec!["92".to_owned(), "91".to_owned()]);
    assert_eq!(episodes().await?, now);
    assert_eq!(house.take(origin).await?, Taken::default(), "all is done");

    // An answer without episodes is a fault, and takes none of them away.
    provider.episodes(9, &[]);
    sqlx::query(
        "UPDATE ferrex.origin_offers SET episodes_at = NULL
         WHERE kind = 'series'",
    )
    .execute(&pool)
    .await?;
    let taken = house.take(origin).await?;
    assert_eq!(
        taken,
        Taken {
            failed: 1,
            ..Taken::default()
        }
    );
    assert_eq!(episodes().await?, now);

    // A series that was away for a day comes back with all of them, although
    // the provider has changed nothing about it.
    provider.episodes(9, &[(91, 1, 2), (92, 1, 1)]);
    provider.series(&[]);
    assert_eq!(house.take(origin).await?.left, 2);
    assert_eq!(episodes().await?, (vec![], vec![]));
    provider.series(&[(9, "Harbour Lights (1974)")]);
    assert_eq!(house.take(origin).await?.added, 2);
    assert_eq!(episodes().await?, now);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_library_can_do_without_a_folder(pool: PgPool) -> Result<()> {
    let mut house = Scanned::open(&pool, &[]).await?;
    let refused = house.without_folder("Olive").await;
    let refused = refused.expect_err("nothing could ever be in it");
    let refused = refused.to_string();
    assert!(refused.contains("Choose at least one folder"), "{refused}");

    let provider = Provider::start().await;
    provider.films(&[(1, "Dune (1984)", 1, Some(DUNE as u64))]);
    let origin = house.connect(&provider).await?;
    let library = house.without_folder("Olive").await?.id;
    house.libraries.push(library);
    let rules = json!([{ "series": false, "library": library }]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules.clone()).await?;
    assert_eq!(house.take(origin).await?.added, 1);
    let film = house.id_of(DUNE).await?;

    // A scan has nothing to look into, and takes nothing away.
    house.scan().await?;
    let mut ended = Vec::new();
    for _ in 0..100 {
        let all: Libraries = house.console.get(LIBRARIES).await;
        let one = &all.all[0];
        if one.scan.is_none() && !one.ended.is_empty() {
            ended = one.ended.iter().map(|scan| scan.how).collect();
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert!(ended.contains(&How::Done), "{ended:?}");
    assert!(!ended.contains(&How::Failed), "{ended:?}");
    assert_eq!(house.films().await?, [(DUNE, false)]);

    // Another one is not taken for it once it is gone. Under the old name it
    // is the same again, with the same titles.
    let path = LIBRARY.replace("{id}", &library.to_string());
    let _: Value = house.send(Method::DELETE, &path, json!(null)).await?;
    assert_eq!(house.films().await?, []);
    assert_ne!(house.without_folder("Bob").await?.id, library);
    assert_eq!(house.without_folder("Olive").await?.id, library);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    assert_eq!(house.take(origin).await?.added, 1);
    assert_eq!(house.id_of(DUNE).await?, film);
    Ok(())
}

/// Waits until something is so. If it never is, `what` tells what that was.
async fn until(what: &str, so: impl AsyncFn() -> Result<bool>) -> Result<()> {
    for _ in 0..1200 {
        if so().await? {
            return Ok(());
        }
        sleep(Duration::from_millis(50)).await;
    }
    bail!("not even after a minute: {what}")
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_somebody_decides_comes_before_all_the_rest(
    pool: PgPool,
) -> Result<()> {
    let house = Scanned::open(
        &pool,
        &[(Kind::Films, &["1917 (2019)/1917 (2019).mkv"])],
    )
    .await?;
    house.rest().await?;
    let provider = Provider::start().await;
    let film = |key: u32, name: &'static str, section: u32, tmdb: i64| {
        (key, name, section, Some(tmdb as u64))
    };
    let mut films = vec![
        film(1, "Dune (1984)", 1, DUNE),
        film(2, "Blade Runner (1982)", 1, BLADE_RUNNER),
        film(3, "Arrival (2016)", 1, ARRIVAL),
        film(4, "Rocky (1976)", 2, ROCKY),
    ];
    provider.films(&films);
    let origin = house.connect(&provider).await?;
    assert_eq!(house.take(origin).await?, Taken::default(), "no rules yet");
    let offer: Uuid = sqlx::query_scalar(
        "SELECT id FROM ferrex.origin_offers WHERE key = '4'",
    )
    .fetch_one(&pool)
    .await?;
    let put = async |path: &str, what: Value| -> Result<()> {
        let path = path.replace("{id}", &origin.to_string());
        let path = path.replace("{offer}", &offer.to_string());
        let _: Value = house.send(Method::PUT, &path, what).await?;
        Ok(())
    };
    // Films in the order in which somebody first asked TMDB about them.
    let asked = || {
        let all = house.tmdb.asked.lock().unwrap();
        let films = all.iter().filter_map(|one| one.strip_prefix("/movie/"));
        let mut order: Vec<i64> = Vec::new();
        for film in films.filter_map(|one| one.parse().ok()) {
            if !order.contains(&film) {
                order.push(film);
            }
        }
        order
    };
    assert_eq!(asked(), [NINETEEN], "this server has it itself");
    let stop = CancellationToken::new();
    let _ends = stop.clone().drop_guard();
    tokio::spawn(watch(house.console.state.clone(), stop.clone()));

    // A rule takes three films, and any of them can be the first. Nobody has
    // answered about that one yet when somebody picks another film.
    let silence = house.tmdb.silence.lock().await;
    let rule = json!({
        "series": false, "library": house.libraries[0], "sections": ["1"],
    });
    put(origins::RULES, json!([rule])).await?;
    until("somebody asks about the first film", async || {
        Ok(asked().len() == 2)
    })
    .await?;
    put(origins::OFFER, json!({ "take": true })).await?;
    drop(silence);
    let all = [BLADE_RUNNER, DUNE, ROCKY, ARRIVAL].map(|film| (film, false));
    let all = [&all[..], &[(NINETEEN, true)]].concat();
    until("all films are there", async || {
        Ok(house.films().await? == all)
    })
    .await?;
    let order = asked();
    assert_eq!(order.len(), 5, "{order:?}");
    assert_eq!(order[2], ROCKY, "only the first was on its way: {order:?}");

    // The rule brings in two more. Then nobody wants any of them, and the one
    // that nobody has asked about yet does not come first and go again.
    films.push(film(5, "The Fall (2006)", 1, THE_FALL));
    films.push(film(6, "Blade Runner 2049 (2017)", 1, BLADE_RUNNER_2049));
    provider.films(&films);
    let silence = house.tmdb.silence.lock().await;
    house.console.state.origins().refresh(origin, &stop);
    until("somebody asks about the next film", async || {
        Ok(asked().len() == 6)
    })
    .await?;
    put(origins::RULES, json!([])).await?;
    drop(silence);
    let picked = [(ROCKY, false), (NINETEEN, true)];
    until("the others are gone", async || {
        Ok(house.films().await? == picked)
    })
    .await?;
    assert_eq!(asked().len(), 6, "{:?}", asked());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_that_breaks_off_keeps_no_other_one_away(
    pool: PgPool,
) -> Result<()> {
    let house = Scanned::open(
        &pool,
        &[
            (Kind::Films, &["1917 (2019)/1917 (2019).mkv"]),
            (
                Kind::Series,
                &["The Office (2005)/Season 01/The Office S01E01.mkv"],
            ),
        ],
    )
    .await?;
    house.rest().await?;
    let provider = Provider::start().await;
    provider.films(&[
        (1, "Nothing Like This (1999)", 1, None),
        (2, "Nobody Knows This (2001)", 1, None),
    ]);
    provider
        .series(&[(8, "Lantern Street (1998)"), (9, "Harbour Lights (1974)")]);
    provider.episodes(8, &[(81, 1, 1)]);
    provider.episodes(9, &[(91, 1, 1), (92, 1, 2)]);
    provider.breaks_at(1);
    provider.breaks_at(8);
    let origin = house.connect(&provider).await?;
    let rules = json!([
        { "series": false, "library": house.libraries[0] },
        { "series": true, "library": house.libraries[1] },
    ]);
    let path = origins::RULES.replace("{id}", &origin.to_string());
    let _: Value = house.send(Method::PUT, &path, rules).await?;
    let taken = Taken {
        added: 2,
        doubtful: 2,
        failed: 1,
        ..Taken::default()
    };
    assert_eq!(house.take(origin).await?, taken);
    let closer: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.origin_offers WHERE evidence IS NOT NULL",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(closer, 2, "somebody has looked at both films");
    let trouble = async || -> Result<Option<String>> {
        let all: Vec<Origin> = house
            .send(Method::GET, origins::ORIGINS, json!(null))
            .await?;
        let one = all.into_iter().next().context("it is gone")?;
        Ok(one.trouble.map(|trouble| trouble.code))
    };
    assert_eq!(trouble().await?, None, "the provider itself is fine");

    // It gets some time before somebody asks for these again.
    let before = provider.asked().len();
    let round = async || {
        let stop = CancellationToken::new();
        round(&house.console.state, origin, &stop).await
    };
    assert_eq!(round().await?, Taken::default());
    assert_eq!(provider.asked().len(), before);

    // If it does not answer at all, the title is not the matter.
    sqlx::query("UPDATE ferrex.origin_offers SET episodes_at = NULL")
        .execute(&pool)
        .await?;
    provider.go_down(true);
    assert_eq!(round().await?, Taken::default());
    assert_eq!(trouble().await?.as_deref(), Some("source-offline"));
    Ok(())
}
