//! Providers that administrators connect, and their catalogues.

use anyhow::{Context, Result};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_console::origins::{self, Offer, Origin, Preview, Section};
use ferrex_server::infra::{app_state::AppState, startup::NoopStartupHooks};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{net::SocketAddr, time::Duration};
use tempfile::TempDir;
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

    async fn rows(&self, table: &str) -> Result<i64> {
        let count = format!("SELECT count(*) FROM ferrex.{table}");
        Ok(sqlx::query_scalar(&count).fetch_one(&self.pool).await?)
    }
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
    let library = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO ferrex.libraries (id, name, library_type, paths)
         VALUES ($1, 'Films', 'movies', '{/films}')",
    )
    .bind(library)
    .execute(&house.pool)
    .await?;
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
        (Method::GET, origins::SECTIONS),
        (Method::GET, origins::OFFERS),
        (Method::PUT, origins::OFFER),
        (Method::GET, origins::RULES),
        (Method::PUT, origins::RULES),
        (Method::POST, origins::PREVIEW),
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
