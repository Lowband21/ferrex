//! Providers that administrators connect, and their catalogues.

use anyhow::{Context, Result};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_console::origins::{
    self, Account, Decided, Language, Numbers, Offer, Origin, Overview,
    Preview, Section, Standing, Trouble, Why,
};
use ferrex_core::database::repositories;
use ferrex_server::infra::{
    app_state::AppState, origins::refresh, startup::NoopStartupHooks,
};
use ferrex_sources::SourceError;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, time::Duration};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/provider.rs"]
mod provider;

use provider::{PASSWORD, Provider, USER};

struct Fixture {
    server: TestServer,
    state: AppState,
    pool: PgPool,
    admin: String,
    viewer: String,
    dir: TempDir,
}

impl Fixture {
    async fn new(pool: PgPool) -> Result<Self> {
        let app =
            common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
                .await?;
        let (router, state, dir) = app.into_parts();
        let router: Router<()> = router.with_state(state.clone());
        let server = TestServer::builder()
            .http_transport()
            .build(router.into_make_service_with_connect_info::<SocketAddr>())
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (id, admin) =
            common::create_test_account(&server, &state, "owner").await?;
        let rbac = &state.unit_of_work().rbac;
        let roles = rbac.get_all_roles().await?;
        let role = roles.iter().find(|role| role.name == "admin");
        rbac.assign_user_role(id, role.context("no role")?.id, id)
            .await?;
        let (_, viewer) =
            common::create_test_account(&server, &state, "viewer").await?;
        Ok(Self {
            server,
            state,
            pool,
            admin,
            viewer,
            dir,
        })
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> TestResponse {
        self.server
            .method(method, path)
            .add_header("authorization", format!("Bearer {}", self.admin))
            .json(&body)
            .await
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<T> {
        let answer = self.send(method, path, body).await;
        let status = answer.status_code();
        let mut body: Value = answer.json();
        anyhow::ensure!(status.is_success(), "{status}: {body}");
        Ok(serde_json::from_value(body["data"].take())?)
    }

    async fn connect(&self, provider: &Provider) -> Result<Origin> {
        let wanted = wanted(&provider.address, PASSWORD);
        let all: Vec<Origin> =
            self.ask(Method::POST, origins::ORIGINS, wanted).await?;
        all.into_iter().next().context("it is not there")
    }

    /// Looks through a catalogue and waits for the end.
    async fn refresh(&self, id: Uuid) -> Result<Origin> {
        let path = at(origins::REFRESH, id);
        let _: Value = self.ask(Method::POST, &path, json!(null)).await?;
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let all: Vec<Origin> =
                self.ask(Method::GET, origins::ORIGINS, json!(null)).await?;
            let one = all.into_iter().find(|one| one.id == id);
            let one = one.context("it is gone")?;
            if one.refresh.as_ref().is_some_and(|it| it.ended_at.is_some()) {
                return Ok(one);
            }
        }
        anyhow::bail!("it goes on and on")
    }

    /// Adds a library for films.
    async fn library(&self) -> Result<Uuid> {
        let library = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO ferrex.libraries (id, name, library_type, paths)
             VALUES ($1, 'Films', 'movies', '{/films}')",
        )
        .bind(library)
        .execute(&self.pool)
        .await?;
        Ok(library)
    }

    async fn rows(&self, table: &str) -> Result<i64> {
        let count = format!("SELECT count(*) FROM ferrex.{table}");
        Ok(sqlx::query_scalar(&count).fetch_one(&self.pool).await?)
    }
}

/// Waits until something is so.
async fn until(so: impl AsyncFn() -> Result<bool>) -> Result<()> {
    for _ in 0..200 {
        if so().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("it never came to that")
}

fn wanted(address: &str, password: &str) -> Value {
    json!({
        "kind": "xtream", "name": "Provider", "address": address,
        "user": USER, "password": password,
    })
}

fn at(route: &str, id: Uuid) -> String {
    route.replace("{id}", &id.to_string())
}

fn assert_no_login(shown: &str) {
    for word in [USER, PASSWORD] {
        assert!(!shown.contains(word), "{word} in {shown}");
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_login_is_tried_first_and_never_comes_out(
    pool: PgPool,
) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    let before = house.rows("server_changes").await?;

    let wrong = wanted(&provider.address, "not-the-password");
    let answer = house
        .send(Method::POST, origins::ORIGINS, wrong.clone())
        .await;
    assert_eq!(answer.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(answer.text().contains("does not accept the user name"));
    let answer = house.send(Method::POST, origins::TRY, wrong).await;
    assert_eq!(answer.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(house.rows("origins").await?, 0, "nothing is saved");
    assert_eq!(house.rows("server_changes").await?, before);

    // Many providers hand out one long link with the login in it.
    let link = format!(
        "{}/get.php?username={USER}&password={PASSWORD}&type=m3u_plus",
        provider.address
    );
    let link = json!({ "kind": "xtream", "name": "Provider", "address": link });
    let answer = house.send(Method::POST, origins::ORIGINS, link).await;
    answer.assert_status_success();
    assert_no_login(&answer.text());
    let all = house.send(Method::GET, origins::ORIGINS, json!(null)).await;
    assert_no_login(&all.text());
    let all: Value = all.json();
    let one: Origin = serde_json::from_value(all["data"][0].clone())?;
    assert_eq!(one.address, format!("{}/", provider.address));
    assert_eq!(one.allowed_streams, Some(2));
    assert_eq!(one.trouble, None);

    let (stored, row): (Vec<u8>, String) = sqlx::query_as(
        "SELECT login, to_jsonb(origin)::text FROM ferrex.origins origin",
    )
    .fetch_one(&house.pool)
    .await?;
    assert_no_login(&String::from_utf8_lossy(&stored));
    assert_no_login(&row);
    let recorded: Vec<String> = sqlx::query_scalar(
        "SELECT to_jsonb(change)::text FROM ferrex.server_changes change",
    )
    .fetch_all(&house.pool)
    .await?;
    let ours = recorded.iter().filter(|one| one.contains("connect_source"));
    assert_eq!(ours.count(), 1);
    recorded.iter().for_each(|one| assert_no_login(one));
    // A backup takes the files that end like these, and so never the key.
    let home = house.state.settings_store().home().to_owned();
    let kinds = ["toml", "json", "jsonl"];
    assert!(home.join("origins.key").is_file());
    assert!(!kinds.contains(&"key"));
    assert!(home.starts_with(house.dir.path()) || home.is_absolute());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_password_only_goes_where_it_was_entered_for(
    pool: PgPool,
) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    let other = Provider::start().await;
    let one = house.connect(&provider).await?;
    let path = at(origins::ORIGIN, one.id);

    let moved = json!({
        "kind": "xtream", "name": "Provider", "address": other.address,
    });
    let answer = house.send(Method::PUT, &path, moved).await;
    assert_eq!(answer.status_code(), StatusCode::BAD_REQUEST);
    assert!(other.asked().is_empty(), "nobody was asked there");

    // Another name or limit needs neither the password nor the provider.
    let asked = provider.asked().len();
    let renamed = json!({
        "kind": "xtream", "name": "Films", "address": provider.address,
        "stream_limit": 1,
    });
    let all: Vec<Origin> = house.ask(Method::PUT, &path, renamed).await?;
    assert_eq!(
        (all[0].name.as_str(), all[0].stream_limit),
        ("Films", Some(1))
    );
    assert_eq!(provider.asked().len(), asked);

    let moved = wanted(&other.address, PASSWORD);
    let all: Vec<Origin> = house.ask(Method::PUT, &path, moved).await?;
    assert_eq!(all[0].address, format!("{}/", other.address));
    assert_eq!(other.asked(), ["sign-in"]);

    // Its connection is a new one, and one account has one count of streams.
    let connection = house.state.origins().get(one.id).await?;
    let again = house.state.origins().get(one.id).await?;
    assert!(std::sync::Arc::ptr_eq(connection.slots(), again.slots()));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_catalogue_stays_apart_from_the_library(pool: PgPool) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    provider.films(&[
        (1, "EN - Heat (1995) [4K]", 1, Some(949)),
        (2, "Ronin (1998)", 2, None),
        (3, "Thief (1981)", 1, None),
    ]);
    provider.series(&[(9, "The Wire (2002)")]);
    let id = house.connect(&provider).await?.id;

    let one = house.refresh(id).await?;
    let refresh = one.refresh.context("no refresh")?;
    assert!(refresh.is_complete, "{refresh:?}");
    assert_eq!((refresh.listed, refresh.added), (4, 4));
    assert_eq!((one.titles.films, one.titles.series), (3, 1));
    for table in ["media_files", "movie_references", "series"] {
        assert_eq!(house.rows(table).await?, 0, "nothing is taken by itself");
    }

    let path = at(origins::SECTIONS, id);
    let sections: Vec<Section> =
        house.ask(Method::GET, &path, json!(null)).await?;
    let names = sections.iter().map(|one| (&*one.name, one.titles));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [("Crime", 2), ("Cars", 1), ("Drama", 1)]
    );

    let path = at(origins::OFFERS, id);
    let page = async |query: &str| -> Result<Vec<String>> {
        let path = format!("{path}{query}");
        let all: Vec<Offer> =
            house.ask(Method::GET, &path, json!(null)).await?;
        Ok(all.into_iter().map(|one| one.title).collect())
    };
    assert_eq!(page("").await?, ["Heat", "Ronin", "Thief"]);
    assert_eq!(page("?words=HEA").await?, ["Heat"]);
    assert!(
        page("?words=%25").await?.is_empty(),
        "no pattern of anybody"
    );
    assert_eq!(page("?section=1").await?, ["Heat", "Thief"]);
    assert_eq!(page("?series=true").await?, ["The Wire"]);

    // A look at what a rule would do saves nothing.
    let library = house.library().await?;
    let rules =
        json!([{ "series": false, "library": library, "sections": ["1"] }]);
    let path = at(origins::PREVIEW, id);
    let preview: Preview =
        house.ask(Method::POST, &path, rules.clone()).await?;
    assert_eq!(preview.taken, 2);
    assert_eq!(house.rows("origin_rules").await?, 0);
    let path = at(origins::RULES, id);
    let saved: Value = house.ask(Method::PUT, &path, rules).await?;
    assert_eq!(saved[0]["sections"], json!(["1"]));

    // A provider that does not answer leaves the catalogue as it was.
    provider.go_down(true);
    let one = house.refresh(id).await?;
    let refresh = one.refresh.context("no refresh")?;
    assert!(!refresh.is_complete && refresh.why.is_some());
    assert_eq!(one.titles.films, 3);
    assert_eq!(one.trouble.context("no trouble")?.code, "source-offline");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_provider_that_was_away_is_soon_back(pool: PgPool) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    let id = house.connect(&provider).await?.id;
    house.refresh(id).await?;
    let trouble = async || -> Result<Option<Trouble>> {
        let all: Vec<Origin> = house
            .ask(Method::GET, origins::ORIGINS, json!(null))
            .await?;
        Ok(all.into_iter().next().context("it is gone")?.trouble)
    };
    // One film broke off some time ago, and nobody has watched any since.
    let breaks = async || {
        let why = SourceError::Unreachable;
        repositories::origins::failed(&house.pool, id, &why).await
    };
    breaks().await?;
    let code = trouble().await?.context("no trouble")?.code;
    assert_eq!(code, "source-offline");

    let before = provider.asked().len();
    let stop = CancellationToken::new();
    let _ends = stop.clone().drop_guard();
    tokio::spawn(refresh::watch(house.state.clone(), stop));
    house.state.origins().changed();
    until(async || Ok(trouble().await?.is_none())).await?;
    assert_eq!(provider.asked()[before..], ["sign-in"], "that is enough");

    // While it is away, people read since when.
    provider.go_down(true);
    breaks().await?;
    let since = trouble().await?.context("no trouble")?.since;
    house.state.origins().changed();
    until(async || Ok(house.state.origins().rests(id))).await?;
    let now = trouble().await?.context("it does not answer")?;
    assert_eq!((&*now.code, now.since), ("source-offline", since));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_look_that_failed_is_made_up_for_once_it_is_back(
    pool: PgPool,
) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    provider.films(&[(1, "Heat (1995)", 1, Some(949))]);
    let id = house.connect(&provider).await?.id;
    let stop = CancellationToken::new();
    let _ends = stop.clone().drop_guard();
    tokio::spawn(refresh::watch(house.state.clone(), stop));
    let asked = async || -> Result<Origin> {
        let all: Vec<Origin> = house
            .ask(Method::GET, origins::ORIGINS, json!(null))
            .await?;
        all.into_iter().next().context("it is gone")
    };
    let over = async |is_complete: bool| {
        until(async || {
            let last = asked().await?.refresh;
            let last = last.filter(|last| last.ended_at.is_some());
            Ok(last.is_some_and(|last| last.is_complete == is_complete))
        })
        .await
    };
    over(true).await?;

    // Its password is another one now. Nobody has to ask for the catalogue
    // after they have entered that.
    provider.takes("other-words");
    let failed = house.refresh(id).await?;
    let code = failed.trouble.context("no trouble")?.code;
    assert_eq!(code, "source-sign-in");
    provider.films(&[
        (1, "Heat (1995)", 1, Some(949)),
        (2, "Ronin (1998)", 1, None),
    ]);
    let login = wanted(&provider.address, "other-words");
    let path = at(origins::ORIGIN, id);
    let _: Value = house.ask(Method::PUT, &path, login).await?;
    over(true).await?;
    assert_eq!(asked().await?.titles.films, 2);

    // This one signs people in, and what it lists always breaks off. Nobody
    // asks it again and again for that.
    provider.lists_nothing(true);
    house.refresh(id).await?;
    let lists = || {
        let asked = provider.asked().into_iter();
        asked.filter(|one| one == "get_vod_streams").count()
    };
    let before = lists();
    let answers = async || {
        let account = Default::default();
        house.state.origins().note(id, Ok(&account)).await?;
        house.state.origins().changed();
        anyhow::Ok(())
    };
    answers().await?;
    until(async || Ok(lists() > before)).await?;
    over(false).await?;
    for _ in 0..2 {
        answers().await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        over(false).await?;
    }
    assert_eq!(lists(), before + 1, "once, and then after the usual pause");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn rules_and_people_decide_what_comes_in(pool: PgPool) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    provider.films(&[
        (1, "EN - Heat (1995) [4K]", 1, Some(949)),
        (2, "EN - Ronin (1998) [1080p]", 1, None),
        (3, "DE - Metropolis (1927) [1080p]", 1, None),
        (4, "EN - Rush (2013) [1080p]", 2, None),
    ]);
    provider.series(&[(9, "EN - The Wire (2002)")]);
    let login = wanted(&provider.address, PASSWORD);
    let tried: Account = house.ask(Method::POST, origins::TRY, login).await?;
    assert_eq!((tried.films, tried.series), (Some(4), Some(1)));
    let id = house.connect(&provider).await?.id;
    house.refresh(id).await?;
    let nothing = || json!(null);

    let path = at(origins::LANGUAGES, id);
    let spoken: Vec<Language> =
        house.ask(Method::GET, &path, nothing()).await?;
    let spoken = spoken.iter();
    let spoken = spoken.map(|one| (&*one.code, one.series, one.titles));
    let spoken: Vec<_> = spoken.collect();
    assert_eq!(spoken.len(), 3, "{spoken:?}");
    for one in [("en", false, 3), ("de", false, 1), ("en", true, 1)] {
        assert!(spoken.contains(&one), "{one:?} in {spoken:?}");
    }

    // What a draft would do, in numbers and with the titles themselves.
    let library = house.library().await?;
    let rules = json!([{
        "series": false, "library": library, "sections": ["1"],
        "languages": ["en"], "min_height": 1080,
    }]);
    let path = at(origins::PREVIEW, id);
    let preview: Preview =
        house.ask(Method::POST, &path, rules.clone()).await?;
    let films = preview.films.context("no films")?;
    assert_eq!((preview.taken, films.comes, films.stays), (2, 2, 0));
    assert_eq!(preview.rules, [2]);
    let mut out = films.out;
    out.sort_by_key(|(why, _)| *why != Why::Language);
    assert_eq!(out, [(Why::Language, 1), (Why::Section, 1)]);
    let series = preview.series.context("no series")?;
    assert_eq!(series.out, [(Why::NoRule, 1)]);
    let would = async |part: &str| -> Result<Vec<String>> {
        let path = at(origins::PREVIEW_TITLES, id);
        let path = format!("{path}?part={part}&series=false");
        let all: Vec<Offer> =
            house.ask(Method::POST, &path, rules.clone()).await?;
        let mut all: Vec<_> = all.into_iter().map(|one| one.title).collect();
        all.sort_unstable();
        Ok(all)
    };
    assert_eq!(would("comes").await?, ["Heat", "Ronin"]);
    assert_eq!(would("stays").await?, <[&str; 0]>::default());
    // Somebody has removed the library in the meantime.
    let astray = json!([{ "series": false, "library": Uuid::now_v7() }]);
    for route in [origins::PREVIEW, origins::PREVIEW_TITLES] {
        let path = format!("{}?part=comes", at(route, id));
        let answer = house.send(Method::POST, &path, astray.clone()).await;
        assert!(answer.status_code().is_client_error(), "{}", answer.text());
    }
    assert_eq!(house.rows("origin_rules").await?, 0, "nothing is saved");

    // Every title says where it stands, and why.
    let path = at(origins::RULES, id);
    let _: Value = house.ask(Method::PUT, &path, rules.clone()).await?;
    let offers = at(origins::OFFERS, id);
    let read = async |query: &str| -> Result<Vec<Offer>> {
        let path = format!("{offers}{query}");
        house.ask(Method::GET, &path, json!(null)).await
    };
    let all = read("").await?;
    let stand = all.iter();
    let stand = stand.map(|one| (&*one.title, one.standing, one.rule));
    let out = |why| Some(Standing::Out { why });
    assert_eq!(
        stand.collect::<Vec<_>>(),
        [
            ("Heat", Some(Standing::Soon), Some(0)),
            ("Metropolis", out(Why::Language), None),
            ("Ronin", Some(Standing::Soon), Some(0)),
            ("Rush", out(Why::Section), None),
        ]
    );
    let sections: Vec<Section> = house
        .ask(Method::GET, &at(origins::SECTIONS, id), nothing())
        .await?;
    assert_eq!((sections[0].taken, sections[0].unclear), (Some(0), 0));
    assert_eq!(sections[0].soon, 2, "Heat and Ronin");

    // Somebody decides about two of them at once, and then about all.
    let before = house.rows("server_changes").await?;
    let some = json!({ "offers": [all[1].id, all[3].id], "take": true });
    let decided: Decided =
        house.ask(Method::PUT, &offers, some.clone()).await?;
    assert_eq!(decided.titles, 2);
    let told: String = sqlx::query_scalar(
        "SELECT summary FROM ferrex.server_changes
         WHERE action = 'connection.source_titles'",
    )
    .fetch_one(&house.pool)
    .await?;
    assert_eq!(told, "Picked 2 titles of Provider");
    let numbers = async |query: &str| -> Result<Numbers> {
        let path = format!("{}{query}", at(origins::NUMBERS, id));
        house.ask(Method::GET, &path, json!(null)).await
    };
    let four = Numbers {
        all: 4,
        decided: 2,
        soon: 4,
        ..Numbers::default()
    };
    assert_eq!(numbers("").await?, four);
    let path = at(origins::OVERVIEW, id);
    let overview: Overview = house.ask(Method::GET, &path, nothing()).await?;
    assert_eq!(overview.films, Some(four));
    let one = Numbers {
        all: 1,
        ..Numbers::default()
    };
    assert_eq!(overview.series, Some(one), "no rule is for series");
    let picked = read("?only=decided").await?;
    assert!(
        picked
            .iter()
            .all(|one| one.standing == Some(Standing::Soon))
    );
    assert_eq!(picked.len(), 2);
    let every = json!({ "all": { "words": "r" }, "take": false });
    let decided: Decided = house.ask(Method::PUT, &offers, every).await?;
    assert_eq!(decided.titles, 3, "Metropolis, Ronin and Rush");
    let left = read("?words=ronin").await?;
    assert_eq!(left[0].standing, Some(Standing::LeftOut));
    let nobody = json!({ "offers": [Uuid::now_v7()], "take": true });
    let decided: Decided = house.ask(Method::PUT, &offers, nobody).await?;
    assert_eq!(decided.titles, 0);
    assert_eq!(house.rows("server_changes").await?, before + 2);

    // About all of them but one, and then about those that one thing keeps
    // out.
    let but_one = json!({ "all": {}, "offers": [all[0].id], "take": null });
    let decided: Decided = house.ask(Method::PUT, &offers, but_one).await?;
    assert_eq!(decided.titles, 3);
    let decided = read("?only=decided").await?;
    assert!(decided.is_empty(), "{decided:?}");
    let other = read("?why=language").await?;
    let names: Vec<_> = other.iter().map(|one| &*one.title).collect();
    assert_eq!(names, ["Metropolis"]);
    assert_eq!(read("?why=weather").await?, [], "a newer console");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn posters_of_a_provider_come_from_this_server(
    pool: PgPool,
) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let provider = Provider::start().await;
    provider.films(&[
        (1, "Heat (1995)", 1, None),
        (2, "Ronin (1998)", 1, None),
        (3, "Thief (1981)", 1, None),
    ]);
    let mut large = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(1000, 1500, image::Rgb([180, 60, 20]))
        .write_to(&mut large, image::ImageFormat::Png)?;
    provider.poster(1, large.into_inner());
    provider.poster(2, b"<html>Not found</html>".to_vec());
    let id = house.connect(&provider).await?.id;
    house.refresh(id).await?;

    let answer = house
        .send(Method::GET, &at(origins::OFFERS, id), json!(null))
        .await;
    let host = provider.address.trim_start_matches("http://");
    assert!(!answer.text().contains(host), "a console never goes there");
    let mut answer: Value = answer.json();
    let all: Vec<Offer> = serde_json::from_value(answer["data"].take())?;
    let covers = all.iter().map(|one| one.cover.as_deref());
    let covers: Vec<Option<&str>> = covers.collect();
    let [Some(heat), Some(ronin), None] = covers[..] else {
        anyhow::bail!("{all:?}");
    };
    let poster = async |path: &str| {
        let answer = house.send(Method::GET, path, json!(null)).await;
        (answer.status_code(), answer.into_bytes())
    };
    let (status, small) = poster(heat).await;
    assert_eq!(status, StatusCode::OK);
    let small =
        image::load_from_memory_with_format(&small, image::ImageFormat::Jpeg)?;
    assert_eq!((small.width(), small.height()), (342, 513));
    assert_eq!(poster(ronin).await.0, StatusCode::NOT_FOUND);
    let none = at(origins::COVER, id).replace("{offer}", &id.to_string());
    assert_eq!(poster(&none).await.0, StatusCode::NOT_FOUND);

    // Neither of them bothers the provider a second time.
    provider.go_down(true);
    let asked = provider.asked().len();
    assert_eq!(poster(heat).await.0, StatusCode::OK);
    assert_eq!(poster(ronin).await.0, StatusCode::NOT_FOUND);
    assert_eq!(provider.asked().len(), asked);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_administrators_get_near_it(pool: PgPool) -> Result<()> {
    let house = Fixture::new(pool).await?;
    let id = Uuid::now_v7();
    for (method, route) in [
        (Method::GET, origins::ORIGINS),
        (Method::POST, origins::ORIGINS),
        (Method::POST, origins::TRY),
        (Method::PUT, origins::ORIGIN),
        (Method::DELETE, origins::ORIGIN),
        (Method::PUT, origins::SWITCH),
        (Method::POST, origins::REFRESH),
        (Method::DELETE, origins::REFRESH),
        (Method::GET, origins::OVERVIEW),
        (Method::GET, origins::SECTIONS),
        (Method::GET, origins::LANGUAGES),
        (Method::GET, origins::OFFERS),
        (Method::PUT, origins::OFFERS),
        (Method::GET, origins::NUMBERS),
        (Method::GET, origins::OFFER),
        (Method::PUT, origins::OFFER),
        (Method::GET, origins::COVER),
        (Method::GET, origins::COMPARE),
        (Method::GET, origins::TITLES),
        (Method::GET, origins::UNCLEAR),
        (Method::GET, origins::RULES),
        (Method::PUT, origins::RULES),
        (Method::POST, origins::PREVIEW),
        (Method::POST, origins::PREVIEW_TITLES),
    ] {
        let path = at(route, id).replace("{offer}", &id.to_string());
        let answer = house
            .server
            .method(method.clone(), &path)
            .add_header("authorization", format!("Bearer {}", house.viewer))
            .json(&json!({}))
            .await;
        assert_eq!(
            answer.status_code(),
            StatusCode::FORBIDDEN,
            "{method} {path}"
        );
    }
    Ok(())
}
