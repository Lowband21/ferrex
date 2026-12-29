//! An administrator looks after libraries in the console.

use anyhow::Result;
use axum::http::{Method, StatusCode};
use console::{Console, data};
use ferrex_console::{
    connections::{CONNECTIONS, Connections},
    day::{DAY, Day, Kind as Work},
    health::{HEALTH, Health, LOOK_AGAIN},
    jobs::{JOBS, Jobs, TRY_AGAIN},
    libraries::{
        Draft, Edit, FOLDERS, How, Kind, LIBRARIES, LIBRARY, Libraries, New,
        Order, Place, RESET, SCAN, State, Wanted,
    },
    people::PEOPLE,
    viewing::{HISTORY, STATISTICS},
};
use ferrex_core::api::routes::v1::admin::CHANGES;
use ferrex_server::infra::needs;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, path::Path};
use tokio_util::sync::CancellationToken;

mod common;
#[path = "fixtures/console.rs"]
mod console;

impl Console {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let request = self.server.method(method, path).json(&body);
        let answer = request.add_header("authorization", &self.bearer).await;
        (answer.status_code(), answer.json())
    }

    async fn libraries(&self) -> Libraries {
        self.get(LIBRARIES).await
    }
}

fn wanted(name: &str, folders: &[&Path]) -> Wanted {
    let folders = folders.iter().map(|path| path.display().to_string());
    Wanted {
        name: name.into(),
        kind: Kind::Films,
        folders: folders.collect(),
        on: true,
        watches: false,
        anime: None,
        regular: false,
        every_minutes: 60,
        seen: None,
    }
}

fn said(body: &Value) -> &str {
    body["error"]["message"].as_str().unwrap_or_default()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_library_is_added_scanned_and_deleted(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let media = tempfile::tempdir()?;
    let films = media.path().canonicalize()?.join("films");
    fs::create_dir_all(films.join("Dune (2021)"))?;
    fs::write(films.join("Dune (2021)/Dune (2021).mkv"), "a film")?;

    let new = json!(wanted(" Films ", &[&films]));
    let (status, body) = console.send(Method::POST, LIBRARIES, new).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let all: Libraries = data(body);
    let [library] = all.all.as_slice() else {
        panic!("{all:?}")
    };
    assert_eq!(
        (library.name.as_str(), library.kind),
        ("Films", Kind::Films)
    );
    assert!(library.on && !library.regular && !library.watches);
    let [folder] = library.folders.as_slice() else {
        panic!("{library:?}")
    };
    assert_eq!(
        (folder.path.as_str(), &folder.wrong),
        (films.to_str().unwrap(), &None)
    );
    assert!(
        all.disk_of(folder)
            .is_some_and(|disk| disk.size > disk.free)
    );
    let people: Vec<_> =
        library.people.iter().map(|one| one.name.as_str()).collect();
    assert_eq!(people, ["Anna"]);
    assert!(library.scan.is_some(), "it is scanned at once");

    // Nobody works on the scan in this test, so that it can be steered.
    let id = library.id.to_string();
    let scan = SCAN.replace("{id}", &id);
    for (order, expected) in [
        (Order::Pause, Some(State::Paused)),
        (Order::Resume, Some(State::Running)),
        (Order::Stop, None),
    ] {
        let sent = console.send(Method::POST, &scan, json!(order)).await;
        assert_eq!(sent.0, StatusCode::OK, "{order:?}: {}", sent.1);
        let all: Libraries = data(sent.1);
        let state = all.all[0].scan.as_ref().map(|scan| scan.state);
        assert_eq!(state, expected, "{order:?}");
    }
    let sent = console.send(Method::POST, &scan, json!(Order::Stop)).await;
    assert_eq!(sent.0, StatusCode::CONFLICT);
    assert_eq!(said(&sent.1), "The scan is over already");
    let ended = &console.libraries().await.all[0].ended;
    assert_eq!((ended[0].how, ended[0].asked), (How::Stopped, true));
    let day: Day = console.get(DAY).await;
    let done: Vec<_> =
        day.done.iter().map(|one| (one.kind, &*one.about)).collect();
    assert_eq!(done, [(Work::Scan, "Films")], "the last day knows of it");

    let path = LIBRARY.replace("{id}", &id);
    let other = Wanted {
        on: false,
        every_minutes: 90,
        ..wanted("Cinema", &[&films])
    };
    let (status, body) = console.send(Method::PUT, &path, json!(other)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = data::<Libraries>(body).all.remove(0);
    assert_eq!(
        (library.name.as_str(), library.every_minutes),
        ("Cinema", 90)
    );
    let sent = console.send(Method::POST, &scan, json!(Order::Start)).await;
    assert_eq!(sent.0, StatusCode::CONFLICT, "it is switched off");

    let (status, body) = console.send(Method::DELETE, &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(data::<Libraries>(body).all, []);
    assert!(films.join("Dune (2021)/Dune (2021).mkv").exists());
    let (status, _) = console.send(Method::DELETE, &path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_first_scan_waits_if_somebody_wants_that(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    for (name, scan) in [("Films", true), ("Series", false)] {
        let folder = media.join(name);
        fs::create_dir(&folder)?;
        let new = json!(New {
            library: wanted(name, &[&folder]),
            scan,
        });
        let (status, body) = console.send(Method::POST, LIBRARIES, new).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let all: Libraries = data(body);
        let mut all = all.all.iter();
        let library = all.find(|library| library.name == name).unwrap();
        assert_eq!(library.scan.is_some(), scan, "{name}");
        assert!(library.on, "{name}");
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_cannot_be_a_library_is_refused_in_words(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let [films, old, more] = ["films", "films/old", "more"].map(|name| {
        let folder = media.join(name);
        fs::create_dir(&folder).unwrap();
        folder
    });
    let add = async |wanted: Wanted| {
        console.send(Method::POST, LIBRARIES, json!(wanted)).await
    };
    let (status, body) = add(wanted("Films", &[&films])).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "an empty folder can be filled: {body}"
    );

    let gone = media.join("gone");
    let missing = format!("The folder {} is missing", gone.display());
    let shared = format!("Films has the folder {} already", films.display());
    for (wanted, status, words) in [
        (wanted("Old", &[&gone]), 422, missing.as_str()),
        (wanted("Old", &[&old]), 409, shared.as_str()),
        (wanted("Old", &[&media]), 409, shared.as_str()),
        (
            wanted("films", &[&more]),
            409,
            "There is a library called Films already",
        ),
        (
            wanted(" ", &[&more]),
            422,
            "Give it a name that is not too long",
        ),
        (wanted("Old", &[]), 422, "Choose at least one folder"),
        (
            wanted("Old", &[Path::new("a")]),
            422,
            "A folder of the server begins with /",
        ),
    ] {
        let sent = add(wanted.clone()).await;
        assert_eq!(sent.0.as_u16(), status, "{wanted:?}: {}", sent.1);
        assert_eq!(said(&sent.1), words);
    }
    let all = console.libraries().await;
    assert_eq!(all.all.len(), 1);

    // A folder that is away for a moment does not keep the rest from changing.
    fs::remove_dir_all(&films)?;
    let path = LIBRARY.replace("{id}", &all.all[0].id.to_string());
    let renamed = json!(wanted("Cinema", &[&films]));
    let (status, body) = console.send(Method::PUT, &path, renamed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_form_undoes_nothing_that_somebody_else_saved_meanwhile(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let [films, more] = ["films", "more"].map(|name| {
        let folder = media.join(name);
        fs::create_dir(&folder).unwrap();
        folder
    });
    let new = json!(wanted("Films", &[&films]));
    let (status, body) = console.send(Method::POST, LIBRARIES, new).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = data::<Libraries>(body).all.remove(0);
    let path = LIBRARY.replace("{id}", &library.id.to_string());
    let save = async |form: &Draft| {
        let wanted = json!(form.wanted().unwrap());
        console.send(Method::PUT, &path, wanted).await
    };

    let [mut folders, mut name] = [Draft::of(&library), Draft::of(&library)];
    folders.edit(Edit::Take(more.display().to_string()));
    let (status, body) = save(&folders).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    name.edit(Edit::Name("Cinema".into()));
    let (status, body) = save(&name).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let words = "This library was changed meanwhile. Look at it again before \
                 you save";
    assert_eq!(said(&body), words);

    let library = console.libraries().await.all.remove(0);
    assert_eq!((&*library.name, library.folders.len()), ("Films", 2));
    let mut name = Draft::of(&library);
    name.edit(Edit::Name("Cinema".into()));
    let (status, body) = save(&name).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = data::<Libraries>(body).all.remove(0);
    assert_eq!((&*library.name, library.folders.len()), ("Cinema", 2));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_is_chosen_from_those_that_are_there(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let place: Place = console.get(FOLDERS).await;
    let root = Path::new(&place.path);
    assert!(root.is_absolute() && root.is_dir(), "{place:?}");
    let gone = format!("{FOLDERS}?in={}", root.join("gone").display());
    let request = console.server.get(&gone);
    let answer = request.add_header("authorization", &console.bearer).await;
    assert_eq!(answer.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(said(&answer.json()).ends_with("is missing"));
    let climbs = format!("{FOLDERS}?in=/tmp/../etc");
    let request = console.server.get(&climbs);
    let answer = request.add_header("authorization", &console.bearer).await;
    assert_eq!(answer.status_code(), StatusCode::FORBIDDEN);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_library_that_an_administrator_may_not_see_is_never_named(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let (films, private) = (media.join("films"), media.join("private"));
    let family = private.join("family");
    let wedding = family.join("Wedding");
    fs::create_dir(&films)?;
    fs::create_dir_all(&wedding)?;
    for (name, folder) in [("Films", &films), ("Family", &family)] {
        let new = json!(wanted(name, &[folder]));
        let (status, body) = console.send(Method::POST, LIBRARIES, new).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let all = console.libraries().await.all;
    let [hidden, seen] = all.as_slice() else {
        panic!("{all:?}")
    };
    for library in [hidden, seen] {
        sqlx::query(
            "INSERT INTO orchestrator_jobs (library_id, kind, payload, \
                 priority, state, dedupe_key, last_error) \
             SELECT $1, 3, '{}', 1, state, 'metadata:l:' || $2, 'no answer' \
             FROM unnest(ARRAY['leased', 'dead_letter']) AS state",
        )
        .bind(library.id)
        .bind(library.folders[0].path.as_str())
        .execute(&pool)
        .await?;
    }
    sqlx::query(
        "INSERT INTO media_problems \
             (library_id, path, code, kind, message, source, finding) \
         VALUES ($1, $2, 'panic', 'internal', 'It broke', 'scan', false)",
    )
    .bind(hidden.id)
    .bind(wedding.to_str())
    .execute(&pool)
    .await?;
    let failed = console.get::<Jobs>(JOBS).await.failed;
    let theirs = failed.iter().find(|one| one.library == "Family").unwrap();
    sqlx::query(
        "WITH policy AS ( \
             UPDATE account_content_policies SET all_libraries = false \
         ) \
         INSERT INTO account_library_grants (account_id, library_id) \
         SELECT id, $1 FROM users",
    )
    .bind(seen.id)
    .execute(&pool)
    .await?;

    // A program puts its files into both, and one of its folders only holds
    // the hidden one.
    let connections = console.state.connections();
    let text = format!(
        "[programs.films]\nname = \"Film finder\"\n\
         address = \"http://nowhere.invalid:8080\"\nkey = \"0123456789\"\n\
         folders = {{ \"/movies\" = {films:?}, \"/home\" = {wedding:?}, \
         \"/all\" = {private:?} }}\n"
    );
    fs::create_dir_all(connections.path().parent().unwrap())?;
    fs::write(connections.path(), text)?;
    assert!(connections.refresh(), "{:?}", connections.problems());
    let program = console.get::<Connections>(CONNECTIONS).await;
    let program = program.programs.into_iter().next().unwrap();
    assert_eq!((program.folders.len(), program.hidden), (1, 2));

    let id = hidden.id.to_string();
    let gone = "There is no such library";
    for (method, path, body, words) in [
        (
            Method::PUT,
            LIBRARY,
            json!(wanted("Films 2", &[&family])),
            gone,
        ),
        (Method::DELETE, LIBRARY, Value::Null, gone),
        (Method::POST, RESET, Value::Null, gone),
        (Method::POST, SCAN, json!(Order::Start), gone),
        (
            Method::POST,
            TRY_AGAIN,
            json!(theirs.which),
            "None of them is there any more",
        ),
    ] {
        let path = path.replace("{id}", &id);
        let (status, body) = console.send(method, &path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(said(&body), words, "{path}");
    }

    // Whether a folder is there is not told either.
    let taken = |folder: &Path| {
        format!("Files in {} belong to another library", folder.display())
    };
    let guess = family.join("Funeral");
    for (name, folder, words) in [
        (
            "family",
            &films,
            "There is a library called family already".into(),
        ),
        ("New", &wedding, taken(&wedding)),
        ("New", &guess, taken(&guess)),
        ("New", &private, taken(&private)),
    ] {
        let new = json!(wanted(name, &[folder]));
        let (status, body) = console.send(Method::POST, LIBRARIES, new).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(said(&body), words);
    }
    let folders = |of: &Path| format!("{FOLDERS}?in={}", of.display());
    let place: Place = console.get(&folders(&private)).await;
    assert_eq!(place.folders, Vec::<String>::new());
    let (status, body) = console
        .send(Method::GET, &folders(&family), Value::Null)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(said(&body).ends_with("is missing"), "{body}");

    // What is wrong there is told all the same.
    fs::remove_dir_all(&family)?;
    let stop = CancellationToken::new();
    tokio::spawn(needs::watch(console.state.clone(), stop.clone()));
    let (_, body) = console.send(Method::POST, LOOK_AGAIN, Value::Null).await;
    let needs = data::<Health>(body).needs;
    let mut told: Vec<_> = needs
        .iter()
        .filter(|need| need.key.starts_with("folder:"))
        .map(|need| (need.title.as_str(), need.remedy.is_some()))
        .collect();
    told.sort();
    let unnamed = "A folder of a library that you may not see is missing";
    let empty = "A folder of Films is empty";
    assert_eq!(told, [(empty, true), (unnamed, false)]);
    let crash = needs.iter().find(|need| need.key == "jobs:crashed");
    assert_eq!(crash.unwrap().title, "The server could not finish a job");
    let jobs: Jobs = console.get(JOBS).await;
    let work = jobs.work.iter().find(|one| one.kind == "metadata").unwrap();
    let numbers = (work.running, work.failed, work.now.len());
    assert_eq!(numbers, (2, 2, 1), "nothing is missing from the numbers");

    let in_private = folders(&private);
    for path in [
        LIBRARIES,
        PEOPLE,
        JOBS,
        DAY,
        HEALTH,
        CHANGES,
        HISTORY,
        STATISTICS,
        CONNECTIONS,
        &in_private,
    ] {
        let request = console.server.get(path);
        let answer = request.add_header("authorization", &console.bearer).await;
        answer.assert_status_ok();
        let text = answer.text();
        for name in ["Family", "family", "Wedding"] {
            assert!(!text.contains(name), "{path} says {name}: {text}");
        }
    }
    stop.cancel();
    Ok(())
}

async fn with_presets(
    pool: &PgPool,
    root: &Path,
    music: Option<&Path>,
    anime: bool,
) -> Result<Console> {
    presets_with_downloads(pool, root, music, anime, 0).await
}

async fn presets_with_downloads(
    pool: &PgPool,
    root: &Path,
    music: Option<&Path>,
    anime: bool,
    days: i64,
) -> Result<Console> {
    use ferrex_settings::{
        Layer, Value,
        catalog::{experimental, folders},
    };
    let mut settings = Layer::default();
    settings.set(
        experimental::MUSIC.setting(),
        Some(Value::Switch(music.is_some())),
    );
    settings.set(experimental::ANIME.setting(), Some(Value::Switch(anime)));
    settings.set(
        experimental::OFFLINE_DAYS.setting(),
        Some(Value::Number(days)),
    );
    if let Some(music) = music {
        settings.set(
            folders::MUSIC.setting(),
            Some(Value::Text(music.display().to_string())),
        );
    }
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &ferrex_server::infra::startup::NoopStartupHooks,
        root.to_owned(),
        settings,
    )
    .await?;
    Console::start(pool, app).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn music_and_anime_follow_independent_operator_choices(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::{routes::v1::catalog as routes, types::catalog::*};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let films = root.join("Media");
    let music = root.join("Share/Records");
    let anime = films.join("Animation");
    let sibling = root.join("Share/Unrelated");
    for path in [&anime, &music, &sibling] {
        fs::create_dir_all(path)?;
    }
    let console = with_presets(&pool, &films, Some(&music), false).await?;
    assert!(!console.state.config().media.catalog_rehearsal);
    assert_eq!(console.libraries().await.presets, [Kind::Music]);
    let folder: Place = console.get(&format!("{FOLDERS}?kind=music")).await;
    assert_eq!(Path::new(&folder.path), music);
    assert!(folder.above.is_none());
    let add = |name, path: &Path, kind| {
        let mut library = wanted(name, &[path]);
        library.kind = kind;
        json!(New {
            library,
            scan: false
        })
    };
    for invalid in [
        add("Wrong", &anime, Kind::Anime),
        add("Not authorized", &sibling, Kind::Music),
        add("Wrong source", &anime, Kind::Music),
    ] {
        let (status, _) = console.send(Method::POST, LIBRARIES, invalid).await;
        assert!(status.is_client_error(), "{status}");
    }
    let (status, body) = console
        .send(Method::POST, LIBRARIES, add("Records", &music, Kind::Music))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let libraries: Libraries = data(body);
    let record = &libraries.all[0];
    assert_eq!(record.kind, Kind::Music);
    assert_eq!(record.people.len(), 1);
    let private: bool = sqlx::query_scalar(
        "SELECT private_owner_id IS NOT NULL FROM libraries WHERE id=$1",
    )
    .bind(record.id)
    .fetch_one(&pool)
    .await?;
    assert!(!private);
    // Enabling Music alone must never turn on a key or a public adapter.
    let key = json!({"name":"Household","may":format!("music:{}",record.id)});
    let denied = console
        .send(Method::POST, ferrex_console::connections::KEYS, key)
        .await;
    assert!(denied.0.is_client_error());

    let directory = console
        .server
        .get(routes::LIBRARIES)
        .add_header("authorization", &console.bearer)
        .add_header(VERSION_HEADER, VERSION)
        .await;
    let reply: CatalogReply<Directory> = data(directory.json());
    let controls = reply.value.controls.unwrap();
    assert_eq!(controls.presets, [LibraryFamily::Music]);
    assert!(!controls.create && controls.owned.is_empty());
    assert_eq!(reply.value.libraries[0].id.0, record.id);
    let action = LibraryAction::Create {
        name: "Clips".into(),
        roots: vec!["Animation".into()],
    };
    let refused = console
        .server
        .post(routes::MANAGE)
        .add_header("authorization", &console.bearer)
        .add_header(VERSION_HEADER, VERSION)
        .json(&ManageRequest {
            expected: reply.scope,
            action,
        })
        .await;
    refused.assert_status(StatusCode::NOT_FOUND);

    let mut edit = wanted("Listening", &[&music]);
    edit.kind = Kind::Music;
    edit.seen = Some(record.seen());
    let url = LIBRARY.replace("{id}", &record.id.to_string());
    assert_eq!(
        console.send(Method::PUT, &url, json!(edit)).await.0,
        StatusCode::OK
    );
    assert_eq!(
        console.send(Method::PUT, &url, json!(edit)).await.0,
        StatusCode::CONFLICT
    );
    drop(console);
    let console = with_presets(&pool, &films, None, true).await?;
    assert_eq!(console.libraries().await.presets, [Kind::Anime]);
    assert!(console.libraries().await.all.is_empty());
    let result = console
        .server
        .post(routes::PAGE)
        .add_header("authorization", &console.bearer)
        .add_header(VERSION_HEADER, VERSION)
        .json(&PageRequest {
            filter: None,
            library: LibraryId(record.id),
            cursor: None,
            limit: 10,
        })
        .await;
    result.assert_status(StatusCode::NOT_FOUND);
    let (status, body) = console
        .send(
            Method::POST,
            LIBRARIES,
            add("Animation", &anime, Kind::Anime),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shelves: Libraries = data(body);
    assert_eq!(shelves.all.len(), 1);
    assert_eq!(shelves.all[0].kind, Kind::Anime);
    drop(console);

    let both = with_presets(&pool, &films, Some(&music), true).await?;
    let libraries = both.libraries().await;
    assert_eq!(libraries.all.len(), 2);
    assert_eq!(libraries.library(record.id).unwrap().name, "Listening");
    let (status, _) = both.send(Method::DELETE, &url, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(music.is_dir());
    assert_eq!(both.libraries().await.all.len(), 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn anime_matching_preserves_existing_video_libraries(
    pool: PgPool,
) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let console = with_presets(&pool, &root, None, true).await?;
    let mut ids = Vec::new();
    for kind in [Kind::Films, Kind::Series] {
        let directory = root.join(kind.title());
        fs::create_dir_all(&directory)?;
        let mut new = wanted(kind.title(), &[&directory]);
        new.kind = kind;
        let new = New {
            library: new,
            scan: false,
        };
        let (status, body) =
            console.send(Method::POST, LIBRARIES, json!(new)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let libraries: Libraries = data(body);
        let library =
            libraries.all.iter().find(|one| one.kind == kind).unwrap();
        assert_eq!(library.anime, Some(false));
        ids.push((library.id, kind));
        let path = LIBRARY.replace("{id}", &library.id.to_string());
        let mut form = Draft::of(library);
        form.edit(Edit::Anime(true));
        let save = json!(form.wanted().unwrap());
        let (status, body) =
            console.send(Method::PUT, &path, save.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let libraries: Libraries = data(body);
        let current = libraries.library(library.id).unwrap();
        assert_eq!((current.kind, current.anime), (kind, Some(true)));
        assert_eq!(
            console.send(Method::PUT, &path, save).await.0,
            StatusCode::CONFLICT
        );
    }
    drop(console);
    let disabled = with_presets(&pool, &root, None, false).await?;
    let mut blocked = wanted("Unadvertised", &[&root]);
    blocked.anime = Some(true);
    let (status, _) = disabled
        .send(
            Method::POST,
            LIBRARIES,
            json!(New {
                library: blocked,
                scan: false
            }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let all = disabled.libraries().await;
    for &(id, kind) in &ids {
        let library = all.library(id).unwrap();
        assert_eq!((library.kind, library.anime), (kind, None));
        assert!(json!(library).get("anime").is_none());
        let mut legacy = Draft::of(library);
        legacy.edit(Edit::Name(format!("My {}", kind.title())));
        let path = LIBRARY.replace("{id}", &id.to_string());
        let (status, body) = disabled
            .send(Method::PUT, &path, json!(legacy.wanted().unwrap()))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    drop(disabled);
    let again = with_presets(&pool, &root, None, true).await?;
    let all = again.libraries().await;
    assert_eq!(all.all.len(), 2);
    for (id, kind) in ids {
        let library = all.library(id).unwrap();
        assert_eq!((library.kind, library.anime), (kind, Some(true)));
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_music_key_is_read_only_scoped_and_revocable(
    pool: PgPool,
) -> Result<()> {
    music_provider(pool, false).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "full scan and OpenSubsonic provider page boundary with 503 local tracks"]
async fn catalog_music_provider_pages(pool: PgPool) -> Result<()> {
    music_provider(pool, true).await
}

async fn music_provider(pool: PgPool, page_boundary: bool) -> Result<()> {
    use ferrex_console::connections::{KEY, KEYS, NewKey};
    use ferrex_core::{
        database::repositories::catalog::{
            CatalogFeatures, CatalogSource, PostgresCatalogRepository,
        },
        domain::scan::{
            actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
            orchestration::catalog::CatalogScanner,
        },
        types::LibraryId,
    };
    use ferrex_settings::{
        Layer, Value as Setting,
        catalog::{experimental, folders},
    };
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let media = root.join("Video");
    let music = root.join("Music");
    let first = music.join("Here");
    let second = music.join("Elsewhere");
    for dir in [&media, &first, &second] {
        fs::create_dir_all(dir)?;
    }
    let mut settings = Layer::default();
    settings.set(experimental::MUSIC.setting(), Some(Setting::Switch(true)));
    settings.set(
        experimental::MUSIC_BRIDGE.setting(),
        Some(Setting::Switch(true)),
    );
    settings.set(
        folders::MUSIC.setting(),
        Some(Setting::Text(music.display().to_string())),
    );
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &ferrex_server::infra::startup::NoopStartupHooks,
        media,
        settings,
    )
    .await?;
    let console = Console::start(&pool, app).await?;
    let scanner = CatalogScanner::new(
        PostgresCatalogRepository::new(pool.clone()).with_features(
            CatalogFeatures {
                music: true,
                ..Default::default()
            },
        ),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        std::time::Duration::ZERO,
    );
    let mut ids = Vec::new();
    for (name, folder) in [("Here", &first), ("Elsewhere", &second)] {
        let mut library = wanted(name, &[folder]);
        library.kind = Kind::Music;
        let (status, body) = console
            .send(
                Method::POST,
                LIBRARIES,
                json!(New {
                    library,
                    scan: false
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let all: Libraries = data(body);
        let id = all.all.into_iter().find(|l| l.name == name).unwrap().id;
        ids.push(id);
        let result = std::process::Command::new("ffmpeg")
            .current_dir(folder)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=mono",
                "-t",
                if page_boundary { "4" } else { "1" },
                "-metadata",
                "artist=Local Ensemble",
                "-metadata",
                "album=Example",
                "-metadata",
                "REPLAYGAIN_TRACK_GAIN=-3.50 dB",
                "-metadata",
                "genre=Fixture",
                "-metadata",
                &format!("title={name}"),
                "Silent.flac",
            ])
            .status()?;
        assert!(result.success());
        let art = std::process::Command::new("ffmpeg")
            .current_dir(folder)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=blue:size=128x128",
                "-frames:v",
                "1",
                "-threads",
                "1",
                "cover.jpg",
            ])
            .status()?;
        assert!(art.success());
        fs::write(folder.join("Set.m3u"), "Silent.flac\nSilent.flac\n")?;
        fs::write(
            folder.join("Silent.lrc"),
            "[00:00.00]Signal\n[00:00.50]End\n",
        )?;
        let report = scanner
            .full(&CatalogSource {
                id: LibraryId(id),
                family: ferrex_core::api::types::catalog::LibraryFamily::Music,
                roots: vec![folder.clone()],
                watch: false,
            })
            .await?;
        assert_eq!(report.published, 1);
    }
    let (status, body) = console
        .send(
            Method::POST,
            KEYS,
            json!({
                "name":"Receiver","may":format!("music:{}",ids[0])
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let made: NewKey = data(body);
    let path = |call: &str, fields: &str| {
        format!(
            "/rest/{call}.view?f=json&c=fixture&v=1.16.1&apiKey={}&{fields}",
            made.key
        )
    };
    let metadata = |body: Value| body["subsonic-response"].clone();
    let reply = metadata(
        console
            .server
            .get(&path("search3", "query=&songCount=500"))
            .await
            .json(),
    );
    assert_eq!(reply["status"], "ok");
    let songs = reply["searchResult3"]["song"].as_array().unwrap();
    assert_eq!(songs.len(), 1);
    assert_eq!(songs[0]["title"], "Here");
    assert_eq!(songs[0]["artists"][0]["name"], "Local Ensemble");
    assert_eq!(songs[0]["genres"][0]["name"], "Fixture");
    assert_eq!(songs[0]["replayGain"]["trackGain"], -3.5);
    for (endpoint, fields) in [
        ("getInternetRadioStations", ""),
        ("getArtists", ""),
        (
            "getAlbumList2",
            "type=alphabeticalByArtist&size=500&offset=0",
        ),
        ("getAlbumList2", "type=frequent&size=10"),
        ("getOpenSubsonicExtensions", ""),
        ("getStarred2", ""),
        ("getBookmarks", ""),
    ] {
        let answer =
            metadata(console.server.get(&path(endpoint, fields)).await.json());
        assert_eq!(answer["status"], "ok", "{endpoint}");
    }
    let item = songs[0]["id"].as_str().unwrap();
    let art_id = songs[0]["coverArt"].as_str().expect("scanned cover");
    let art = console
        .server
        .get(&path("getCoverArt", &format!("id={art_id}")))
        .await;
    art.assert_status(StatusCode::OK);
    assert!(art.as_bytes().starts_with(&[0xff, 0xd8]));
    let lists =
        metadata(console.server.get(&path("getPlaylists", "")).await.json());
    let list = lists["playlists"]["playlist"][0]["id"].as_str().unwrap();
    let order = metadata(
        console
            .server
            .get(&path("getPlaylist", &format!("id={list}")))
            .await
            .json(),
    );
    assert_eq!(order["playlist"]["entry"].as_array().unwrap().len(), 2);
    let stream = path("stream", &format!("id={item}&format=raw"));
    let response = console
        .server
        .get(&stream)
        .add_header("range", "bytes=0-3")
        .await;
    response.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.as_bytes().as_ref(), b"fLaC");
    let elsewhere:uuid::Uuid=sqlx::query_scalar("SELECT id FROM catalog_items WHERE library_id=$1 AND kind='music.recording'")
        .bind(ids[1]).fetch_one(&pool).await?;
    for (endpoint, fields, code) in [
        ("getSong", format!("id={elsewhere}"), 70),
        ("getCoverArt", format!("id=song:{elsewhere}"), 70),
        ("getLyricsBySongId", format!("id={elsewhere}"), 70),
        ("scrobble", format!("id={item}&submission=true"), 50),
        ("star", format!("id={item}"), 50),
        ("setRating", format!("id={item}&rating=5"), 50),
        ("stream", format!("id={elsewhere}"), 70),
        ("deletePlaylist", format!("id={list}"), 50),
        ("ping", "u=anna".to_owned(), 43),
    ] {
        let reply =
            metadata(console.server.get(&path(endpoint, &fields)).await.json());
        assert_eq!(reply["error"]["code"], code);
    }
    // A provider is a source reader, even when a client requests write-back.
    let facts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM catalog_history WHERE library_id=$1),
                (SELECT count(*) FROM catalog_viewers WHERE library_id=$1)",
    )
    .bind(ids[0])
    .fetch_one(&pool)
    .await?;
    assert_eq!(facts, (0, 0));
    if !page_boundary {
        listening_transfer_roundtrip(&console, &pool, ids[0]).await?;

        // Publishing a disc sheet retires the combined stream on the bridge
        // as well as in Ferrex. Each new song must serve just its own interval.
        fs::write(
            first.join("Silent.cue"),
            concat!(
                "FILE \"Silent.flac\" WAVE\n",
                "TRACK 01 AUDIO\nTITLE \"Left\"\nINDEX 01 00:00:00\n",
                "TRACK 02 AUDIO\nTITLE \"Right\"\nINDEX 01 00:00:37\n"
            ),
        )?;
        fs::write(first.join("Silent.fr.lrc"), "[00:00.75]Test\n")?;
        scanner
            .full(&CatalogSource {
                id: LibraryId(ids[0]),
                family: ferrex_core::api::types::catalog::LibraryFamily::Music,
                roots: vec![first.clone()],
                watch: false,
            })
            .await?;
        let withdrawn = metadata(console.server.get(&stream).await.json());
        assert_eq!(withdrawn["error"]["code"], 70);
        let split = metadata(
            console
                .server
                .get(&path("search3", "query=&songCount=10"))
                .await
                .json(),
        );
        let rows = split["searchResult3"]["song"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for row in rows {
            let id = row["id"].as_str().unwrap();
            assert_ne!(id, item);
            assert!(row.get("size").is_none());
            assert_eq!(row["suffix"], "flac");
            let response = console
                .server
                .get(&path("stream", &format!("id={id}&format=raw")))
                .add_header("range", "bytes=0-25")
                .await;
            response.assert_status(StatusCode::PARTIAL_CONTENT);
            let header = response.as_bytes();
            assert_eq!(&header[..4], b"fLaC");
            // The low 36 bits of this STREAMINFO field are the exact sample count.
            let count = u64::from_be_bytes(header[18..26].try_into().unwrap())
                & ((1u64 << 36) - 1);
            assert_eq!(
                count,
                if row["title"] == "Left" {
                    37 * 588
                } else {
                    38 * 588
                }
            );
            if row["title"] == "Right" {
                let data = metadata(
                    console
                        .server
                        .get(&path("getLyricsBySongId", &format!("id={id}")))
                        .await
                        .json(),
                );
                let sheets =
                    data["lyricsList"]["structuredLyrics"].as_array().unwrap();
                assert_eq!(sheets.len(), 2);
                assert_eq!(sheets[0]["line"][0]["start"], 7);
                assert_eq!(sheets[1]["lang"], "fr");
                assert_eq!(sheets[1]["line"][0]["start"], 257);
                let response = console
                    .server
                    .get(&path(
                        "stream",
                        &format!("id={id}&format=aac&maxBitRate=128"),
                    ))
                    .add_header("range", "bytes=4-7")
                    .await;
                response.assert_status(StatusCode::PARTIAL_CONTENT);
                assert_eq!(response.as_bytes().as_ref(), b"ftyp");
            }
        }
    }
    if page_boundary {
        // Keep the FLAC audio identical. Vary only the four-byte title
        // value in the generated Vorbis comment. This exercises equal
        // titles, distinct physical files and the final partial page.
        let mut bytes = fs::read(first.join("Silent.flac"))?;
        let tag = bytes
            .windows(10)
            .position(|b| b.eq_ignore_ascii_case(b"title=Here"))
            .expect("generated title")
            + 6;
        for i in 0..500 {
            bytes[tag..tag + 4]
                .copy_from_slice(format!("{:04}", i / 2).as_bytes());
            fs::write(first.join(format!("Copy{i:04}.flac")), &bytes)?;
        }
        // The last two songs share one physical file. Real provider parsers
        // must handle a size that is unknown until lossless conversion.
        let image = first.join("Image");
        fs::create_dir(&image)?;
        fs::write(image.join("Disc.flac"), &bytes)?;
        fs::write(
            image.join("Disc.cue"),
            concat!(
                "FILE \"Disc.flac\" WAVE\n",
                "TRACK 01 AUDIO\nTITLE \"First interval\"\nINDEX 01 00:00:00\n",
                "TRACK 02 AUDIO\nTITLE \"Tail interval\"\nINDEX 01 00:02:00\n"
            ),
        )?;
        fs::write(image.join("Disc.lrc"), "[00:02.50]Test\n")?;
        fs::write(image.join("Disc.fr.lrc"), "[00:02.75]Essai\n")?;
        let source = CatalogSource {
            id: LibraryId(ids[0]),
            family: ferrex_core::api::types::catalog::LibraryFamily::Music,
            roots: vec![first.clone()],
            watch: false,
        };
        let started = std::time::Instant::now();
        let report = scanner.full(&source).await?;
        eprintln!("503-track import {:?}", started.elapsed());
        assert_eq!(report.quarantined, 0);
        let mut seen = std::collections::HashSet::new();
        let mut pages = Vec::new();
        for (offset, expected) in [(0, 500), (500, 3), (503, 0)] {
            let query = format!(
                "query=&songCount=500&songOffset={offset}&artistCount=0&albumCount=0"
            );
            let started = std::time::Instant::now();
            let page = metadata(
                console.server.get(&path("search3", &query)).await.json(),
            );
            eprintln!("OpenSubsonic offset {offset} {:?}", started.elapsed());
            assert_eq!(page["status"], "ok");
            let batch = page["searchResult3"]["song"].as_array().unwrap();
            assert_eq!(batch.len(), expected);
            for song in batch {
                let id = song["id"].as_str().unwrap().to_owned();
                assert!(
                    seen.insert(id.clone()),
                    "duplicate occurrence in recording index"
                );
                pages.push(id);
            }
        }
        assert!(seen.contains(item));
        if let Some(python) = std::env::var_os("FERREX_OPENSONIC_PYTHON") {
            use std::process::Stdio;
            use tokio::io::AsyncWriteExt;
            let url = console.server.server_address().unwrap();
            let mut check = tokio::process::Command::new(python)
                .arg("-I")
                .arg("-B")
                .arg(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/fixtures/music_assistant.py"),
                )
                .args(std::env::var_os("FERREX_MA_OPENSONIC_SOURCE"))
                .env_clear()
                .kill_on_drop(true)
                .stdin(Stdio::piped())
                .spawn()?;
            let mut pipe = check.stdin.take().unwrap();
            let request =
                json!({"url":url.as_str(),"key":made.key,"item":item});
            pipe.write_all(request.to_string().as_bytes()).await?;
            drop(pipe);
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(90),
                check.wait(),
            )
            .await??;
            assert!(
                outcome.success(),
                "Music Assistant connection exercise failed"
            );
        }
        assert!(!seen.contains(&elsewhere.to_string()));
        let all = metadata(
            console
                .server
                .get(&path(
                    "search3",
                    "query=%22%22&songCount=1000&artistCount=0&albumCount=0",
                ))
                .await
                .json(),
        );
        let full = all["searchResult3"]["song"].as_array().unwrap();
        assert_eq!(
            full.iter()
                .map(|song| song["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            pages
        );
    }
    let program = console
        .server
        .get(LIBRARIES)
        .add_header("x-api-key", &made.key)
        .await;
    assert!(program.status_code().is_client_error());
    let url = KEY.replace("{id}", &made.id);
    let revoked = console
        .server
        .delete(&url)
        .add_header("authorization", &console.bearer)
        .await;
    assert!(revoked.status_code().is_success());
    let refused = metadata(console.server.get(&stream).await.json());
    assert_eq!(refused["error"]["code"], 40);
    Ok(())
}

/// Exercise real API admission and the in-process desktop playback adapters.
/// The test binds only the disposable server and never reads an operator root.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "needs the ferrex-player-ui mpv unit test executable in FERREX_CATALOG_TRIAL"]
async fn catalog_regular_desktop(pool: PgPool) -> Result<()> {
    use ferrex_core::{
        api::types::catalog::LibraryFamily,
        database::repositories::catalog::{
            CatalogFeatures, CatalogSource, PostgresCatalogRepository,
        },
        domain::scan::{
            actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
            orchestration::catalog::CatalogScanner,
        },
        types::LibraryId,
    };
    use std::{
        io::Write,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    let test =
        std::env::var_os("FERREX_CATALOG_TRIAL").expect("desktop test binary");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let media = root.join("Video");
    let anime = media.join("Series and films");
    let music = root.join("Audio");
    fs::create_dir_all(&music)?;
    fs::create_dir_all(&anime)?;
    let audio = Command::new("ffmpeg")
        .current_dir(&music)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=8",
            "-metadata",
            "artist=Signal",
            "-metadata",
            "album=Examples",
            "-metadata",
            "title=Calibration",
            "-metadata",
            "track=1",
            "Tone.flac",
        ])
        .status()?;
    assert!(audio.success());
    let next = Command::new("ffmpeg")
        .current_dir(&music)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
            "-t",
            "30",
            "-metadata",
            "artist=Signal",
            "-metadata",
            "album=Examples",
            "-metadata",
            "title=Quiet",
            "-metadata",
            "track=2",
            "Rest.flac",
        ])
        .status()?;
    assert!(next.success());
    let paired = Command::new("ffmpeg")
        .current_dir(&music)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=12:duration=30",
            "-i",
            "Rest.flac",
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            "-c:a",
            "copy",
            "-metadata",
            "title=Quiet video",
            "-metadata",
            "artist=Signal",
            "Rest screen.mkv",
        ])
        .status()?;
    assert!(paired.success());
    for filename in ["Rest.flac", "Rest screen.mkv"] {
        fs::write(
            music.join(format!("{filename}.ferrex.json")),
            r#"{"recording":"quiet-pair","same_timeline":true}"#,
        )?;
    }
    fs::write(
        music.join("Rest.lrc"),
        "[00:00.00]Start\n[00:01.00]Second\n",
    )?;
    fs::write(
        music.join("Rest.fr.lrc"),
        "[00:00.00]Début\n[00:01.00]Deux\n",
    )?;
    fs::write(
        music.join("Tone.lrc"),
        "[00:00.00]Start\n[00:01.00]Second\n",
    )?;
    let video = Command::new("ffmpeg")
        .current_dir(&anime)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=256x144:rate=12:duration=20",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono",
            "-shortest",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            "-c:a",
            "aac",
            "Harbor - 013v2.mkv",
        ])
        .status()?;
    assert!(video.success());
    fs::write(
        anime.join("Harbor - 013v2.en.srt"),
        "1\n00:00:00,100 --> 00:00:03,800\nPier\n\n",
    )?;
    fs::write(
        anime.join("Harbor - 013v2.nfo"),
        "<episodedetails><title>Tide</title></episodedetails>",
    )?;

    let console = with_presets(&pool, &media, Some(&music), true).await?;
    assert!(!console.state.config().media.catalog_rehearsal);
    let scanner = CatalogScanner::new(
        PostgresCatalogRepository::new(pool.clone()).with_features(
            CatalogFeatures {
                music: true,
                anime: true,
                ..Default::default()
            },
        ),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    for (name, kind, family, folder) in [
        ("Records", Kind::Music, LibraryFamily::Music, music),
        ("Animation", Kind::Anime, LibraryFamily::MixedVideo, anime),
    ] {
        let mut library = wanted(name, &[&folder]);
        library.kind = kind;
        let (status, reply) = console
            .send(
                Method::POST,
                LIBRARIES,
                json!(New {
                    library,
                    scan: false
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let all: Libraries = data(reply);
        let id = all.all.into_iter().find(|l| l.name == name).unwrap().id;
        let report = scanner
            .full(&CatalogSource {
                id: LibraryId(id),
                family,
                roots: vec![folder],
                watch: false,
            })
            .await?;
        assert_eq!(report.published, if name == "Records" { 3 } else { 0 });
        if name == "Animation" {
            assert_eq!(report.awaiting_review, 1);
            approve_anime(&console, id).await?;
        }
    }

    let account: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(&pool)
            .await?;
    let url = console.server.server_address().unwrap();
    let token = console.bearer.strip_prefix("Bearer ").unwrap();
    let mut child = Command::new(test)
        .args([
            "--ignored",
            "--exact",
            "domains::ui::catalog::tests::catalog_regular_desktop",
            "--nocapture",
        ])
        .env("FERREX_TEST_NULL_OUTPUT", "1")
        .env_remove("DATABASE_URL")
        .env_remove("DATABASE_URL_ADMIN")
        .env("XDG_CONFIG_HOME", root.join("client/config"))
        .env("XDG_DATA_HOME", root.join("client/data"))
        .env("XDG_CACHE_HOME", root.join("client/cache"))
        .env("XDG_STATE_HOME", root.join("client/state"))
        .stdin(Stdio::piped())
        .spawn()?;
    writeln!(
        child.stdin.take().unwrap(),
        "{} {account} {token}",
        url.as_str().trim_end_matches('/')
    )?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            assert!(status.success(), "desktop playback failed");
            break;
        }
        if start.elapsed() > Duration::from_secs(100) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("desktop playback timed out");
        }
        tokio::time::sleep(Duration::from_millis(70)).await;
    }
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.catalog_positions WHERE account_id=$1",
    )
    .bind(account)
    .fetch_one(&pool)
    .await?;
    // The two linked presentations have their own bookmarks, but the
    // switch to video and back must retain just one listening identity.
    assert_eq!(total, 4);
    let sessions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.catalog_history h JOIN ferrex.catalog_items i
           ON i.library_id=h.library_id AND i.id=h.item_id
          WHERE h.account_id=$1 AND i.title IN ('Quiet','Quiet video')"
    ).bind(account).fetch_one(&pool).await?;
    assert_eq!(sessions, 1);
    let states=sqlx::query_as::<_,(String,bool,i64,i64)>(
        "SELECT i.title,v.finished,v.plays,v.position_ms FROM ferrex.catalog_viewers v
           JOIN ferrex.catalog_items i ON i.library_id=v.library_id AND i.id=v.item_id
          WHERE v.account_id=$1 AND v.last_play IS NOT NULL ORDER BY i.title"
    ).bind(account).fetch_all(&pool).await?;
    assert_eq!(states.len(), 3, "{states:?}");
    assert_eq!(states[0], ("Calibration".into(), true, 1, 0));
    for (row, title) in states[1..].iter().zip(["Quiet", "Tide"]) {
        assert_eq!(row.0, title);
        assert!(!row.1 && row.2 == 0 && row.3 > 0, "{row:?}");
    }
    Ok(())
}

async fn listening_transfer_roundtrip(
    console: &Console,
    pool: &PgPool,
    library: uuid::Uuid,
) -> Result<()> {
    use ferrex_core::api::{routes::v1::catalog as routes, types::catalog::*};
    let directory: CatalogReply<Directory> = data(
        console
            .server
            .get(routes::LIBRARIES)
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
            .await
            .json(),
    );
    let expected = directory.scope;
    let account = expected.account_id;
    let request = |action: ListeningAction| {
        console
            .server
            .post(routes::LISTENING_TRANSFER)
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
            .json(&ListeningTransfer {
                library: LibraryId(library),
                expected: expected.clone(),
                action,
            })
    };
    let decode =
        |body: Value| data::<CatalogReply<ListeningResult>>(body).value;
    let ListeningResult::Export { mut archive, .. } =
        decode(request(ListeningAction::Export).await.json())
    else {
        panic!("missing export")
    };
    assert_eq!(archive.recordings.len(), 1);
    assert!(archive.recordings[0].path.is_none());
    assert!(
        archive.lists.is_empty(),
        "folder playlists do not belong to one account"
    );
    let record = &mut archive.recordings[0];
    record.path = Some("Silent.flac".to_owned());
    record.favorite = true;
    record.rating = 4;
    record.plays = 21;
    archive.lists.push(ListeningList {
        name: "Repeat".to_owned(),
        entries: vec![0, 0],
    });
    let preview = ListeningAction::Preview {
        archive: archive.clone(),
    };
    let ListeningResult::Preview { summary } =
        decode(request(preview.clone()).await.json())
    else {
        panic!("missing preview")
    };
    assert_eq!(
        (summary.matched, summary.preferences, summary.added_plays),
        (1, 1, 21)
    );
    let before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_viewers WHERE account_id=$1 AND library_id=$2")
        .bind(account).bind(library).fetch_one(pool).await?;
    assert_eq!(before, 0);

    let changed = ListeningAction::Import {
        archive: archive.clone(),
        check: "stale".into(),
    };
    request(changed).await.assert_status(StatusCode::CONFLICT);
    let action = ListeningAction::Import {
        archive: archive.clone(),
        check: summary.check.clone(),
    };
    for (index, op) in [action.clone(), action, preview].into_iter().enumerate()
    {
        let ListeningResult::Imported {
            summary: saved,
            repeated,
            latest: true,
        } = decode(request(op).await.json())
        else {
            panic!("missing import receipt")
        };
        assert_eq!(saved, summary);
        assert_eq!(repeated, index > 0);
    }
    let ListeningResult::Export { archive: saved, .. } =
        decode(request(ListeningAction::Export).await.json())
    else {
        panic!("missing archive")
    };
    assert_eq!(
        (saved.recordings[0].rating, saved.recordings[0].plays),
        (4, 21)
    );
    assert_eq!(saved.lists.len(), 1);
    assert_eq!(saved.lists[0].entries, [0, 0]);
    sqlx::query("UPDATE catalog_viewers SET plays=plays+2, favorite=false, rating=5,edit_revision=edit_revision+1
        WHERE account_id=$1 AND library_id=$2")
        .bind(account).bind(library).execute(pool).await?;
    for _ in 0..2 {
        request(ListeningAction::Undo {
            snapshot: archive.snapshot,
        })
        .await
        .assert_status_ok();
    }
    let ListeningResult::Export { archive: after, .. } =
        decode(request(ListeningAction::Export).await.json())
    else {
        panic!("missing archive")
    };
    assert_eq!(
        (after.recordings[0].rating, after.recordings[0].plays),
        (5, 2)
    );
    assert!(!after.recordings[0].favorite);
    assert!(after.lists.is_empty());
    request(ListeningAction::Preview { archive })
        .await
        .assert_status(StatusCode::CONFLICT);
    Ok(())
}

#[cfg(target_os = "linux")]
#[path = "fixtures/catalog_video.rs"]
mod catalog_video;

/// Exercise the real scan scheduler and admin console with no metadata key.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_local_video_profile_needs_review_before_publication(
    pool: PgPool,
) -> Result<()> {
    use ferrex_console::review::{
        CASE, Case, DECIDE, Decided, Decision, REVIEW, Review, Verdict,
    };
    use std::{process::Command, time::Duration};
    use tokio::time::sleep;
    async fn wait_for(
        console: &Console,
        n: usize,
    ) -> Result<Vec<ferrex_console::review::Item>> {
        for _ in 0..400 {
            let review: Review =
                console.get(&format!("{REVIEW}?group=unmatched")).await;
            if review
                .items
                .iter()
                .filter(|row| row.local_version.is_some())
                .count()
                == n
            {
                return Ok(review
                    .items
                    .into_iter()
                    .filter(|row| row.local_version.is_some())
                    .collect());
            }
            sleep(Duration::from_millis(125)).await;
        }
        let open: Review =
            console.get(&format!("{REVIEW}?group=unmatched")).await;
        let observed:Vec<(String,String,String)>=sqlx::query_as(
            "SELECT subject,how,grade FROM ferrex.match_decisions ORDER BY subject")
            .fetch_all(console.state.postgres().pool()).await?;
        anyhow::bail!(
            "waiting for {n} local proposals, got {:?}, {observed:?}",
            open.items
        );
    }
    async fn approve(
        console: &Console,
        items: &[ferrex_console::review::Item],
    ) -> Result<()> {
        let ids: Vec<_> = items.iter().map(|row| row.id.clone()).collect();
        let versions = items
            .iter()
            .map(|row| (row.id.clone(), row.local_version.unwrap()))
            .collect();
        let action = Decision {
            ids: ids.clone(),
            verdict: Verdict::PublishLocal { versions },
        };
        let (status, body) =
            console.send(Method::POST, DECIDE, json!(action)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let done: Decided = data(body);
        assert_eq!((done.done, done.refused), (ids, vec![]));
        Ok(())
    }
    async fn counts(pool: &PgPool) -> Result<(i64, i64, i64)> {
        Ok(sqlx::query_as("SELECT
            (SELECT count(*) FROM movie_references WHERE local_watch_id IS NOT NULL),
            (SELECT count(*) FROM series WHERE local_watch_id IS NOT NULL),
            (SELECT count(*) FROM episode_references WHERE tmdb_series_id IS NULL)")
            .fetch_one(pool).await?)
    }
    let pool = sqlx::postgres::PgPoolOptions::new()
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ferrex.catalog_anime='on'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await?;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let console = presets_with_downloads(&pool, &root, None, true, 7).await?;
    assert!(!console.state.metadata_provider().is_configured());
    console
        .state
        .scan_control()
        .orchestrator()
        .actors()
        .enable_anime_profiles(&console.state.unit_of_work());
    console.state.scan_control().orchestrator().start().await?;
    let film =
        root.join("Films/Distant Beacon (2031)/Distant Beacon (2031).mkv");
    let series = root.join("Shows/Rain Ladder/Season 01");
    fs::create_dir_all(film.parent().unwrap())?;
    fs::create_dir_all(&series)?;
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=64x36:r=4:d=2",
            "-c:v",
            "mpeg4",
        ])
        .arg(&film)
        .status()?;
    anyhow::ensure!(made.success(), "no fixture");
    fs::write(
        film.with_extension("nfo"),
        "<movie><title>Distant Beacon</title><year>2031</year></movie>",
    )?;
    for n in [1, 2] {
        fs::copy(&film, series.join(format!("Rain Ladder S01E{n:02}.mkv")))?;
    }
    for (name, kind) in [("Films", Kind::Films), ("Shows", Kind::Series)] {
        let mut library = wanted(name, &[&root.join(name)]);
        library.kind = kind;
        library.anime = Some(true);
        let (status, body) = console
            .send(
                Method::POST,
                LIBRARIES,
                json!(New {
                    library,
                    scan: true
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let first = wait_for(&console, 2).await?;
    assert_eq!(counts(&pool).await?, (0, 0, 0));
    for item in &first {
        let case: Case = console.get(&CASE.replace("{id}", &item.id)).await;
        assert!(
            case.can
                .iter()
                .any(|one| matches!(one, Verdict::PublishLocal { .. }))
        );
        assert!(case.shoko.is_none());
        let path = ferrex_console::review::SHOKO.replace("{id}", &item.id);
        let (status, _) = console
            .send(Method::POST, &path, json!(item.local_version))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // A profile can change after selection, before the Publish action.
    let saved = &first[0];
    let stale = Decision {
        ids: vec![saved.id.clone()],
        verdict: Verdict::PublishLocal {
            versions: [(saved.id.clone(), saved.local_version.unwrap())].into(),
        },
    };
    sqlx::query("UPDATE ferrex.libraries SET anime_profile=false WHERE id=$1")
        .bind(saved.library)
        .execute(&pool)
        .await?;
    let case: Case = console.get(&CASE.replace("{id}", &saved.id)).await;
    assert!(
        !case
            .can
            .iter()
            .any(|one| matches!(one, Verdict::PublishLocal { .. }))
    );
    let remaining = wait_for(&console, 1).await?;
    assert_ne!(remaining[0].library, saved.library);
    let (status, body) = console.send(Method::POST, DECIDE, json!(stale)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result: Decided = data(body);
    assert!(result.done.is_empty() && result.refused.len() == 1);
    assert_eq!(counts(&pool).await?, (0, 0, 0));
    sqlx::query("UPDATE ferrex.libraries SET anime_profile=true WHERE id=$1")
        .bind(saved.library)
        .execute(&pool)
        .await?;
    let enabled = wait_for(&console, 2).await?;
    approve(&console, &enabled).await?;
    let episodes = wait_for(&console, 2).await?;
    assert!(
        episodes
            .iter()
            .all(|row| row.name.contains("S01E") && row.why.ends_with(".mkv"))
    );
    assert!(episodes[0].local_episode_of.is_some());
    assert_eq!(episodes[0].local_episode_of, episodes[1].local_episode_of);
    let episode = &episodes[0];
    let details: Case = console.get(&CASE.replace("{id}", &episode.id)).await;
    assert_eq!(details.item.local_episode_of, episode.local_episode_of);
    let lookup = ferrex_console::review::SEARCH.replace("{id}", &episode.id);
    let candidates: Vec<ferrex_console::review::Candidate> =
        console.get(&format!("{lookup}?for=Harbor")).await;
    assert!(candidates.is_empty());
    assert_eq!(counts(&pool).await?.2, 0);
    approve(&console, &episodes).await?;
    for _ in 0..400 {
        if counts(&pool).await? == (1, 1, 2) {
            break;
        }
        sleep(Duration::from_millis(125)).await;
    }
    assert_eq!(counts(&pool).await?, (1, 1, 2));
    let decisions = wait_for(&console, 0).await?;
    assert!(decisions.is_empty());
    let inspected: Review =
        console.get(&format!("{REVIEW}?group=decided")).await;
    assert_eq!(inspected.items.len(), 4);
    exercise_profile_download(&console, &pool, &film).await?;
    exercise_profile_download(
        &console,
        &pool,
        &series.join("Rain Ladder S01E01.mkv"),
    )
    .await?;
    Ok(())
}

async fn approve_anime(console: &Console, library: uuid::Uuid) -> Result<()> {
    use ferrex_console::review::local::PATH;
    use ferrex_core::api::types::catalog::{
        LocalReviewPage, LocalRevision, ReviewLocal, ReviewLocalRequest,
    };
    async fn send(
        console: &Console,
        library: uuid::Uuid,
        action: ReviewLocal,
    ) -> LocalReviewPage {
        let (status, body) = console
            .send(
                Method::POST,
                PATH,
                json!(ReviewLocalRequest { library, action }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        data(body)
    }
    let pending = send(
        console,
        library,
        ReviewLocal::Awaiting {
            query: String::new(),
            after: None,
        },
    )
    .await;
    assert_eq!(pending.entries.len(), 1);
    assert!(pending.entries[0].awaiting_review);
    for commit in [false, true] {
        let result = send(
            console,
            library,
            ReviewLocal::Revise {
                targets: vec![pending.entries[0].target.clone()],
                revision: LocalRevision::Publish,
                commit,
            },
        )
        .await;
        assert_eq!(result.applied, commit);
        assert_eq!(result.entries[0].awaiting_review, !commit);
    }
    Ok(())
}

/// Normal playback still opens a film ticket. A download needs a distinct
/// transfer and permit even under the same authenticated session.
async fn exercise_profile_download(
    console: &Console,
    pool: &PgPool,
    path: &Path,
) -> Result<()> {
    use ferrex_core::api::{routes::v1::catalog as routes, types::catalog::*};
    use uuid::Uuid;
    let directory: CatalogReply<Directory> = data(
        console
            .server
            .get(routes::LIBRARIES)
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
            .await
            .json(),
    );
    let (library,item,file):(Uuid,Uuid,Uuid)=sqlx::query_as(
        "SELECT library_id,media_id,id FROM media_files WHERE file_path=$1 AND is_available")
        .bind(path.to_str().unwrap()).fetch_one(pool).await?;
    let controls = directory.value.controls.as_ref().unwrap();
    assert_eq!(controls.offline_days, 7);
    assert!(controls.profile_downloads);
    assert!(controls.anime_profiles.contains(&LibraryId(library)));
    let target = ItemRef {
        library: LibraryId(library),
        item: ItemId(item),
    };
    let open = OpenRequest {
        target,
        edition: Some(EditionId(item)),
        rendition: Some(RenditionId(file)),
        presentation: Presentation::Video,
        outputs: Outputs {
            video: true,
            audio: true,
            ..Default::default()
        },
    };
    let post = |endpoint: &str| {
        console
            .server
            .post(endpoint)
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
    };
    let online = post(routes::OPEN).json(&open).await;
    online.assert_status_ok();
    let ticket: CatalogReply<OpenPlan> = data(online.json());
    assert_eq!(ticket.value.delivery, Delivery::FilmTicket);
    assert!(ticket.value.lease.is_none());
    let answer = post(routes::PROFILE_OPEN).json(&open).await;
    answer.assert_status_ok();
    let plan = data::<CatalogReply<OpenPlan>>(answer.json()).value;
    assert_eq!(plan.delivery, Delivery::CatalogResource);
    assert_eq!(plan.manifest.parts[0].duration_ms, Some(2_000));
    if ticket.value.manifest.parts[0].duration_ms.is_none() {
        let found:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM media_inspections WHERE media_file_id=$1 AND facts IS NOT NULL)").bind(file).fetch_one(pool).await?;
        assert!(
            found,
            "a newly approved file must use the playback inspector"
        );
    }
    let lease = plan.lease.unwrap().id;
    let part = &plan.manifest.parts[0];
    let resource = ResourceRequest {
        target,
        edition: plan.manifest.edition,
        rendition: plan.manifest.rendition,
        part: part.id,
        asset_revision: part.asset_revision,
        manifest_revision: plan.manifest.revision,
        lease_id: lease,
    };
    let url = format!("{}/offline", resource.path());
    let get = |path: &str, proof: Uuid| {
        console
            .server
            .get(path)
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
            .add_header(LEASE_HEADER, proof.to_string())
            .add_header("range", "bytes=0-31")
    };
    let subs = format!("{url}/subtitles");
    fs::write(
        path.with_extension("en.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nPier marker\n",
    )?;
    assert!(get(&subs, lease).await.status_code().is_client_error());
    assert!(get(&url, lease).await.status_code().is_client_error());
    let request = OfflineRequest {
        expected: directory.scope,
        installation: Uuid::new_v4(),
        resource: resource.clone(),
        audio_kbps: None,
    };
    assert!(
        post(routes::OFFLINE)
            .json(&request)
            .await
            .status_code()
            .is_client_error()
    );
    let issued = post(routes::PROFILE_PERMIT).json(&request).await;
    issued.assert_status_ok();
    let permit = data::<CatalogReply<OfflinePermit>>(issued.json()).value;
    assert_eq!(permit.expires_ms - permit.issued_ms, 604_800_000);
    assert!(get(&url, permit.id).await.status_code().is_client_error());
    assert!(get(&subs, permit.id).await.status_code().is_client_error());
    let rows = get(&subs, lease).await;
    rows.assert_status_ok();
    let tracks: Value = rows.json();
    let id = tracks[0]["id"].as_str().expect("subtitle");
    let captions = get(&format!("{subs}/{id}"), lease).await;
    captions.assert_status_ok();
    assert!(captions.text().contains("Pier marker"));
    assert!(
        get(&resource.path(), lease)
            .await
            .status_code()
            .is_client_error()
    );
    let got = get(&url, lease).await;
    got.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(got.as_bytes().as_ref(), &fs::read(path)?[..32]);
    let event = OfflineReport {
        expected: request.expected,
        event: OfflineEvent {
            operation_id: Uuid::new_v4(),
            installation: request.installation,
            permit: permit.id,
            target,
            observed_ms: permit.issued_ms + 1000,
            played_ms: 900,
            source_ms: 900,
            expected_revision: 0,
            write_position: true,
            finished: false,
        },
    };
    for _ in 0..2 {
        let answer = post(routes::PROFILE_EVENT).json(&event).await;
        answer.assert_status_ok();
        let receipt = data::<CatalogReply<OfflineReceipt>>(answer.json()).value;
        assert_eq!(receipt.revision, Some(1));
    }
    Ok(())
}

/// The reviewer approves exactly the returned subset. A third file with
/// no provider coordinates must stay invisible, including on rescan.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_review_provider_preview_is_scoped_and_publishes_once(
    pool: PgPool,
) -> Result<()> {
    use axum::{Json, Router, http::Uri};
    use ferrex_console::review::local::PATH;
    use ferrex_core::{
        api::types::catalog::*,
        database::repositories::catalog::{
            CatalogFeatures, CatalogSource, PostgresCatalogRepository,
        },
        domain::scan::{
            actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
            orchestration::catalog::CatalogScanner,
        },
        infra::media::providers::tmdb_api_provider::MetadataChoice,
    };
    use ferrex_settings::{Layer, Value as Setting, catalog::experimental};
    use std::{
        process::Command,
        sync::{Arc, Mutex},
        time::Duration,
    };
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let folder = root.join("Unsorted");
    fs::create_dir(&folder)?;
    let first = folder.join("Harbor S02E01.mkv");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=64x36:r=4:d=2",
                "-c:v",
                "mpeg4"
            ])
            .arg(&first)
            .status()?
            .success()
    );
    for episode in 1..=3 {
        let file = folder.join(format!("Harbor S02E0{episode}.mkv"));
        if episode != 1 {
            fs::copy(&first, &file)?;
        }
        fs::write(file.with_extension("ferrex.json"),json!({
            "series":"Harbor","season":2,"episode":episode.to_string(),"title":format!("Internal label {episode}")
        }).to_string())?;
    }
    let original = with_presets(&pool, &root, None, true).await?;
    let mut library = wanted("Screening", &[&folder]);
    library.kind = Kind::Anime;
    let (status, body) = original
        .send(
            Method::POST,
            LIBRARIES,
            json!(New {
                library,
                scan: false
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = data::<Libraries>(body)
        .all
        .into_iter()
        .find(|r| r.name == "Screening")
        .unwrap()
        .id;
    let source = CatalogSource {
        id: LibraryId(library),
        family: LibraryFamily::MixedVideo,
        roots: vec![folder],
        watch: false,
    };
    let scanner = CatalogScanner::new(
        PostgresCatalogRepository::new(pool.clone()).with_features(
            CatalogFeatures {
                anime: true,
                ..Default::default()
            },
        ),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let report = scanner.full(&source).await?;
    assert_eq!((report.published, report.awaiting_review), (0, 3));
    let pending = ReviewLocalRequest {
        library,
        action: ReviewLocal::Awaiting {
            query: String::new(),
            after: None,
        },
    };
    let (status, body) =
        original.send(Method::POST, PATH, json!(&pending)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let waiting = data::<LocalReviewPage>(body);
    assert_eq!(waiting.entries.len(), 3);
    assert!(waiting.source.is_none());
    let request = |action| json!(ReviewLocalRequest { library, action });
    let targets: Vec<_> =
        waiting.entries.iter().map(|r| r.target.clone()).collect();
    let lookup = |commit| {
        request(ReviewLocal::Revise {
            targets: targets.clone(),
            revision: LocalRevision::CheckTmdb {
                query: "tv/91".into(),
                group: None,
            },
            commit,
        })
    };
    assert!(
        original
            .send(Method::POST, PATH, lookup(false))
            .await
            .0
            .is_client_error()
    );
    drop(original);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let routes=Router::new().fallback(move |uri:Uri|{
        let calls=seen.clone();
        async move{
            calls.lock().unwrap().push(uri.path().to_string());
            Json(match uri.path() {
                "/tv/91"=>json!({"id":91,"name":"Harbor","original_name":"Port"}),
                "/tv/91/season/2"=>json!({"season_number":2,"episodes":[
                    {"id":801,"season_number":2,"episode_number":1,"name":"Arrival"},
                    {"id":802,"season_number":2,"episode_number":2,"name":"Night"}
                ]}),
                _=>json!({})
            })
        }
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", socket.local_addr()?);
    let listening =
        tokio::spawn(async move { axum::serve(socket, routes).await });
    let mut settings = Layer::default();
    settings.set(experimental::ANIME.setting(), Some(Setting::Switch(true)));
    settings.set(
        experimental::REVIEW_SOURCES.setting(),
        Some(Setting::Text(
            json!({
                "tmdb":{"libraries":[library]}
            })
            .to_string(),
        )),
    );
    let app = common::build_test_app_with_presets(
        pool.clone(),
        &ferrex_server::infra::startup::NoopStartupHooks,
        root,
        settings,
    )
    .await?;
    let console = Console::start(&pool, app).await?;
    let provider = console.state.metadata_provider();
    provider.ask_at(&address);
    provider.choose(MetadataChoice {
        api_key: Some("local-fixture-key-for-a-test-only".into()),
        ..Default::default()
    });
    assert!(
        console
            .send(Method::POST, PATH, lookup(true))
            .await
            .0
            .is_client_error()
    );
    assert!(calls.lock().unwrap().is_empty());
    let (status, body) = console.send(Method::POST, PATH, lookup(false)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let preview = data::<LocalReviewPage>(body);
    assert_eq!(preview.source, Some(LookupSource::Tmdb));
    assert_eq!(preview.suggestions.len(), 2);
    assert!(!preview.applied);
    assert_eq!(*calls.lock().unwrap(), ["/tv/91", "/tv/91/season/2"]);
    let published = || {
        sqlx::query_scalar::<_,i64>(
        "SELECT count(*) FROM catalog_entries WHERE library_id=$1 AND kind='tv.episode' AND available"
    ).bind(library)
    };
    assert_eq!(published().fetch_one(&pool).await?, 0);
    let hits: Vec<_> = targets
        .iter()
        .filter(|v| preview.suggestions.iter().any(|hit| hit.id == v.id))
        .cloned()
        .collect();
    let apply = request(ReviewLocal::Revise {
        targets: hits,
        revision: LocalRevision::Matched(preview.suggestions),
        commit: true,
    });
    let (status, body) = console.send(Method::POST, PATH, apply.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(data::<LocalReviewPage>(body).applied);
    assert_eq!(published().fetch_one(&pool).await?, 2);
    assert!(
        console
            .send(Method::POST, PATH, apply)
            .await
            .0
            .is_client_error()
    );
    scanner.full(&source).await?;
    assert_eq!(published().fetch_one(&pool).await?, 2);
    let (status, body) = console.send(Method::POST, PATH, json!(pending)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let waiting = data::<LocalReviewPage>(body);
    assert_eq!(waiting.entries.len(), 1);
    assert!(waiting.entries[0].awaiting_review);
    assert_eq!(calls.lock().unwrap().len(), 2);
    // A manual assignment of the last file is reviewed independently.
    let remaining = waiting.entries[0].target.clone();
    let confirm = |target: ReviewVersion| {
        request(ReviewLocal::Revise {
            targets: vec![target],
            revision: LocalRevision::Publish,
            commit: true,
        })
    };
    let (status, body) = console
        .send(Method::POST, PATH, confirm(remaining.clone()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = || {
        sqlx::query_scalar::<_,String>(
        "SELECT title FROM catalog_entries WHERE library_id=$1 AND id=$2 AND available"
    ).bind(library).bind(remaining.id)
    };
    let original = name().fetch_one(&pool).await?;
    let tags = source.roots[0].join("Harbor S02E03.ferrex.json");
    let update = |n: u16| {
        fs::write(&tags,json!({
        "series":"Harbor","season":2,"episode":n.to_string(),"title":format!("Revised release {n}")
    }).to_string())
    };
    update(4)?;
    assert_eq!(scanner.full(&source).await?.awaiting_review, 1);
    assert_eq!(name().fetch_one(&pool).await?, original);
    let inbox = || {
        json!(ReviewLocalRequest {
            library,
            action: ReviewLocal::Awaiting {
                query: String::new(),
                after: None
            }
        })
    };
    let current = data::<LocalReviewPage>(
        console.send(Method::POST, PATH, inbox()).await.1,
    );
    let changed = current.entries.first().unwrap();
    assert_eq!(changed.target.id, remaining.id);
    assert!(changed.current.contains("Published"));
    update(5)?;
    assert!(
        console
            .send(Method::POST, PATH, confirm(changed.target.clone()))
            .await
            .0
            .is_client_error()
    );
    assert_eq!(scanner.full(&source).await?.awaiting_review, 1);
    assert!(
        console
            .send(Method::POST, PATH, confirm(changed.target.clone()))
            .await
            .0
            .is_client_error()
    );
    assert_eq!(name().fetch_one(&pool).await?, original);
    let current = data::<LocalReviewPage>(
        console.send(Method::POST, PATH, inbox()).await.1,
    );
    let revised = current.entries[0].target.clone();
    assert!(revised.revision > changed.target.revision);
    let (status, body) =
        console.send(Method::POST, PATH, confirm(revised)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(name().fetch_one(&pool).await?, "Revised release 5");
    assert_eq!(published().fetch_one(&pool).await?, 3);
    assert_eq!(scanner.full(&source).await?.awaiting_review, 0);
    assert_eq!(calls.lock().unwrap().len(), 2);
    listening.abort();
    Ok(())
}
