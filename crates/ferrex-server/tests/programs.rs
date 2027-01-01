//! Programs that bring films and series, from the moment somebody connects
//! them until the library has what they brought.

use anyhow::Result;
use axum::http::StatusCode;
use axum_test::TestResponse;
use console::{Console, data};
use ferrex_console::{
    connections::{
        self, Connected, Connections, Folder, Heard, NewKey, Parted, Program,
        Sight,
    },
    libraries::{Kind, LIBRARIES, Libraries, Wanted},
};
use ferrex_core::{
    database::repositories::match_hints::{Hint, TitleIds, hinted},
    domain::scan::actors::LibraryActorConfig,
    types::{
        Library, LibraryId, LibraryReference,
        library::{LibraryLikeMut, LibraryType},
    },
};
use ferrex_server::infra::connections::programs::watch::{look_after, watch};
use ferrex_settings::{catalog::network::ADDRESS, wire};
use finder::{Finder, KEY, field};
use scanned::{Scanned, film};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/finder.rs"]
mod finder;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

impl Console {
    /// Where another program finds this server.
    fn address(&self) -> String {
        let address = self.server.server_address().unwrap().to_string();
        address.trim_end_matches('/').to_owned()
    }

    async fn send(&self, path: &str, what: &Value) -> TestResponse {
        let request = self.server.post(path).json(what);
        request.add_header("authorization", &self.bearer).await
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, what: &Value) -> T {
        let answer = self.send(path, what).await;
        answer.assert_status_ok();
        data(answer.json())
    }

    /// Why something is refused.
    async fn why(&self, path: &str, what: &Value) -> String {
        let answer = self.send(path, what).await;
        answer.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
        let why = answer.json::<Value>()["error"]["message"].clone();
        why.as_str().unwrap().to_owned()
    }

    async fn programs(&self) -> Vec<Program> {
        self.get::<Connections>(connections::CONNECTIONS)
            .await
            .programs
    }

    /// Connects a program and returns the id of the connection.
    async fn connect(&self, program: &Finder) -> String {
        let wanted = json!({
            "address": program.address, "key": KEY, "reach": self.address(),
        });
        let done: Connected = self.post(connections::PROGRAMS, &wanted).await;
        assert_eq!(done.enter, None, "nobody has to enter anything there");
        let mut all = done.connections.programs.into_iter();
        all.find(|one| one.address == program.address).unwrap().id
    }

    /// Connects a program that somebody has to set up. Returns the id of the
    /// connection, and the address to enter there.
    async fn connect_by_hand(&self, name: &str) -> (String, String) {
        let wanted = json!({"name": name, "reach": self.address()});
        let done: Connected = self.post(connections::PROGRAMS, &wanted).await;
        let mut all = done.connections.programs.into_iter();
        let id = all.find(|one| one.name == name).unwrap().id;
        (id, done.enter.unwrap())
    }

    async fn save(&self, id: &str, wanted: &Value) -> TestResponse {
        let path = connections::PROGRAM.replace("{id}", id);
        let request = self.server.put(&path).json(wanted);
        request.add_header("authorization", &self.bearer).await
    }

    async fn change(&self, id: &str, wanted: &Value) -> Connected {
        let answer = self.save(id, wanted).await;
        answer.assert_status_ok();
        data(answer.json())
    }

    async fn remove(&self, id: &str) -> TestResponse {
        let path = connections::PROGRAM.replace("{id}", id);
        let request = self.server.delete(&path);
        request.add_header("authorization", &self.bearer).await
    }

    async fn disconnect(&self, id: &str) -> Parted {
        let answer = self.remove(id).await;
        answer.assert_status_ok();
        data(answer.json())
    }

    /// Changes the file as somebody does who writes in it.
    fn edit(&self, how: impl FnOnce(String) -> String) {
        let all = self.state.connections();
        let text = fs::read_to_string(all.path()).unwrap();
        fs::write(all.path(), how(text)).unwrap();
        assert!(all.refresh(), "{:?}", all.problems());
    }

    /// Another way to this server, until somebody ends the task.
    async fn detour(&self) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let here = self.address().replace("http://", "");
        let task = tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let mut to = TcpStream::connect(&here).await.unwrap();
                tokio::spawn(async move {
                    let _ = copy_bidirectional(&mut from, &mut to).await;
                });
            }
        });
        (address, task)
    }

    /// Adds a library that the scanner works on.
    async fn library(
        &self,
        name: &str,
        kind: LibraryType,
        folder: &Path,
    ) -> Result<LibraryId> {
        fs::create_dir_all(folder)?;
        let paths = vec![folder.to_path_buf()];
        let library = Library::new(name.into(), kind, paths.clone());
        let id = library.id;
        let config = LibraryActorConfig {
            library: LibraryReference {
                id,
                name: name.into(),
                library_type: kind,
                paths: paths.clone(),
            },
            root_paths: paths,
            max_outstanding_jobs: 10,
        };
        let state = &self.state;
        state
            .unit_of_work()
            .libraries
            .create_library(library)
            .await?;
        let scanner = state.scan_control().orchestrator();
        scanner.register_library(config, false).await?;
        Ok(id)
    }
}

/// A folder that is the same through all links.
fn disk() -> (TempDir, PathBuf) {
    let folder = TempDir::new().unwrap();
    let path = folder.path().canonicalize().unwrap();
    (folder, path)
}

fn put(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"film").unwrap();
}

fn heat() -> Value {
    json!({
        "id": 1, "title": "Heat", "path": "/movies/Heat (1995)",
        "tmdbId": 949, "imdbId": "tt0113277", "hasFile": true,
        "movieFile": {"id": 7, "relativePath": "Heat.mkv"},
    })
}

fn told(event: &str, title: &str, file: &str) -> Value {
    json!({
        "eventType": event, "instanceName": "Film finder",
        "movie": {
            "id": 2, "title": title, "folderPath": format!("/movies/{title}"),
            "tmdbId": 8195, "imdbId": "tt0122690",
        },
        "movieFile": {
            "id": 8, "relativePath": file,
            "path": format!("/movies/{title}/{file}"),
        },
    })
}

/// Sends a message as a program does that somebody has set up by hand.
async fn send(address: &str, message: impl ToString) -> StatusCode {
    let message = message.to_string();
    let request = reqwest::Client::new().post(address).body(message);
    request.send().await.unwrap().status()
}

/// Waits until something is so.
async fn soon(is: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if is().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("it takes longer than 15 seconds");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_address_and_a_key_are_enough(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    put(&films.join("Heat (1995)/Heat.mkv"));
    console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    // It runs below a path of its own, and people copy the address of the
    // page that shows the key.
    let titles = json!([heat()]);
    let folders = &["/movies"];
    let films_there =
        Finder::start("Film finder", "movie", "/finder", folders, titles);
    let finder = films_there.await;
    let page = format!("{}/finder/settings/general", finder.address);
    let visit = json!({"id": null, "program": {"address": page, "key": KEY}});
    let sight: Sight = console.post(connections::VISIT, &visit).await;
    let address = format!("{}/finder", finder.address);
    let folder = Folder {
        there: "/movies".into(),
        here: Some(films.to_str().unwrap().into()),
        library: Some("Films".into()),
    };
    assert_eq!(sight.brings, [Kind::Films]);
    assert_eq!((&*sight.name, &*sight.version), ("Film finder", "3.14.2"));
    assert_eq!(sight.address, address);
    assert_eq!(sight.folders, std::slice::from_ref(&folder));
    assert!(
        sight.reach.starts_with("http://127.0.0.1:"),
        "{}",
        sight.reach
    );
    assert!(finder.hooks().is_empty(), "a look changes nothing");

    let wanted = json!({
        "address": page, "key": KEY, "reach": console.address(),
    });
    let done: Connected = console.post(connections::PROGRAMS, &wanted).await;
    assert_eq!(done.enter, None, "nobody has to enter anything there");
    let id = done.connections.programs[0].id.clone();
    let program = console.programs().await.remove(0);
    assert_eq!((&*program.id, &*program.address), (&*id, &*address));
    assert_eq!(program.reach, console.address());
    assert_eq!(program.folders, [folder]);
    assert_eq!(program.problem, None);
    let hooks = finder.hooks();
    let [hook] = &hooks[..] else {
        panic!("{hooks:?}")
    };
    assert_eq!(hook["name"], "Ferrex 2", "another one is called Ferrex");
    let url = format!("{}/api/v1/connections/{id}/events", console.address());
    assert_eq!(field(hook, "url"), url);
    for (event, wanted) in [
        ("onDownload", true),
        ("onUpgrade", true),
        ("onRename", true),
        ("onMovieDelete", true),
        ("onMovieFileDelete", true),
        ("onGrab", false),
        ("onMovieAdded", false),
        ("onHealthIssue", false),
    ] {
        assert_eq!(hook[event], wanted, "{event}");
    }
    let all: Value = console.get(connections::CONNECTIONS).await;
    for secret in [KEY, field(hook, "password"), "sha256"] {
        assert!(!all.to_string().contains(secret), "{secret}");
    }
    let twice = json!({"address": finder.address, "key": KEY});
    let why = console.why(connections::PROGRAMS, &twice).await;
    assert_eq!(why, "Film finder is at this address already");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_of_a_hidden_library_is_kept_but_not_shown(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let (films, family) = (disk.join("films"), disk.join("family"));
    put(&films.join("Heat (1995)/Heat.mkv"));
    put(&family.join("Wedding/Wedding.mkv"));
    let seen = console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    console
        .library("Family", LibraryType::Movies, &family)
        .await?;
    sqlx::query(
        "WITH policy AS (
             UPDATE account_content_policies SET all_libraries = false
         )
         INSERT INTO account_library_grants (account_id, library_id)
         SELECT id, $1 FROM users",
    )
    .bind(seen.0)
    .execute(&pool)
    .await?;
    let wedding = json!({
        "id": 2, "title": "Wedding", "path": "/home/Wedding", "tmdbId": 1,
        "hasFile": true, "movieFile": {"id": 8, "relativePath": "Wedding.mkv"},
    });
    let titles = json!([heat(), wedding]);
    // Nobody finds this one, but it may well be in there.
    let new = family.join(".new").display().to_string().leak();
    let finder = Finder::films(&["/home", "/movies", new], titles).await;
    let visit = json!({
        "id": null, "program": {"address": finder.address, "key": KEY},
    });
    let sight: Sight = console.post(connections::VISIT, &visit).await;
    let shown = [Folder {
        there: "/movies".into(),
        here: Some(films.to_str().unwrap().into()),
        library: Some("Films".into()),
    }];
    assert_eq!((&sight.folders[..], sight.hidden), (&shown[..], 2));

    // The form sends back what it was told, and knows of nothing else.
    let mut wanted = json!({
        "address": finder.address, "key": KEY, "reach": console.address(),
        "folders": {"/movies": films},
    });
    let new: Connected = console.post(connections::PROGRAMS, &wanted).await;
    wanted["name"] = "Films".into();
    let id = &new.connections.programs[0].id;
    let changed = console.change(id, &wanted).await;
    for done in [&new, &changed] {
        let program = &done.connections.programs[0];
        assert_eq!((&program.folders[..], program.hidden), (&shown[..], 2));
    }
    let known = console.state.connections().now().programs.clone();
    let known = known.into_values().next().unwrap().folders;
    let family = family.to_str().unwrap();
    assert_eq!(known["/home"], family, "what it does there still counts");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_of_a_hidden_library_is_not_named(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let (films, family) = (disk.join("films"), disk.join("family"));
    let seen = console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    let hidden = console
        .library("Family", LibraryType::Movies, &family)
        .await?;
    sqlx::query(
        "INSERT INTO account_library_grants (account_id, library_id)
         SELECT id, $1 FROM users",
    )
    .bind(seen.0)
    .execute(&pool)
    .await?;
    let sees_all = async |all: bool| {
        sqlx::query("UPDATE account_content_policies SET all_libraries = $1")
            .bind(all)
            .execute(&pool)
            .await
    };
    let (_, address) = console.connect_by_hand("Recorder").await;
    let heard = async || {
        let heard = console.programs().await.remove(0).heard_of;
        heard.map(|heard| heard.title)
    };
    // No scan looks into such a folder, nor into a library that is off.
    for (title, file, is_on) in [
        ("Birth (2020)", ".new/Birth (2020)/b.mkv", true),
        ("Wedding (2021)", "Wedding (2021)/w.mkv", false),
    ] {
        sqlx::query("UPDATE libraries SET enabled = $1 WHERE id = $2")
            .bind(is_on)
            .bind(hidden.0)
            .execute(&pool)
            .await?;
        let gone = json!({"event": "deleted", "path": family.join(file)});
        assert_eq!(send(&address, gone).await, StatusCode::NO_CONTENT);
        soon(async || heard().await.as_deref() == Some(title)).await;
        sees_all(false).await?;
        assert_eq!(heard().await, None, "{title}");
        sees_all(true).await?;
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_is_wrong_is_said_plainly(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    // This one has the same interface, but it brings nothing.
    let other = Finder::start("Subtitles", "", "", &[], json!([])).await;
    let ask = async |address: &str, key: &str, reach: &str| {
        let wanted = json!({"address": address, "key": key, "reach": reach});
        console.why(connections::PROGRAMS, &wanted).await
    };
    let here = console.address();
    let why = ask(&finder.address, "wrong", &here).await;
    assert!(why.starts_with("It does not accept the key"), "{why}");
    let why = ask(&finder.address, "", &here).await;
    assert!(why.starts_with("It needs the key"), "{why}");
    let why = ask(&other.address, KEY, &here).await;
    let by_hand = "Connect it by hand instead";
    let brings = "Subtitles has no list of films or series";
    assert!(why.starts_with(brings) && why.contains(by_hand), "{why}");
    // This server is another program as well.
    let why = ask(&here, KEY, &here).await;
    assert!(why.ends_with("connect it by hand"), "{why}");
    let unheard = |place: &str, how: &str| {
        format!(
            "Film finder cannot reach this server. Under \"It finds Ferrex \
             at\", enter an address of this server that works from where \
             Film finder runs, such as http://192.168.1.5:3000, or \
             http://ferrex:3000 between containers.\nAt {place} {how}"
        )
    };
    let nobody = "http://127.0.0.1:1";
    let why = ask(nobody, KEY, &here).await;
    assert!(why.contains("For Ferrex, localhost is only"), "{why}");
    let why = ask(&finder.address, KEY, nobody).await;
    let says = "it says: Connection refused";
    assert_eq!(why, unheard(nobody, says));
    // Another program there takes everything that comes.
    let why = ask(&finder.address, KEY, &other.address).await;
    assert_eq!(why, unheard(&other.address, "something else answers"));
    // Its own faults are no reason to look at an address.
    let broken = Finder::films(&[], json!([])).await;
    let fault = |says: &str| {
        format!(
            "Film finder has a problem of its own (error 500). Try it again \
             in a while. If that does not help, restart it or look into its \
             log. It says: {says}"
        )
    };
    broken.break_at("notification");
    let why = ask(&broken.address, KEY, &here).await;
    assert_eq!(why, fault("attempt to write a readonly database"));
    broken.break_at("rootfolder");
    let why = ask(&broken.address, KEY, &here).await;
    assert_eq!(why, fault("database disk image is malformed"));
    assert!(console.programs().await.is_empty());
    assert!(finder.hooks().is_empty());
    Ok(())
}

/// Somebody opens the console at an address that the program does not know,
/// as over a VPN. All it says about that is that it fails.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_address_that_the_program_does_not_know_is_passed_over(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    let ask = async |path: &str, what: &Value| {
        let request = console.server.post(path).json(what);
        let request = request.add_header("authorization", &console.bearer);
        let request = request.add_header("host", "ferrex.vpn.test");
        // Nobody has told this server about the proxy.
        request.add_header("x-forwarded-proto", "https").await
    };
    let program = json!({"address": finder.address, "key": KEY});
    let visit = json!({"id": null, "program": program});
    let sight: Sight = data(ask(connections::VISIT, &visit).await.json());
    assert_eq!(sight.reach, "https://ferrex.vpn.test");

    let refused = ask(connections::PROGRAMS, &program).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let error = refused.json::<Value>()["error"].clone();
    assert_eq!(error["code"], connections::CUT_OFF);
    let why = error["message"].as_str().unwrap();
    let says = "At https://ferrex.vpn.test it says: Name or service not known";
    assert!(why.lines().any(|line| line.starts_with(says)), "{why}");
    assert!(!why.contains(":443"), "{why}");
    assert!(!why.contains("Some.Code"), "{why}");
    assert!(finder.hooks().is_empty());

    // It knows another one, which nobody has to enter.
    let home = "http://nas.test:3000";
    finder.learn("nas.test:3000", &console.address());
    let change = json!({"key": ADDRESS.name(), "value": home});
    let change = json!({"changes": [change]});
    let request = console.server.put(wire::SETTINGS).json(&change);
    let changed = request.add_header("authorization", &console.bearer).await;
    changed.assert_status_ok();
    let done = ask(connections::PROGRAMS, &program).await;
    done.assert_status_ok();
    let done: Connected = data(done.json());
    assert_eq!(done.connections.programs[0].reach, home);
    assert_eq!(finder.hooks().len(), 1);
    finder
        .tell(&told("Download", "Ronin (1998)", "Ronin.mkv"))
        .await;
    assert!(console.programs().await[0].heard_at.is_some());
    Ok(())
}

async fn scans_of(pool: &PgPool, title: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM orchestrator_jobs
         WHERE kind = 0 AND payload::text LIKE '%' || $1 || '%'",
    )
    .bind(title)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_download_is_looked_at_as_soon_as_it_is_there(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    put(&films.join("Heat (1995)/Heat.mkv"));
    console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    let finder = Finder::films(&["/movies"], json!([heat()])).await;
    let id = console.connect(&finder).await;

    let ronin = films.join("Ronin (1998)/Ronin.mkv");
    finder
        .tell(&told("Download", "Ronin (1998)", "Ronin.mkv"))
        .await;
    // The share shows it a little later than the other machine wrote it.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(scans_of(&pool, "Ronin (1998)").await, 0);
    put(&ronin);
    soon(async || scans_of(&pool, "Ronin (1998)").await == 1).await;
    assert_eq!(scans_of(&pool, "Heat (1995)").await, 0, "only that folder");
    let ids = TitleIds {
        tmdb: Some(8195),
        tvdb: None,
        imdb: Some("tt0122690".into()),
    };
    let program = id.clone();
    assert_eq!(hinted(&pool, &ronin).await?, Some(Hint { program, ids }));
    let program = console.programs().await.remove(0);
    let title = "Ronin (1998)".into();
    assert_eq!(program.heard_of, Some(Heard { title, found: true }));
    assert!(program.heard_at.is_some());

    // What was there before is known as well, once somebody had a look.
    look_after(&console.state, &id, true).await;
    let heat = hinted(&pool, &films.join("Heat (1995)/Heat.mkv")).await?;
    assert_eq!(heat.unwrap().ids.tmdb, Some(949));
    // Whoever is refused once tells nothing for a while, so that happens to
    // no message, however strange it is.
    finder.tell(&json!(["nobody understands this"])).await;

    // Nobody else gets in there.
    let events = connections::EVENTS.replace("{id}", &id);
    let everything = json!({"name": "Script", "may": "everything"});
    let request = console.server.post(connections::KEYS).json(&everything);
    let made = request.add_header("authorization", &console.bearer).await;
    let other: NewKey = data(made.json());
    let message = told("Download", "Ronin (1998)", "Ronin.mkv");
    for key in ["", "ferrex_nonsense", &other.key] {
        let request = console.server.post(&events).json(&message);
        let answer = request.add_header("x-api-key", key).await;
        answer.assert_status(StatusCode::UNAUTHORIZED);
    }
    // And with its key, a program gets nowhere else.
    let key = field(&finder.hooks()[0], "password").to_owned();
    let request = console.server.get(connections::CONNECTIONS);
    let answer = request.add_header("x-api-key", key).await;
    answer.assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_they_bring_has_the_title_that_somebody_chose_there(
    pool: PgPool,
) -> Result<()> {
    let films: &[&str] = &["Rocky (1976)/film.mkv"];
    let series: &[&str] =
        &["Harbour Lights/Season 1/Harbour Lights S01E01.mkv"];
    let libraries = [(Kind::Films, films), (Kind::Series, series)];
    let home = Scanned::open(&pool, &libraries).await?;
    home.rest().await?;
    let films = Finder::films(&["/films"], json!([])).await;
    let series = Finder::series(&["/series"], json!([])).await;
    for program in [&films, &series] {
        home.console.connect(program).await;
    }

    // There are two films and two series with these names.
    let episode = "Season 1/The Office S01E01.mkv";
    let dune = home.folder.join("Films/Dune/film.mkv");
    let office = home.folder.join("Series/The Office").join(episode);
    for path in [&dune, &office] {
        fs::create_dir_all(path.parent().unwrap())?;
        film(path, 1)?;
    }
    films
        .tell(&json!({
            "eventType": "Download",
            "movie": {"folderPath": "/films/Dune", "tmdbId": 841},
            "movieFile": {"relativePath": "film.mkv"},
        }))
        .await;
    series
        .tell(&json!({
            "eventType": "Download",
            "series": {"path": "/series/The Office", "tmdbId": 2996},
            "episodeFile": {"relativePath": episode},
        }))
        .await;
    for folder in ["Films/Dune", "Series/The Office"] {
        soon(async || scans_of(&pool, folder).await > 0).await;
    }
    home.rest().await?;
    let titles: Vec<i64> = sqlx::query_scalar(
        "SELECT tmdb_id FROM movie_references
         UNION ALL SELECT tmdb_id FROM series ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(titles, [841, 1366, 2996, 91974]);
    Ok(())
}

async fn add_file(
    pool: &PgPool,
    library: LibraryId,
    path: &Path,
) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_files
             (id, library_id, media_id, media_type, file_path, filename,
              file_size)
         VALUES ($1, $2, $3, 'movie', $4, 'a.mkv', 4)",
    )
    .bind(id)
    .bind(library.as_uuid())
    .bind(Uuid::now_v7())
    .bind(path.to_str().unwrap())
    .execute(pool)
    .await?;
    Ok(id)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_was_deleted_there_leaves_the_library_at_once(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    let library = console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    let gone = films.join("Ronin (1998)/Ronin.mkv");
    let stays = films.join("Alien (1979)/Alien.mkv");
    put(&stays);
    let gone_id = add_file(&pool, library, &gone).await?;
    let stays_id = add_file(&pool, library, &stays).await?;
    let finder = Finder::films(&["/movies"], json!([])).await;
    // Whether anybody can see it, and whether nobody misses it.
    let there = async |id: Uuid| {
        let row = "SELECT is_available, missing_since IS NULL
                   FROM media_files WHERE id = $1";
        let row = sqlx::query_as::<_, (bool, bool)>(row).bind(id);
        row.fetch_one(&pool).await.unwrap()
    };
    console.connect(&finder).await;

    // The file of this one is still on the disk, whatever anybody says.
    let mut message = told("MovieFileDelete", "Alien (1979)", "Alien.mkv");
    message["deleteReason"] = "manual".into();
    finder.tell(&message).await;
    let mut message = told("MovieDelete", "Ronin (1998)", "Ronin.mkv");
    message["deletedFiles"] = true.into();
    finder.tell(&message).await;
    // One that is only missed could be seen for some days.
    soon(async || !there(gone_id).await.0).await;
    soon(async || scans_of(&pool, "Alien (1979)").await == 1).await;
    assert_eq!(there(stays_id).await, (true, true));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_connection_mends_itself_and_ends_on_both_sides(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let tv = disk.join("tv");
    console.library("Series", LibraryType::Series, &tv).await?;
    let finder = Finder::series(&["/data/tv"], json!([])).await;
    let id = console.connect(&finder).await;
    let program = console.programs().await.remove(0);
    assert_eq!(program.brings, [Kind::Series]);
    let here = program.folders[0].here.clone();
    assert_eq!(here.as_deref(), tv.to_str(), "both are called tv");

    // It came back from a backup that knew nothing of us.
    let old = field(&finder.hooks()[0], "password").to_owned();
    finder.lose_hooks();
    look_after(&console.state, &id, true).await;
    let hook = finder.hooks().remove(0);
    assert_eq!(hook["onEpisodeFileDelete"], true);
    assert_ne!(field(&hook, "password"), old);
    let events = connections::EVENTS.replace("{id}", &id);
    let request = console.server.post(&events).json(&json!({}));
    let answer = request.add_header("x-api-key", old).await;
    answer.assert_status(StatusCode::UNAUTHORIZED);

    // Another key there is something that somebody has to enter here.
    finder.change_key();
    look_after(&console.state, &id, true).await;
    let problem = console.programs().await.remove(0).problem.unwrap();
    assert!(
        problem.starts_with("It does not accept the key"),
        "{problem}"
    );
    let again = connections::TRY_PROGRAM.replace("{id}", &id);
    assert_eq!(console.why(&again, &Value::Null).await, problem);
    let wanted = json!({"address": finder.address, "key": "another"});
    console.change(&id, &wanted).await;
    assert_eq!(console.programs().await[0].problem, None);
    let _: Connections = console.post(&again, &Value::Null).await;
    assert_eq!(finder.hooks().len(), 1);

    let parted = console.disconnect(&id).await;
    assert_eq!((parted.left, parted.connections.programs.len()), (None, 0));
    assert!(finder.hooks().is_empty());

    // One that is gone has to be told by somebody else.
    let films = Finder::films(&[], json!([])).await;
    let id = console.connect(&films).await;
    films.stop();
    let parted = console.disconnect(&id).await;
    assert_eq!(parted.connections.programs, []);
    let left = parted.left.unwrap();
    assert!(
        left.starts_with("Film finder still has a webhook"),
        "{left}"
    );
    assert!(left.contains("It is called Ferrex there"), "{left}");

    let recorded: Vec<String> = sqlx::query_scalar(
        "SELECT summary FROM server_changes
         WHERE action LIKE 'connection.%' ORDER BY changed_at, id",
    )
    .fetch_all(&pool)
    .await?;
    let expected = [
        "Connected Series finder",
        "Changed the connection to Series finder: new key",
        "Disconnected Series finder",
        "Connected Film finder",
        "Disconnected Film finder",
    ];
    assert_eq!(recorded, expected);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_cannot_be_saved_changes_nothing_in_the_program(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    let id = console.connect(&finder).await;
    let hooks = finder.hooks();
    // Somebody writes in the file and is not done yet.
    let path = console.state.connections().path();
    let text = fs::read_to_string(&path)?;
    fs::write(&path, format!("{text}\n[programs.\n"))?;
    let (place, _task) = console.detour().await;
    for (what, other) in [("name", "Films"), ("reach", &*place)] {
        let mut wanted = json!({"address": finder.address, "key": KEY});
        wanted[what] = other.into();
        let answer = console.save(&id, &wanted).await;
        answer.assert_status(StatusCode::CONFLICT);
        assert_eq!(finder.hooks(), hooks, "another {what}");
    }
    let answer = console.remove(&id).await;
    answer.assert_status(StatusCode::CONFLICT);
    assert_eq!(finder.hooks(), hooks);
    fs::write(&path, text)?;

    // A webhook with a key that nobody knows here would be of no use.
    let in_the_way = path.with_extension("new");
    fs::create_dir(&in_the_way)?;
    finder.lose_hooks();
    look_after(&console.state, &id, true).await;
    let problem = console.programs().await.remove(0).problem.unwrap();
    assert!(problem.starts_with("It cannot be saved"), "{problem}");
    assert!(finder.hooks().is_empty());
    fs::remove_dir(&in_the_way)?;
    look_after(&console.state, &id, true).await;
    assert_eq!(console.programs().await[0].problem, None);
    assert_eq!(finder.hooks().len(), 1);

    assert_eq!(console.disconnect(&id).await.left, None);
    assert!(finder.hooks().is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_library_can_come_after_the_program_that_fills_it(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let (films, other) = (disk.join("films"), disk.join("other"));
    let link = disk.join("link");
    symlink(&films, &link)?;
    let heat_in = |folder: &Path| folder.join("Heat (1995)/Heat.mkv");
    put(&heat_in(&films));
    put(&heat_in(&other));
    // This one has no folder of its own, so it says nothing about the rest.
    let loose = json!({
        "id": 2, "title": "Loose", "path": "/movies", "tmdbId": 1,
    });
    let finder = Finder::films(&["/movies"], json!([heat(), loose])).await;
    let wanted = json!({
        "address": finder.address, "key": KEY, "reach": console.address(),
        "folders": {"/movies": link},
    });
    let done: Connected = console.post(connections::PROGRAMS, &wanted).await;
    let id = done.connections.programs[0].id.clone();
    let known = async |path: PathBuf| {
        let hint = hinted(&pool, &path).await.unwrap();
        hint.and_then(|hint| hint.ids.tmdb)
    };

    // What the database does not take is there again at the next look.
    let away = "ALTER TABLE match_hints RENAME TO away";
    sqlx::query(away).execute(&pool).await?;
    look_after(&console.state, &id, true).await;
    let back = "ALTER TABLE away RENAME TO match_hints";
    sqlx::query(back).execute(&pool).await?;
    look_after(&console.state, &id, true).await;
    // The scanner will call it that when somebody adds the library.
    assert_eq!(known(heat_in(&films)).await, Some(949));
    assert_eq!(known(films.join("Ronin (1998)")).await, None);

    // Somebody corrects the folder in the file.
    console.edit(|text| {
        text.replace(link.to_str().unwrap(), other.to_str().unwrap())
    });
    look_after(&console.state, &id, true).await;
    assert_eq!(known(heat_in(&other)).await, Some(949));
    assert_eq!(known(heat_in(&films)).await, None);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_new_library_can_be_the_one_for_a_folder_without_a_name(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    let film = films.join("Heat (1995)/Heat.mkv");
    put(&film);
    let finder = Finder::films(&["/movies"], json!([heat()])).await;
    let id = console.connect(&finder).await;
    look_after(&console.state, &id, true).await;
    let here = async || {
        let mut program = console.programs().await.remove(0);
        program.folders.remove(0).here
    };
    assert_eq!(here().await, None);

    // The next look comes much later, unless something wakes it. The first
    // one is done with the titles when the webhook is there again.
    finder.lose_hooks();
    tokio::spawn(watch(console.state.clone(), CancellationToken::new()));
    soon(async || !finder.hooks().is_empty()).await;
    let library = Wanted {
        name: "Films".into(),
        kind: Kind::Films,
        folders: vec![films.display().to_string()],
        on: true,
        watches: false,
        anime: None,
        lookup: None,
        music_lookup: None,
        regular: false,
        every_minutes: 60,
        seen: None,
    };
    let _: Libraries = console.post(LIBRARIES, &json!(library)).await;
    soon(async || here().await.as_deref() == films.to_str()).await;
    assert!(hinted(&pool, &film).await?.is_some());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_problem_lasts_until_a_message_comes_here(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    let (place, task) = console.detour().await;
    let mut wanted = json!({
        "address": finder.address, "key": KEY, "reach": place,
    });
    let done: Connected = console.post(connections::PROGRAMS, &wanted).await;
    let id = done.connections.programs[0].id.clone();
    let again = connections::TRY_PROGRAM.replace("{id}", &id);
    let _: Connections = console.post(&again, &Value::Null).await;
    let problem = async || console.programs().await.remove(0).problem;
    let unheard = "Film finder cannot reach this server";

    // Nobody is there any more. To save the same again changes nothing.
    task.abort();
    let _ = task.await;
    let why = console.why(&again, &Value::Null).await;
    assert!(why.starts_with(unheard), "{why}");
    let refused = console.save(&id, &wanted).await;
    refused.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(problem().await, Some(why));

    // Something else is there now that takes everything.
    let other = Finder::start("Subtitles", "", "", &[], json!([])).await;
    console.edit(|text| text.replace(&place, &other.address));
    let events = connections::EVENTS.replace("{id}", &id);
    finder.bring_back("url", &format!("{}{events}", other.address));
    let why = console.why(&again, &Value::Null).await;
    assert!(why.starts_with(unheard), "{why}");

    wanted["reach"] = console.address().into();
    console.change(&id, &wanted).await;
    assert_eq!(problem().await, None);
    let _: Connections = console.post(&again, &Value::Null).await;

    // Without an address, nobody looks any more whether it works.
    finder.change_key();
    look_after(&console.state, &id, true).await;
    assert!(problem().await.is_some());
    console.edit(|text| {
        let lines = text.lines().filter(|line| {
            !line.starts_with("address =") && !line.starts_with("key =")
        });
        lines.collect::<Vec<_>>().join("\n")
    });
    look_after(&console.state, &id, true).await;
    assert_eq!(problem().await, None);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_refused_change_leaves_the_program_connected(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    let id = console.connect(&finder).await;
    // The next look comes much later, unless something wakes it. The first
    // one ends with the webhook.
    finder.lose_hooks();
    tokio::spawn(watch(console.state.clone(), CancellationToken::new()));
    soon(async || !finder.hooks().is_empty()).await;

    // Something else takes every message there.
    let other = Finder::start("Subtitles", "", "", &[], json!([])).await;
    let wanted = json!({
        "address": finder.address, "key": KEY, "reach": other.address,
    });
    let answer = console.save(&id, &wanted).await;
    answer.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    soon(async || !finder.hooks().is_empty()).await;
    finder
        .tell(&told("Download", "Ronin (1998)", "Ronin.mkv"))
        .await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_old_webhook_is_replaced_and_a_good_one_stays(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    let id = console.connect(&finder).await;
    let hash = || {
        let now = console.state.connections().now();
        now.programs[&id].hash.clone()
    };
    let first = hash();
    let message = told("Download", "Ronin (1998)", "Ronin.mkv");

    // The program has an older key again.
    finder.bring_back("password", "ferrex_older");
    let events = connections::EVENTS.replace("{id}", &id);
    let request = console.server.post(&events).json(&message);
    let answer = request.add_header("x-api-key", "ferrex_older").await;
    answer.assert_status(StatusCode::UNAUTHORIZED);
    look_after(&console.state, &id, true).await;
    finder.tell(&message).await;

    // Now the file here has an older one.
    let second = hash();
    console.edit(|text| text.replace(&second, &first));
    look_after(&console.state, &id, true).await;
    finder.tell(&message).await;
    assert_eq!(finder.hooks().len(), 1);

    // Somebody writes into the file where the program finds this server.
    let (place, _task) = console.detour().await;
    console.edit(|text| text.replace(&console.address(), &place));
    look_after(&console.state, &id, true).await;
    let hooks = finder.hooks();
    assert!(field(&hooks[0], "url").starts_with(&place), "{hooks:?}");
    console.edit(|text| text.replace(&place, &format!("{place}/")));
    look_after(&console.state, &id, true).await;
    assert_eq!(finder.hooks(), hooks, "that is the same place");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn somebody_can_remove_a_program_while_the_server_is_off(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    put(&films.join("Heat (1995)/Heat.mkv"));
    console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    let finder = Finder::films(&["/movies"], json!([heat()])).await;
    let id = console.connect(&finder).await;
    look_after(&console.state, &id, true).await;
    let is_known = async || {
        let hint = hinted(&pool, &films.join("Heat (1995)")).await;
        hint.unwrap().is_some()
    };
    assert!(is_known().await);

    fs::write(console.state.connections().path(), "")?;
    let console = console.restart(&pool).await?;
    assert_eq!(console.programs().await, []);
    // It stops again before its first look, whatever is written until then.
    console.state.connections().refresh();
    let another = Finder::series(&[], json!([])).await;
    console.connect(&another).await;
    let console = console.restart(&pool).await?;
    console.state.connections().look_soon();
    tokio::spawn(watch(console.state.clone(), CancellationToken::new()));
    soon(async || !is_known().await && finder.hooks().is_empty()).await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_programs_can_call_their_folders_the_same(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let all = [("TV", "tv", "1080p.mkv"), ("TV 4K", "uhd", "2160p.mkv")];
    for (name, folder, file) in all {
        let folder = disk.join(folder);
        console.library(name, LibraryType::Series, &folder).await?;
        put(&folder.join("Dark").join(file));
    }
    // Each has a container of its own, and both have the same series.
    for (.., file) in all {
        let dark = json!([{
            "id": 4, "title": "Dark", "path": "/tv/Dark", "tvdbId": 334824,
            "statistics": {"episodeFileCount": 1},
            "files": [{"path": format!("/tv/Dark/{file}"), "size": 4}],
        }]);
        console.connect(&Finder::series(&["/tv"], dark).await).await;
    }
    // A third one has no files yet, so nobody knows which folder it means.
    let empty = Finder::series(&["/tv"], json!([])).await;
    console.connect(&empty).await;
    let here = |folder: &str| Some(disk.join(folder).display().to_string());
    let programs = console.programs().await.into_iter();
    let found = programs.map(|mut one| one.folders.remove(0).here);
    let found: Vec<_> = found.collect();
    assert_eq!(found, [here("tv"), here("uhd"), None]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_goes_on_telling_when_its_address_changes(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let finder = Finder::films(&[], json!([])).await;
    let id = console.connect(&finder).await;
    // It is the same one there, so its new webhook is also at the old place.
    let address = finder.other_address().await;
    let wanted = json!({"address": address, "key": KEY});
    console.change(&id, &wanted).await;
    assert_eq!(console.programs().await[0].address, address);
    assert_eq!(finder.hooks().len(), 1);
    finder
        .tell(&told("Download", "Ronin (1998)", "Ronin.mkv"))
        .await;
    assert!(console.programs().await[0].heard_at.is_some());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_entry_that_somebody_wrote_by_hand_is_completed(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    put(&films.join("Heat (1995)/Heat.mkv"));
    console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    let finder = Finder::films(&["/movies"], json!([heat()])).await;
    let plain = finder.address.trim_start_matches("http://");
    let text = format!(
        "[programs.mine]\nname = \"Finder\" # the old one\n\
         address = \"{plain}\"\nkey = \"{KEY}\"\n\
         reach = \"{}\"\nhash = \"\"\n",
        console.address()
    );
    let all = console.state.connections();
    fs::create_dir_all(all.path().parent().unwrap())?;
    fs::write(all.path(), text)?;
    assert!(all.refresh(), "{:?}", all.problems());
    look_after(&console.state, "mine", true).await;
    let program = console.programs().await.remove(0);
    assert_eq!((program.problem, &program.address), (None, &finder.address));
    assert_eq!(program.folders[0].here.as_deref(), films.to_str());
    assert_eq!(finder.hooks().len(), 1);
    let text = fs::read_to_string(all.path())?;
    assert!(text.contains("# the old one"), "{text}");
    assert!(!text.contains(field(&finder.hooks()[0], "password")));

    // One of two edits is a mistake, so neither of them counts yet. What the
    // server has to write down meanwhile undoes none of them.
    let mine = || all.now().programs["mine"].clone();
    let before = mine();
    let edited = text.replace("\"Finder\"", "\"Films\"");
    let edited = edited.replace("reach = \"http:", "reach = \"htp:");
    fs::write(all.path(), &edited)?;
    finder.lose_hooks();
    look_after(&console.state, "mine", true).await;
    let after = mine();
    assert_ne!(after.hash, before.hash);
    let text = fs::read_to_string(all.path())?;
    assert_eq!(text, edited.replace(&before.hash, &after.hash));

    fs::write(all.path(), text.replace("\"htp:", "\"http:"))?;
    assert!(all.refresh(), "{:?}", all.problems());
    let last = mine();
    assert_eq!((&*last.name, &last.hash), ("Films", &after.hash));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_that_ferrex_cannot_set_up_gets_an_address(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    put(&films.join("Heat (1995)/Heat.mkv"));
    console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    // Nobody has entered an address, so there is nothing to look at yet.
    let visit = json!({"id": null, "program": {"reach": console.address()}});
    let sight: Sight = console.post(connections::VISIT, &visit).await;
    assert!(sight.name.is_empty() && !sight.reach.is_empty());
    let nameless = json!({"reach": console.address()});
    let why = console.why(connections::PROGRAMS, &nameless).await;
    assert!(why.to_lowercase().contains("name"), "{why}");

    let (id, address) = console.connect_by_hand("TV recorder").await;
    let events = connections::EVENTS.replace("{id}", &id);
    let events = format!("{}{events}", console.address());
    let key = address.strip_prefix(&format!("{events}?apikey=")).unwrap();
    assert!(key.starts_with("ferrex_"), "{key}");
    let program = console.programs().await.remove(0);
    assert_eq!((&*program.address, program.heard_at), ("", None));
    // Whatever it sends, it is never refused.
    let heat = films.join("Heat (1995)");
    let form = format!("path={}", heat.display());
    for message in [
        json!({"notification_type": "TEST"}).to_string(),
        json!({"what": ["ever"]}).to_string(),
        heat.display().to_string(),
        form.clone(),
        "nobody can read this".into(),
        String::new(),
    ] {
        assert_eq!(send(&address, message).await, StatusCode::NO_CONTENT);
    }
    let asked = format!("{address}&{}", form.replace(' ', "%20"));
    assert_eq!(send(&asked, "").await, StatusCode::NO_CONTENT);
    soon(async || scans_of(&pool, "Heat (1995)").await == 1).await;
    assert!(console.programs().await[0].heard_at.is_some());
    // Whoever has entered the address there sees here what is missing.
    let no_file = "a message that names no file. It needs the whole path of \
                   the new file or its folder";
    for (message, says) in [
        ("{\"event\": \"added\", \"title\": \"Heat\"}", no_file),
        ("{\"path\": \"/films/Heat", "something that nobody can read"),
        ("Heat was added", no_file),
    ] {
        assert_eq!(send(&address, message).await, StatusCode::NO_CONTENT);
        soon(async || {
            let heard = console.programs().await.remove(0).heard_of;
            heard.is_some_and(|heard| heard.title == says)
        })
        .await;
    }
    // Nobody looks at it, so it has no trouble. It has to send something.
    look_after(&console.state, &id, true).await;
    assert_eq!(console.programs().await[0].problem, None);
    let again = connections::TRY_PROGRAM.replace("{id}", &id);
    let why = console.why(&again, &Value::Null).await;
    assert!(why.starts_with("Ferrex cannot ask TV recorder"), "{why}");

    // Nobody else gets in there.
    let (_, other) = console.connect_by_hand("Another one").await;
    let other = other.split_once('?').unwrap().1;
    for wrong in ["", "?apikey=", "?apikey=ferrex_x", &format!("?{other}")] {
        let answer = send(&format!("{events}{wrong}"), &form).await;
        assert_eq!(answer, StatusCode::UNAUTHORIZED, "{wrong}");
    }

    let wanted = json!({"name": "A third one", "reach": "at home"});
    let why = console.why(connections::PROGRAMS, &wanted).await;
    assert!(why.starts_with("Enter where the program finds"), "{why}");

    // Another name needs no other address. Whoever lost it gets a new one.
    let wanted = json!({"name": "Recorder", "reach": console.address()});
    let done = console.change(&id, &wanted).await;
    assert_eq!(done.enter, None);
    assert_eq!(send(&address, &form).await, StatusCode::NO_CONTENT);
    // Whoever copies this from a browser has the page as well.
    let wanted = json!({"renew": true, "reach": " ferrex:3000/#connections"});
    let new = console.change(&id, &wanted).await.enter.unwrap();
    assert!(new.starts_with("http://ferrex:3000/api/"), "{new}");
    let new = new.replace("http://ferrex:3000", &console.address());
    assert_eq!(send(&address, &form).await, StatusCode::UNAUTHORIZED);
    let mut all = console.programs().await.into_iter();
    let program = all.find(|one| one.id == id).unwrap();
    assert_eq!((&*program.name, program.heard_at), ("Recorder", None));
    assert_eq!(send(&new, &form).await, StatusCode::NO_CONTENT);

    let left = console.disconnect(&id).await.left.unwrap();
    assert!(
        left.starts_with("Recorder does not know that yet"),
        "{left}"
    );
    assert_eq!(send(&new, &form).await, StatusCode::UNAUTHORIZED);
    let recorded: Vec<(String, String)> = sqlx::query_as(
        "SELECT summary, to_jsonb(change)::text FROM server_changes change
         WHERE action LIKE 'connection.%' ORDER BY changed_at, id",
    )
    .fetch_all(&pool)
    .await?;
    let (summaries, whole): (Vec<_>, Vec<_>) = recorded.into_iter().unzip();
    let expected = [
        "Connected TV recorder",
        "Connected Another one",
        "Changed the connection to Recorder: name",
        "Changed the connection to Recorder: finds us at, new key",
        "Disconnected Recorder",
    ];
    assert_eq!(summaries, expected);
    assert!(!whole.concat().contains("ferrex_"), "{whole:?}");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_finds_ferrex_where_somebody_found_it(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let here = "192.168.1.5:3000";
    let ask = async |path: &str, what: Value| -> Value {
        let request = console.server.post(path).json(&what);
        let request = request.add_header("authorization", &console.bearer);
        let answer = request.add_header("host", here).await;
        answer.assert_status_ok();
        answer.json()
    };
    let visit = json!({"id": null, "program": {}});
    let sight: Sight = data(ask(connections::VISIT, visit).await);
    assert_eq!(sight.reach, format!("http://{here}"));
    // Whoever says nothing else gets the address that works for themselves.
    let script = json!({"name": "Script"});
    let done: Connected = data(ask(connections::PROGRAMS, script).await);
    let enter = done.enter.unwrap();
    let there = format!("http://{here}/api/v1/connections/");
    assert!(enter.starts_with(&there), "{enter}");
    assert_eq!(done.connections.programs[0].reach, format!("http://{here}"));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_message_of_any_shape_brings_a_title_into_the_library(
    pool: PgPool,
) -> Result<()> {
    let films: &[&str] = &["Rocky (1976)/film.mkv"];
    let series: &[&str] =
        &["Harbour Lights/Season 1/Harbour Lights S01E01.mkv"];
    let libraries = [(Kind::Films, films), (Kind::Series, series)];
    let home = Scanned::open(&pool, &libraries).await?;
    home.rest().await?;
    let (_, address) = home.console.connect_by_hand("Recorder").await;

    // It calls the folders something else, and nobody has said so.
    let film_there = json!({"v": 2, "what": "ready", "items": [{
        "location": {"target": "/data/cinema/Dune/film.mkv"},
        "refs": {"TMDB_ID": "841"},
    }]});
    let series_there = "text=New+episode&path=%2Fdata%2Fshows%2FThe+Office\
                        &tmdb_id=2996";
    let episode = "Series/The Office/Season 1/The Office S01E01.mkv";
    for file in ["Films/Dune/film.mkv", episode] {
        let file = home.folder.join(file);
        fs::create_dir_all(file.parent().unwrap())?;
        film(&file, 1)?;
    }
    for message in [film_there.to_string(), series_there.to_owned()] {
        assert_eq!(send(&address, message).await, StatusCode::NO_CONTENT);
    }
    for folder in ["Films/Dune", "Series/The Office"] {
        soon(async || scans_of(&pool, folder).await > 0).await;
    }
    home.rest().await?;
    // There are two films and two series with these names.
    let titles: Vec<i64> = sqlx::query_scalar(
        "SELECT tmdb_id FROM movie_references
         UNION ALL SELECT tmdb_id FROM series ORDER BY 1",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(titles, [841, 1366, 2996, 91974]);
    let program = home.console.programs().await.remove(0);
    let folder = |there: &str, library: &str| Folder {
        there: there.into(),
        here: Some(home.folder.join(library).display().to_string()),
        library: Some(library.into()),
    };
    let found = [
        folder("/data/cinema", "Films"),
        folder("/data/shows", "Series"),
    ];
    assert_eq!(program.folders, found);
    assert_eq!(program.brings, [Kind::Films, Kind::Series]);

    // This one has no titles yet, so only the name of its folder tells which
    // one it is. That somebody else brought a film there changes nothing.
    let finder = Finder::films(&["/films"], json!([])).await;
    let id = home.console.connect(&finder).await;
    let mut all = home.console.programs().await.into_iter();
    let program = all.find(|one| one.id == id).unwrap();
    assert_eq!(program.folders, [folder("/films", "Films")]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_better_file_keeps_the_title_and_what_was_watched(
    pool: PgPool,
) -> Result<()> {
    let films: &[&str] = &["Rocky (1976)/old.mkv"];
    let home = Scanned::open(&pool, &[(Kind::Films, films)]).await?;
    home.rest().await?;
    sqlx::query(
        "INSERT INTO user_global_watch_state
             (owner_id, canonical_media_key, is_watched, completion_count)
         SELECT id, 'v1:tmdb:movie:1366', true, 1 FROM users",
    )
    .execute(&pool)
    .await?;
    let title = "SELECT id, tmdb_id FROM movie_references";
    let title = async || {
        sqlx::query_as::<_, (Uuid, i64)>(title)
            .fetch_all(&pool)
            .await
    };
    let before = title().await?;
    assert_eq!(before.len(), 1);

    let (_, address) = home.console.connect_by_hand("Recorder").await;
    let folder = home.folder.join("Films/Rocky (1976)");
    fs::remove_file(folder.join("old.mkv"))?;
    film(&folder.join("new.mkv"), 2)?;
    // It says that one was deleted, but it names the other one as well.
    let message = json!({
        "event": "file deleted",
        "deleted": folder.join("old.mkv"), "file": folder.join("new.mkv"),
    });
    assert_eq!(send(&address, message).await, StatusCode::NO_CONTENT);
    let files = "SELECT filename, tombstoned_at IS NULL, media_id
                 FROM media_files ORDER BY filename";
    let files = async || {
        let files = sqlx::query_as::<_, (String, bool, Uuid)>(files);
        files.fetch_all(&pool).await
    };
    soon(async || files().await.unwrap().len() == 2).await;
    home.rest().await?;
    let film = before[0].0;
    let expected = [("new.mkv", true, film), ("old.mkv", true, film)];
    let expected =
        expected.map(|(name, there, film)| (name.to_owned(), there, film));
    assert_eq!(files().await?, expected, "it waits for a while");
    assert_eq!(title().await?, before);
    let watched: Vec<String> = sqlx::query_scalar(
        "SELECT canonical_media_key FROM user_global_watch_state
         WHERE is_watched",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(watched, ["v1:tmdb:movie:1366"]);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn no_message_starts_a_scan_of_a_whole_library(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_folder, disk) = disk();
    let films = disk.join("films");
    for file in ["Heat (1995)/Heat.mkv", "Ronin (1998)/Ronin.mkv"] {
        put(&films.join(file));
    }
    console
        .library("Films", LibraryType::Movies, &films)
        .await?;
    let (_, address) = console.connect_by_hand("Recorder").await;
    let heard = async || {
        let heard = console.programs().await.remove(0).heard_of;
        heard.map(|heard| heard.title).unwrap_or_default()
    };
    // Many messages about one title make one look at that one.
    for _ in 0..10 {
        let file = json!({"file": "/movies/Heat (1995)/Heat.mkv"});
        assert_eq!(send(&address, file).await, StatusCode::NO_CONTENT);
    }
    soon(async || scans_of(&pool, "").await > 0).await;
    let here = films.to_str().unwrap();
    for whole in ["/movies", "/movies/", here] {
        let folder = json!({"event": "deleted", "folder": whole});
        assert_eq!(send(&address, folder).await, StatusCode::NO_CONTENT);
        soon(async || heard().await == "a whole library").await;
        let test = json!({"event": "test"});
        assert_eq!(send(&address, test).await, StatusCode::NO_CONTENT);
        soon(async || heard().await == "a test").await;
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(scans_of(&pool, "").await, 1);
    assert_eq!(scans_of(&pool, "Heat (1995)").await, 1);
    Ok(())
}
