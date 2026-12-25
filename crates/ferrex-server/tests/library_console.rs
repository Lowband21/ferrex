//! An administrator looks after libraries in the console.

use anyhow::Result;
use axum::http::{Method, StatusCode};
use console::{Console, data};
use ferrex_console::{
    day::{DAY, Day, Kind as Work},
    libraries::{
        FOLDERS, How, Kind, LIBRARIES, LIBRARY, Libraries, Order, Place, SCAN,
        State, Wanted,
    },
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, path::Path};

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
