//! Keys for other programs, from their side and from the console's.

use anyhow::Result;
use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use console::{Console, data};
use ferrex_console::{
    backup,
    connections::{self, Connections, Key, NewKey},
    health, people,
};
use ferrex_server::{
    handlers::users::{UserService, user_service::CreateUserParams},
    infra::{connections::watch, http_app::create_app},
};
use ferrex_settings::wire::{self, HistoryEntry};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    fs, io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;

impl Console {
    async fn make_key(&self, name: &str, may: &str) -> NewKey {
        self.make_key_as(&self.bearer, name, may).await
    }

    async fn make_key_as(&self, who: &str, name: &str, may: &str) -> NewKey {
        let wanted = json!({"name": name, "may": may});
        let request = self.server.post(connections::KEYS).json(&wanted);
        let answer = request.add_header("authorization", who).await;
        answer.assert_status(StatusCode::CREATED);
        data(answer.json())
    }

    async fn keys(&self) -> Vec<Key> {
        self.get::<Connections>(connections::CONNECTIONS).await.keys
    }

    /// What a program with this key is told, and why if it is refused.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        key: &str,
    ) -> (StatusCode, String) {
        let request = self.server.method(method, path);
        let request = request.add_header("user-agent", "Homepage/1.0 (linux)");
        let answer = request.add_header("x-api-key", key).await;
        let why = serde_json::from_str::<Value>(&answer.text());
        let why = why.map(|body| body["error"]["message"].clone());
        let why = why.unwrap_or_default();
        (
            answer.status_code(),
            why.as_str().unwrap_or_default().to_owned(),
        )
    }

    async fn look(&self, key: &str) -> StatusCode {
        self.ask(Method::GET, health::HEALTH, key).await.0
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_program_sees_what_its_key_opens_until_it_is_revoked(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let NewKey { id, key } = console.make_key("Homepage", "look").await;
    assert_eq!(console.keys().await[0].used, None);

    assert_eq!(console.look(&key).await, StatusCode::OK);
    let in_address = format!("{}?apikey={key}", health::HEALTH);
    console.server.get(&in_address).await.assert_status_ok();
    for (method, path) in [
        (Method::GET, wire::SETTINGS),
        (Method::GET, "/api/v1/users/me"),
        (Method::POST, backup::BACKUPS),
        (Method::POST, connections::KEYS),
    ] {
        let (status, why) = console.ask(method, path, &key).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(why, "This key may only look at the state of the server");
    }

    let known = console.keys().await.remove(0);
    let used = known.used.unwrap();
    assert_eq!(used.from.as_deref(), Some("127.0.0.1"));
    assert_eq!(used.by.as_deref(), Some("Homepage/1.0"));
    assert_eq!(known.made_by.as_deref(), Some("Anna"));
    let all: Value = console.get(connections::CONNECTIONS).await;
    assert!(!all.to_string().contains("sha256"), "not even its hash");

    let revoke = connections::KEY.replace("{id}", &id);
    let request = console.server.delete(&revoke);
    let left = request.add_header("authorization", &console.bearer).await;
    assert_eq!(data::<Connections>(left.json()).keys, []);
    let (status, why) = console.ask(Method::GET, health::HEALTH, &key).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(why.contains("revoked"), "{why}");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_a_program_does_has_the_name_of_its_key(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let made = console.make_key("Nightly script", "everything").await;
    let change = json!({"changes": [
        {"key": "scanning.watch.every", "value": "5m"},
    ]});
    let request = console.server.put(wire::SETTINGS).json(&change);
    request
        .add_header("x-api-key", &made.key)
        .await
        .assert_status_ok();
    let history: Vec<HistoryEntry> = console.get(wire::HISTORY).await;
    assert_eq!(history[0].by, "Nightly script (key)");
    let recorded: Vec<(Option<Uuid>, Option<String>, String)> = sqlx::query_as(
        "SELECT actor_id, actor_name, summary FROM server_changes
             ORDER BY changed_at, id",
    )
    .fetch_all(&pool)
    .await?;
    let [.., first, second] = &recorded[..] else {
        panic!("{recorded:?}")
    };
    let (who, what) = (first.1.as_deref(), first.2.as_str());
    assert_eq!((who, what), (Some("anna"), "Made the key Nightly script"));
    let who = (second.0, second.1.as_deref());
    assert_eq!(who, (None, Some("Nightly script (key)")), "no account");

    for path in [connections::KEYS, people::PEOPLE] {
        let (status, why) = console.ask(Method::POST, path, &made.key).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(why, "No key may do this. Sign in with an account");
    }
    let easier = json!({"changes": [
        {"key": "sign_in.everyone.length", "value": 1},
    ]});
    let request = console.server.put(wire::SETTINGS).json(&easier);
    let refused = request.add_header("x-api-key", &made.key).await;
    refused.assert_status(StatusCode::FORBIDDEN);
    Ok(())
}

/// Nobody would ever see a key whose answer is an error.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_key_that_cannot_be_recorded_is_not_made(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    sqlx::raw_sql(
        "CREATE FUNCTION no_room() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE EXCEPTION 'the disk is full'; END $$;
         CREATE TRIGGER no_room BEFORE INSERT ON server_changes
         FOR EACH ROW EXECUTE FUNCTION no_room();",
    )
    .execute(&pool)
    .await?;
    let wanted = json!({"name": "Homepage", "may": "look"});
    let request = console.server.post(connections::KEYS).json(&wanted);
    let answer = request.add_header("authorization", &console.bearer).await;
    answer.assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(console.keys().await, []);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_edit_of_the_file_is_on_record(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    console.make_key("Homepage", "look").await;
    let file = console.state.connections().path();
    let text = fs::read_to_string(&file)?;
    fs::write(&file, text.replace("\"look\"", "\"everything\""))?;

    let stop = CancellationToken::new();
    let watching = tokio::spawn(watch(console.state.clone(), stop.clone()));
    let recorded = async {
        loop {
            let edit: Option<(Option<String>, String, Value, Value)> =
                sqlx::query_as(
                    "SELECT actor_name, summary, before, after
                     FROM server_changes
                     WHERE action = 'connection.change_key'",
                )
                .fetch_optional(&pool)
                .await?;
            if let Some(edit) = edit {
                return anyhow::Ok(edit);
            }
            sleep(Duration::from_millis(50)).await;
        }
    };
    let recorded = timeout(Duration::from_secs(10), recorded).await;
    let (who, what, before, after) = recorded??;
    stop.cancel();
    watching.await?;
    let words = "Edited connections.toml: changed the key Homepage (opens)";
    assert_eq!((who, &*what), (None, words));
    let opens = |what: &str| json!({ "opens": what });
    assert_eq!((before, after), (opens("Look"), opens("Everything")));
    Ok(())
}

/// A pipe says nothing until somebody writes into it, like a disk that hangs.
#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_disk_that_hangs_holds_up_nobody(pool: PgPool) -> Result<()> {
    use rustix::fs::{CWD, Mode, mkfifoat};
    use std::{io::Write, sync::mpsc, thread};
    let console = Console::open(&pool).await?;
    let made = console.make_key("Homepage", "look").await;
    let file = console.state.connections().path();
    let text = fs::read(&file)?;
    fs::remove_file(&file)?;
    mkfifoat(CWD, &file, Mode::RWXU)?;
    let (tell, told) = mpsc::channel();
    let disk = thread::spawn(move || {
        // Goes on once somebody waits for what is in the file.
        let mut pipe = fs::File::options().write(true).open(&file)?;
        fs::remove_file(&file)?;
        fs::write(&file, &text)?;
        let in_time = told.recv_timeout(Duration::from_secs(10)).is_ok();
        pipe.write_all(&text)?;
        io::Result::Ok(in_time)
    });

    let stop = CancellationToken::new();
    let watching = tokio::spawn(watch(console.state.clone(), stop.clone()));
    assert_eq!(console.look(&made.key).await, StatusCode::OK);
    tell.send(())?;
    let disk = tokio::task::spawn_blocking(|| disk.join().unwrap());
    assert!(disk.await??, "everybody had to wait for the disk");
    stop.cancel();
    watching.await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_key_falls_with_the_administrator_who_made_it(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let role = sqlx::query_scalar("SELECT id FROM roles WHERE name='admin'")
        .fetch_one(&pool)
        .await?;
    let ben = CreateUserParams {
        username: "ben".into(),
        display_name: "Ben".into(),
        password: "Password#123".into(),
        is_active: true,
        role_ids: vec![role],
        ..Default::default()
    };
    let ben = UserService::new(&console.state).create_user(ben).await?;
    let login = json!({"username": "ben", "password": "Password#123"});
    let answer = console.server.post("/api/v1/auth/login").json(&login).await;
    let token = answer.json::<Value>()["data"]["access_token"].clone();
    let bens = format!("Bearer {}", token.as_str().unwrap());
    let made = console.make_key_as(&bens, "Homepage", "look").await;
    assert_eq!(console.look(&made.key).await, StatusCode::OK);

    sqlx::query("DELETE FROM user_roles WHERE user_id = $1")
        .bind(ben.id)
        .execute(&pool)
        .await?;
    assert_eq!(console.look(&made.key).await, StatusCode::FORBIDDEN);
    let problem = console.keys().await.remove(0).problem;
    let why = "Ben, who made it, is no administrator now";
    assert_eq!(problem.as_deref(), Some(why));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn whoever_guesses_keys_has_to_wait(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let made = console.make_key("Homepage", "look").await;
    // A program that was not told of a new key is no danger to the others.
    for _ in 0..15 {
        let old = console.look("an old key").await;
        assert_eq!(old, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(console.look(&made.key).await, StatusCode::OK);
    for guess in 1..10 {
        let guessed = console.look(&format!("guess {guess}")).await;
        assert_eq!(guessed, StatusCode::UNAUTHORIZED);
    }
    let wait = StatusCode::TOO_MANY_REQUESTS;
    assert_eq!(console.look("guess 10").await, wait);
    assert_eq!(console.look(&made.key).await, wait);
    let _: Connections = console.get(connections::CONNECTIONS).await;
    Ok(())
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_key_never_reaches_a_log(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let key = console.make_key("Homepage", "look").await.key;
    let log = Log::default();
    let writer = log.clone();
    // Everything there is, without what the server hides afterwards.
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let app = create_app(console.state.clone(), false);
    async {
        let ok = (key.clone(), StatusCode::OK);
        let wrong = (format!("{key}x"), StatusCode::UNAUTHORIZED);
        for (key, status) in [ok, wrong] {
            let in_address = format!("{}?apikey={key}", health::HEALTH);
            let in_header = Request::get(health::HEALTH);
            for request in [
                Request::get(in_address),
                in_header.header("x-api-key", &key),
            ] {
                let request = request.body(Body::empty()).unwrap();
                let answer = app.clone().oneshot(request).await.unwrap();
                assert_eq!(answer.status(), status);
            }
        }
    }
    .with_subscriber(subscriber)
    .await;
    let text = String::from_utf8(log.0.lock().unwrap().clone())?;
    assert!(text.contains(health::HEALTH), "nothing was logged: {text}");
    assert!(!text.contains(&key), "{text}");
    Ok(())
}
