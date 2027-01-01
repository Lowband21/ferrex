//! Two servers that belong to different people, each with its own database and
//! key. One shares a film with the other, over a real direct connection.

use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    http::{Method, StatusCode},
};
use axum_test::{TestResponse, TestServer};
use ferrex_connect::{Bridge, SecretKey};
use ferrex_console::{
    origins::{self, Origin, Section},
    shares::{
        self, Asking, Choice, Collection, Invited, Seen, Share, Stage, Title,
        Use,
    },
};
use ferrex_core::database::repositories::shares as shared;
use ferrex_server::infra::{
    app_state::AppState, direct_connect::DirectListener, direct_identity,
    http_app::create_app, origins::take::round, shares::Invitation,
    startup::NoopStartupHooks,
};
use ferrex_sources::{
    SourceError,
    peer::{Join, Peer},
    provider::{Item, ItemKind, Part, Provider},
};
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool, postgres::PgPoolOptions};
use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

const DUNE: i64 = 841;

/// A server, somebody who looks after it and somebody who only watches.
struct House {
    server: TestServer,
    address: String,
    state: AppState,
    pool: PgPool,
    admin: String,
    viewer: (Uuid, String),
    films: Uuid,
    dir: TempDir,
}

impl House {
    async fn open(pool: PgPool, viewer: &str) -> Result<Self> {
        let app =
            common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
                .await?;
        let (router, state, dir) = app.into_parts();
        let router: Router<()> = router.with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}", listener.local_addr()?);
        let service =
            router.into_make_service_with_connect_info::<SocketAddr>();
        let served = service.clone();
        tokio::spawn(async move { axum::serve(listener, served).await });
        let server = TestServer::builder()
            .http_transport()
            .build(service)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let (id, admin) =
            common::create_test_account(&server, &state, "owner").await?;
        let rbac = &state.unit_of_work().rbac;
        let roles = rbac.get_all_roles().await?;
        let role = roles.iter().find(|role| role.name == "admin");
        rbac.assign_user_role(id, role.context("no role")?.id, id)
            .await?;
        let viewer =
            common::create_test_account(&server, &state, viewer).await?;
        tmdb::open(state.metadata_provider()).await?;
        state.scan_control().orchestrator().start().await?;
        let films = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO ferrex.libraries (id, name, library_type, paths)
             VALUES ($1, 'Films', 'movies', '{}')",
        )
        .bind(films)
        .execute(&pool)
        .await?;
        Ok(Self {
            server,
            address,
            state,
            pool,
            admin,
            viewer,
            films,
            dir,
        })
    }

    /// Lets others reach this server directly.
    async fn listen(&self) -> Result<DirectListener> {
        let id: Uuid = sqlx::query_scalar(
            "SELECT server_id FROM ferrex.content_access_server",
        )
        .fetch_one(&self.pool)
        .await?;
        let file = &self.state.config().direct.key_file;
        let home = self.state.settings_store().home();
        let key = direct_identity::load_or_create(file, home, id)?;
        let app = create_app(self.state.clone(), true);
        let at = "127.0.0.1:0".parse()?;
        let listener =
            DirectListener::bind(key, at, false, None, app, id).await?;
        self.state.shares().listens_at(listener.descriptor());
        Ok(listener)
    }

    async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<T> {
        let answer = self
            .server
            .method(method, path)
            .add_header("authorization", format!("Bearer {}", self.admin))
            .json(&body)
            .await;
        let status = answer.status_code();
        let text = answer.text();
        ensure!(status.is_success(), "{path}: {status} {text}");
        let mut body: Value = serde_json::from_str(&text)?;
        Ok(serde_json::from_value(body["data"].take())?)
    }

    /// Asks how to play a file, as the viewer's app does.
    async fn plan(&self, file: Uuid) -> TestResponse {
        let body = json!({ "device": {
            "players": [{ "name": "mpv" }],
            "screen": { "width": 1920, "height": 1080 },
            "audio_channels": 2,
        }});
        self.server
            .post(&format!("/api/v1/stream/{file}/playback"))
            .add_header("authorization", format!("Bearer {}", self.viewer.1))
            .json(&body)
            .await
    }

    fn path_of(&self, title: &str) -> PathBuf {
        self.dir.path().join(format!("{title} (1984) 1080p.mkv"))
    }

    /// A film with a file of this server.
    async fn own_film(
        &self,
        title: &str,
        tmdb: i64,
        bytes: &[u8],
    ) -> Result<Uuid> {
        let path = self.path_of(title);
        fs::write(&path, bytes)?;
        let (film, file) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO ferrex.media_files (id, library_id, media_id,
                 media_type, file_path, filename, file_size,
                 technical_metadata)
             VALUES ($1, $2, $3, 'movie', $4, $5, $6, $7)",
        )
        .bind(file)
        .bind(self.films)
        .bind(film)
        .bind(path.to_string_lossy())
        .bind(path.file_name().context("a name")?.to_string_lossy())
        .bind(bytes.len() as i64)
        .bind(json!({ "height": 1080, "width": 1920, "duration": 8220.0 }))
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "INSERT INTO ferrex.movie_references
                 (id, library_id, file_id, tmdb_id, title, batch_id)
             VALUES ($1, $2, $3, $4, $5, 1)",
        )
        .bind(film)
        .bind(self.films)
        .bind(file)
        .bind(tmdb)
        .bind(title)
        .execute(&self.pool)
        .await?;
        Ok(film)
    }

    async fn origin(&self, id: Uuid) -> Result<Origin> {
        let all: Vec<Origin> =
            self.ask(Method::GET, origins::ORIGINS, json!(null)).await?;
        all.into_iter()
            .find(|one| one.id == id)
            .context("it is gone")
    }

    async fn refresh(&self, id: Uuid) -> Result<Origin> {
        let stop = CancellationToken::new();
        self.state.origins().refresh(id, &stop);
        while self.state.origins().refreshing(id).is_some() {
            sleep(Duration::from_millis(20)).await;
        }
        self.origin(id).await
    }

    async fn share(&self) -> Result<Share> {
        let all: Vec<Share> =
            self.ask(Method::GET, shares::SHARES, json!(null)).await?;
        all.into_iter().next().context("there is no share")
    }

    /// A part of a file for the viewer of this house.
    async fn part(&self, file: Uuid, range: &str) -> Result<reqwest::Response> {
        let address = format!("{}/api/v1/stream/{file}", self.address);
        let request = reqwest::Client::new()
            .get(address)
            .bearer_auth(&self.viewer.1)
            .header("range", range);
        Ok(request.send().await?)
    }
}

fn at(route: &str, id: Uuid) -> String {
    route.replace("{id}", &id.to_string())
}

/// Another database beside the one that the test has.
async fn another_database(pool: &PgPool) -> Result<PgPool> {
    let name = format!("other_{}", Uuid::now_v7().simple());
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(pool)
        .await?;
    let options = (*pool.connect_options()).clone().database(&name);
    let options = options.disable_statement_logging();
    let other = PgPoolOptions::new().max_connections(12);
    let other = other.connect_with(options).await?;
    ferrex_core::MIGRATOR.run(&other).await?;
    Ok(other)
}

fn film(length: usize) -> Vec<u8> {
    let mut last = 11_u32;
    let next = |_| {
        last = last.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (last >> 24) as u8
    };
    (0..length).map(next).collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_goes_from_one_house_to_the_other_and_back(
    pool: PgPool,
) -> Result<()> {
    let other = another_database(&pool).await?;
    let ann = House::open(pool, "olive").await?;
    let ben = House::open(other, "dora").await?;
    let bytes = film(30_000_000);
    ann.own_film("Dune", DUNE, &bytes).await?;
    // What was recorded from television is not Ann's to pass on.
    let recorded = ann.own_film("Quiet Water", 91962, b"a recording").await?;
    sqlx::query(
        "UPDATE ferrex.media_files SET technical_metadata = jsonb_set(
             technical_metadata, '{broadcast}', '{\"recording\": {}}')
         WHERE media_id = $1",
    )
    .bind(recorded)
    .execute(&ann.pool)
    .await?;
    let listener = ann.listen().await?;

    // Ann invites, and Ben uses the invitation.
    let wanted = json!({
        "name": "For Ben", "own_name": "Ann's films",
        "limits": { "streams": 1 },
        "content": { "libraries": [ann.films] },
    });
    let invited: Invited =
        ann.ask(Method::POST, shares::SHARES, wanted).await?;
    assert_eq!(invited.share.stage, Stage::Invited);
    let accepted = json!({ "link": invited.link, "own_name": "Ben's house" });
    let asking: Asking = ben
        .ask(Method::POST, shares::ACCEPT, accepted.clone())
        .await?;
    let share = ann.share().await?;
    assert_eq!(share.stage, Stage::Asked);
    assert_eq!(share.caller_name.as_deref(), Some("Ben's house"));
    assert_eq!(
        share.code.as_deref(),
        Some(&*asking.code),
        "the same digits"
    );

    // Nobody else can use it, whoever has read the link.
    let invitation = Invitation::from_link(&invited.link)?;
    let thief = SecretKey::from_bytes(&[9; 32]);
    let bridge = Bridge::start_as(invitation.server.clone(), thief).await?;
    let thief = Peer::through(bridge.base_url())?;
    let join = Join {
        invitation: invitation.secret.clone(),
        name: "Ben's house".into(),
        seal: "anything".into(),
    };
    assert_eq!(thief.join(&join).await.unwrap_err(), SourceError::Ended);
    assert_eq!(thief.share().await.unwrap_err(), SourceError::Ended);
    bridge.close().await;
    // Ben can, for example because the first answer never arrived. That makes
    // new digits, and nobody can do it for long in search of the right ones.
    let again = async || -> Result<Asking> {
        ben.ask(Method::POST, shares::ACCEPT, accepted.clone())
            .await
    };
    let first = asking.code.clone();
    let mut asking = again().await?;
    assert_ne!(first, asking.code);
    for _ in 0..3 {
        asking = again().await?;
    }
    assert!(again().await.is_err(), "that is enough");
    let share = ann.share().await?;
    assert_eq!(
        share.code.as_deref(),
        Some(&*asking.code),
        "the same digits"
    );
    // These routes are not there for anybody but another server.
    let plain = format!("{}/api/v1/peer/share", ann.address);
    let plain = reqwest::get(plain).await?.status();
    assert_eq!(plain, StatusCode::NOT_FOUND);

    // Nothing comes over before Ann agrees.
    let origin = ben.refresh(asking.origin).await?;
    let trouble = origin.trouble.context("no trouble")?;
    assert_eq!(trouble.code, "source-waiting");
    assert_eq!(origin.code.as_deref(), Some(&*asking.code), "still there");
    let _: Vec<Share> = ann
        .ask(Method::POST, &at(shares::AGREE, share.id), json!(null))
        .await?;
    let origin = ben.refresh(asking.origin).await?;
    assert_eq!((origin.trouble, origin.titles.films), (None, 1));
    assert_eq!((&*origin.name, origin.code), ("Ann's films", None));
    let path = at(origins::SECTIONS, origin.id);
    let sections: Vec<Section> =
        ben.ask(Method::GET, &path, json!(null)).await?;
    assert_eq!((&*sections[0].name, sections[0].titles), ("Films", 1));

    // Ben takes it into his library, and Dora watches it at his house.
    let rules = json!([{ "series": false, "library": ben.films }]);
    let path = at(origins::RULES, origin.id);
    let _: Value = ben.ask(Method::PUT, &path, rules).await?;
    let stop = CancellationToken::new();
    let taken = round(&ben.state, origin.id, &stop).await?;
    assert_eq!((taken.added, taken.doubtful), (1, 0));
    let (file, path): (Uuid, String) = sqlx::query_as(
        "SELECT file.id, file.file_path FROM ferrex.movie_references film
         JOIN ferrex.media_files file ON file.id = film.file_id
         WHERE film.tmdb_id = $1",
    )
    .bind(DUNE)
    .fetch_one(&ben.pool)
    .await?;
    // He can call it something else, and use less than Ann allows.
    let wanted = json!({
        "kind": "peer", "name": "Ann", "address": "", "stream_limit": 1,
    });
    let path_here = at(origins::ORIGIN, origin.id);
    let named: Vec<Origin> = ben.ask(Method::PUT, &path_here, wanted).await?;
    assert_eq!((&*named[0].name, named[0].stream_limit), ("Ann", Some(1)));
    let place = ann.dir.path().to_string_lossy().into_owned();
    assert!(!path.contains(&place), "nobody learns where Ann keeps it");
    for (range, from, to) in [
        ("bytes=0-999", 0, 999),
        ("bytes=20000000-20000999", 20_000_000, 20_000_999),
        ("bytes=-1000", 29_999_000, 29_999_999),
    ] {
        let part = ben.part(file, range).await?;
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT, "{range}");
        assert!(part.bytes().await? == bytes[from..=to], "{range}");
    }

    // A server that says nothing about who watches gets no film.
    let key = ben.state.origins().calling_key().await?;
    let bridge = Bridge::start_as(invitation.server.clone(), key).await?;
    let quiet = Peer::through(bridge.base_url())?;
    let (offered,): (String,) =
        sqlx::query_as("SELECT key FROM ferrex.origin_offers")
            .fetch_one(&ben.pool)
            .await?;
    let item = Item {
        key: offered,
        kind: ItemKind::Film,
        container: None,
        viewer: None,
    };
    // The one stream that Ann allows can take a moment to end.
    let mut tries = 0;
    let mut opened = loop {
        tries += 1;
        match quiet.open(&item, Part::default()).await {
            Err(SourceError::Busy) if tries < 100 => {
                sleep(Duration::from_millis(50)).await;
            }
            opened => break opened?,
        }
    };
    assert_eq!(opened.total, Some(30_000_000));
    let mut read = 0;
    while let Some(part) = opened.body.next().await {
        read += part?.len();
    }
    assert_eq!(read, 1);
    // Nor is there a trick to get past that.
    let base = bridge.base_url().trim_end_matches('/').to_owned();
    let trick = format!("{base}/api/v1/peer/files/{}", item.key);
    let trick = reqwest::Client::new()
        .get(trick)
        .header("range", "bytes=0-")
        .header("if-range", "\"another file\"");
    let mut tries = 0;
    let sent = loop {
        tries += 1;
        let sent = trick.try_clone().context("a request")?.send().await?;
        if sent.status() != StatusCode::TOO_MANY_REQUESTS || tries == 100 {
            break sent;
        }
        sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(sent.bytes().await?.len(), 1);
    bridge.close().await;

    // Ann can also share or leave out one title alone.
    let found = format!("{}?for=dun", shares::TITLES);
    let found: Vec<Title> = ann.ask(Method::GET, &found, json!(null)).await?;
    let [dune] = found.as_slice() else {
        panic!("{found:?}")
    };
    assert_eq!(
        (&*dune.title, dune.series, dune.library),
        ("Dune", false, ann.films)
    );

    // Ann sees that somebody watches, and not who. The player has all that it
    // asked for, and nobody knows yet whether it wants more.
    let path = at(shares::USE, share.id);
    let mut used = Use::default();
    for _ in 0..100 {
        used = ann.ask(Method::GET, &path, json!(null)).await?;
        if used.plays.first().is_some_and(|play| play.bytes > 3_000) {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(used.plays.len(), 1, "one evening is one line: {used:?}");
    let play = &used.plays[0];
    // A look at the size of a file is one byte.
    assert_eq!((&*play.title, play.bytes), ("Dune", 3_001));
    let watched = used.watched.clone().context("nothing watched")?;
    assert_eq!((watched.people, watched.days.len()), (1, 30));
    assert_eq!(watched.days.last(), Some(&1), "today");
    let often = watched.titles.iter();
    let often = often.map(|one| (&*one.title.title, one.times));
    assert_eq!(often.collect::<Vec<_>>(), [("Dune", 1)]);
    let who = used.viewers.iter().map(|one| (one.plays, one.now));
    assert_eq!(who.collect::<Vec<_>>(), [(1, true)]);
    assert_eq!((used.films, used.series), (Some(1), Some(0)));
    assert_eq!(used.now.len(), 1, "{:?}", used.now);
    let shown = serde_json::to_string(&used)?;
    assert!(!shown.contains("dora"));
    assert!(!shown.contains(&ben.viewer.0.to_string()));

    // What Ann lends to Ben is not his to lend on.
    let wanted = json!({
        "name": "For Carl", "own_name": "Ben", "limits": { "streams": 1 },
        "content": { "libraries": [ben.films] },
    });
    let further = ben.listen().await?;
    let made: Invited = ben.ask(Method::POST, shares::SHARES, wanted).await?;
    let films = shared::films(&ben.pool, made.share.id, None).await?;
    assert!(films.is_empty(), "{films:?}");
    further.close().await;
    // Both see that before they make a share, and nothing is kept of it.
    for (house, titles, others) in [(&ann, 1, 0), (&ben, 0, 1)] {
        let all: Vec<Choice> =
            house.ask(Method::GET, shares::CHOICES, json!(null)).await?;
        let films = all.iter().find(|one| one.library == house.films);
        let films = films.context("no such library")?;
        assert_eq!((films.titles, films.others), (titles, others));
        let count = "SELECT count(*) FROM ferrex.shares";
        let count = async || -> Result<i64> {
            Ok(sqlx::query_scalar(count).fetch_one(&house.pool).await?)
        };
        let before = count().await?;
        let plan = json!({ "content": { "libraries": [house.films] } });
        let seen: Seen = house.ask(Method::POST, shares::PREVIEW, plan).await?;
        assert_eq!((seen.films, seen.series), (titles, 0));
        assert_eq!(seen.titles.len() as i64, titles);
        let gone = json!({ "content": { "libraries": [Uuid::now_v7()] } });
        let gone: Result<Seen> =
            house.ask(Method::POST, shares::PREVIEW, gone).await;
        assert!(gone.is_err(), "somebody has removed the library");
        assert_eq!(count().await?, before);
    }

    // Ann sees what somebody over there watches.
    let mut playing = ben.part(file, "bytes=0-").await?;
    playing.chunk().await?.context("nothing arrives")?;
    let path = at(shares::USE, share.id);
    let used: Use = ann.ask(Method::GET, &path, json!(null)).await?;
    let now = used.now.iter().map(|one| &*one.title.title);
    assert_eq!(now.collect::<Vec<_>>(), ["Dune"]);
    assert_eq!(used.now[0].alias, used.viewers[0].alias);
    assert!(used.viewers[0].now);
    drop(playing);

    // Dora is in the middle of it when Ann ends the share. Her stream from
    // before takes a moment to end.
    let mut playing = ben.part(file, "bytes=0-").await?;
    playing.chunk().await?.context("nothing arrives")?;
    for _ in 0..100 {
        if ann.share().await?.streams_in_use == 1 {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ann.share().await?.streams_in_use, 1);
    let path = at(shares::SHARE, share.id);
    let _: Vec<Share> = ann.ask(Method::DELETE, &path, json!(null)).await?;
    let rest = async {
        let mut length = 0;
        while let Ok(Some(part)) = playing.chunk().await {
            length += part.len();
        }
        length
    };
    let rest = timeout(Duration::from_secs(30), rest).await?;
    assert!(rest < 29_000_000, "{rest} bytes after the end");
    // Nobody can watch it any more, so nobody counts as if they did.
    let path = at(shares::USE, share.id);
    let mut now = used.now;
    for _ in 0..100 {
        let used: Use = ann.ask(Method::GET, &path, json!(null)).await?;
        now = used.now;
        if now.is_empty() {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(now.is_empty(), "{now:?}");
    // Her app asks again, and is not told first that it plays.
    let refused = ben.plan(file).await;
    assert_eq!(refused.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.header("x-media-error"), "source-ended");
    let refused = ben.part(file, "bytes=0-999").await?;
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let origin = ben.refresh(origin.id).await?;
    let trouble = origin.trouble.context("no trouble")?;
    assert_eq!(trouble.code, "source-ended");
    // What is over leaves Ben's lists. The film stays known, and with it what
    // Dora watched.
    let taken = round(&ben.state, origin.id, &stop).await?;
    assert_eq!((taken.left, taken.added), (1, 0));
    let films = async || -> Result<Vec<(Uuid, bool)>> {
        let films =
            sqlx::query_as("SELECT id, is_available FROM ferrex.media_files");
        Ok(films.fetch_all(&ben.pool).await?)
    };
    assert_eq!(films().await?, [(file, false)]);

    // Ann changes her mind, and shares a collection this time. The new share
    // goes on where the old one ended.
    let collection = |title: &'static str, visibility: &'static str| {
        sqlx::query_scalar::<_, Uuid>(
            "WITH made AS (
                 INSERT INTO ferrex.collection_definitions
                     (stable_key, title, visibility)
                 VALUES ($1, $1, $2) RETURNING id
             )
             INSERT INTO ferrex.collection_manual_memberships
                 (collection_id, item_key, media_type, media_id, position_key)
             SELECT made.id, film.id::text, 'movie', film.id, 1
             FROM made, ferrex.movie_references film WHERE film.tmdb_id = $3
             RETURNING collection_id",
        )
        .bind(title)
        .bind(visibility)
        .bind(DUNE)
        .fetch_one(&ann.pool)
    };
    let deserts = collection("Deserts", "shared").await?;
    let secret = collection("Only for me", "private").await?;
    let open: Vec<Collection> = ann
        .ask(Method::GET, shares::COLLECTIONS, json!(null))
        .await?;
    let names: Vec<_> =
        open.iter().map(|one| (&*one.title, one.titles)).collect();
    assert_eq!(names, [("Deserts", 1)]);
    assert_eq!(open[0].libraries, [(ann.films, 1)]);
    let wanted = |collection| {
        json!({
            "name": "For Ben again", "own_name": "Ann's films",
            "limits": { "streams": 2 },
            "content": { "collections": [collection] },
        })
    };
    let refused: Result<Invited> =
        ann.ask(Method::POST, shares::SHARES, wanted(secret)).await;
    assert!(refused.is_err(), "a private one is nobody's to share");
    let wanted = wanted(deserts);
    let invited: Invited = ann
        .ask(Method::POST, shares::SHARES, wanted.clone())
        .await?;
    let accepted = json!({ "link": invited.link, "own_name": "Ben's house" });
    let asking: Asking =
        ben.ask(Method::POST, shares::ACCEPT, accepted).await?;
    assert_eq!(asking.origin, origin.id);
    let path = at(shares::AGREE, invited.share.id);
    let _: Vec<Share> = ann.ask(Method::POST, &path, json!(null)).await?;
    // The look that the invitation began can have come too early.
    ben.refresh(origin.id).await?;
    let origin = ben.refresh(origin.id).await?;
    assert_eq!((origin.trouble, origin.titles.films), (None, 1));
    assert_eq!(origin.name, "Ann", "as Ben calls it");
    let path = at(origins::SECTIONS, origin.id);
    let sections: Vec<Section> =
        ben.ask(Method::GET, &path, json!(null)).await?;
    let names: Vec<_> = sections.iter().map(|one| &*one.name).collect();
    assert_eq!(names, ["Deserts"], "Ann has not shared the library itself");
    assert_eq!(round(&ben.state, origin.id, &stop).await?.added, 1);
    assert_eq!(films().await?, [(file, true)], "the same file as before");

    // A collection that Ann keeps to herself from now on is no longer in it,
    // so she can still change the rest.
    let path = at(shares::USE, invited.share.id);
    let holds = async || -> Result<Vec<Uuid>> {
        let used: Use = ann.ask(Method::GET, &path, json!(null)).await?;
        Ok(used.content.collections)
    };
    assert_eq!(holds().await?, [deserts]);
    let keep = async |visibility: &str| {
        sqlx::query(
            "UPDATE ferrex.collection_definitions SET visibility = $2
             WHERE id = $1",
        )
        .bind(deserts)
        .bind(visibility)
        .execute(&ann.pool)
        .await
    };
    keep("private").await?;
    assert!(holds().await?.is_empty());
    keep("shared").await?;

    // Its last day ends what runs, however slowly somebody reads. All that is
    // between the two keeps some of a film, so this one has to be longer.
    let longer = fs::File::options().write(true).open(ann.path_of("Dune"))?;
    longer.set_len(300_000_000)?;
    let mut wanted = wanted;
    let ends = chrono::Utc::now() + chrono::TimeDelta::seconds(3);
    wanted["limits"]["ends_at"] = json!(ends.to_rfc3339());
    let path = at(shares::SHARE, invited.share.id);
    let changed = ann.ask(Method::PUT, &path, wanted.clone());
    let _: Vec<Share> = changed.await?;
    let mut playing = ben.part(file, "bytes=0-").await?;
    let first = playing.chunk().await?.context("nothing arrives")?;
    sleep(Duration::from_secs(4)).await;
    let mut length = first.len();
    while let Ok(Ok(Some(part))) =
        timeout(Duration::from_secs(20), playing.chunk()).await
    {
        length += part.len();
    }
    assert!(length < 200_000_000, "{length} bytes, with some on the way");

    // What is over does not stand in the way of another invitation.
    wanted["limits"] = json!({ "streams": 2 });
    let next: Invited = ann.ask(Method::POST, shares::SHARES, wanted).await?;
    let accepted = json!({ "link": next.link, "own_name": "Ben's house" });
    let asking: Asking =
        ben.ask(Method::POST, shares::ACCEPT, accepted).await?;
    assert_eq!(asking.origin, origin.id);
    assert!(!asking.code.is_empty(), "Ann has to agree again");
    let all: Vec<Share> =
        ann.ask(Method::GET, shares::SHARES, json!(null)).await?;
    let stage = |id| all.iter().find(|one| one.id == id).map(|one| one.stage);
    assert_eq!(stage(next.share.id), Some(Stage::Asked));
    assert_eq!(stage(invited.share.id), Some(Stage::Ended));
    listener.close().await;
    Ok(())
}
