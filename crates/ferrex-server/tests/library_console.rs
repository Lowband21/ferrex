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
