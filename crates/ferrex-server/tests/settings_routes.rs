//! Settings from the console's point of view, with a real database.

use anyhow::Result;
use axum::http::StatusCode;
use console::{Console, data};
use ferrex_console::health::HEALTH;
use ferrex_model::playback::conversion::ConversionLimits;
use ferrex_server::infra::{config::store::Store, needs, settings::moved};
use ferrex_settings::{
    catalog::{network::ADDRESS, scanning::WATCH_EVERY},
    wire::{self, CheckAnswer, HistoryEntry, SettingsView},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

mod common;
#[path = "fixtures/console.rs"]
mod console;

const EVERY: &str = "scanning.watch.every";

impl Console {
    async fn change(&self, body: Value) -> (StatusCode, Value) {
        let request = self.server.put(wire::SETTINGS).json(&body);
        let answer = request.add_header("authorization", &self.bearer).await;
        (answer.status_code(), answer.json())
    }
}

fn setting<'a>(view: &'a SettingsView, key: &str) -> &'a wire::SettingView {
    let mut all = view.sections.iter().flat_map(|section| &section.settings);
    all.find(|setting| setting.key == key).unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_change_is_checked_saved_and_undone(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let before: SettingsView = console.get(wire::SETTINGS).await;
    let revision = before.revision;

    let wrong = json!({"revision": revision, "changes": [
        {"key": EVERY, "value": "5m"},
        {"key": "scanning.watch.mode", "value": "sometimes"},
        {"key": "conversion.ffmpeg", "value": "/tmp/anything"},
    ]});
    let (status, body) = console.change(wrong).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(data::<CheckAnswer>(body).refused.len(), 2);
    let same: SettingsView = console.get(wire::SETTINGS).await;
    assert_eq!(same, before, "nothing of it was changed");

    let right = json!({"revision": revision, "changes": [
        {"key": EVERY, "value": "5 minutes"},
    ]});
    let (status, body) = console.change(right.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let after: SettingsView = data(body);
    assert_eq!(setting(&after, EVERY).value, Some("5m".into()));
    assert_eq!(after.waiting, [EVERY], "the scanner reads it at its start");
    let (needs, stop) = (console.state.needs(), CancellationToken::new());
    tokio::spawn(needs::watch(console.state.clone(), stop.clone()));
    let is_told = async || {
        needs.look_again().await;
        let mut all = needs.list(|_| true).into_iter();
        all.any(|one| one.key == "settings:restart")
    };
    assert!(is_told().await, "the new value is not in use yet");
    // Someone who still looks at the older values is told so.
    let (status, _) = console.change(right).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let again = Store::open(after.folder.clone().into());
    let five = Duration::from_secs(300);
    assert_eq!(again.settings().get(&WATCH_EVERY), five);

    let path = format!("{}?key={EVERY}", wire::HISTORY);
    let history: Vec<HistoryEntry> = console.get(&path).await;
    assert_eq!(history[0].by, "Anna");
    let undo = wire::UNDO.replace("{id}", &history[0].id.to_string());
    let request = console.server.post(&undo);
    let undone = request.add_header("authorization", &console.bearer).await;
    let undone: SettingsView = data(undone.json());
    assert_eq!(setting(&undone, EVERY).set, None);
    assert!(undone.waiting.is_empty());
    assert!(!is_told().await);
    stop.cancel();
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn phones_hear_where_a_browser_finds_the_console(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    for (entered, told) in [
        ("", None),
        (
            "https://films.example.org/",
            Some("https://films.example.org"),
        ),
        ("http://localhost:3000", None),
    ] {
        let change = json!({"key": ADDRESS.name(), "value": entered});
        let change = json!({"changes": [change]});
        let (status, body) = console.change(change).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let health: Value = console.get(HEALTH).await;
        let address = health.get("address").and_then(Value::as_str);
        assert_eq!(address, told, "{entered:?}");
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_empty_setting_says_what_counts_then(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let view: SettingsView = console.get(wire::SETTINGS).await;
    let says = |key| setting(&view, key).default_says.clone();
    assert_eq!(
        says("backup.folder"),
        Some(format!("{}/backups", view.folder))
    );
    assert!(says("discovery.model").is_some());
    assert_eq!(says("metadata.region"), None);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_that_the_server_cannot_use_is_refused(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let disk = tempfile::tempdir()?;
    let file = disk.path().join("a file");
    std::fs::write(&file, "")?;
    let choose = |folder: Option<PathBuf>| json!({"changes": [{"key": "backup.folder", "value": folder}]});
    let (status, body) = console.change(choose(Some(file.join("new")))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let refused = &data::<CheckAnswer>(body).refused[0];
    assert_eq!(refused.key, "backup.folder");
    let why = "cannot be made: Not a directory";
    assert!(refused.message.starts_with(why), "{}", refused.message);

    let usable = disk.path().join("backups");
    let (status, body) = console.change(choose(Some(usable))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    drop(disk);
    let (status, body) = console.change(choose(None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_administrators_see_or_change_settings(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (_, viewer) =
        common::create_test_account(&console.server, &console.state, "ben")
            .await?;
    let viewer = format!("Bearer {viewer}");
    let body = json!({"changes": [{"key": EVERY, "value": "5m"}]});
    let server = &console.server;
    for request in [
        server.get(wire::SETTINGS),
        server.get(wire::HISTORY),
        server.put(wire::SETTINGS).json(&body),
        server.post(wire::CHECK).json(&body),
        server.post(&wire::UNDO.replace("{id}", "1")),
    ] {
        let answer = request.add_header("authorization", &viewer).await;
        assert_eq!(answer.status_code(), StatusCode::FORBIDDEN);
    }
    server
        .get(wire::SETTINGS)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn older_ways_to_change_a_setting_change_the_same_one(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let limits = json!({"convert": true, "at_once": 2, "largest": "1080p"});
    let request = console.server.put("/api/v1/admin/playback/limits");
    let request = request.add_header("authorization", &console.bearer);
    let answer = request.json(&limits).await;
    answer.assert_status_ok();
    assert_eq!(answer.json::<Value>()["data"]["limits"], limits);
    let view: SettingsView = console.get(wire::SETTINGS).await;
    let value = |key| setting(&view, key).value.clone().unwrap().to_string();
    assert_eq!(value("conversion.at_once"), "2");
    assert_eq!(value("conversion.largest"), "1080p");

    let (status, _) = console
        .change(json!({"changes": [
            {"key": "sign_in.everyone.enforce", "value": true},
            {"key": "sign_in.everyone.length", "value": 12},
        ]}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let rules: Value =
        console.get("/api/v1/admin/security/password-policy").await;
    assert_eq!(rules["user_password_policy"]["enforce"], true);
    assert_eq!(rules["user_password_policy"]["min_length"], 12);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn settings_leave_the_database_once(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let limits = ConversionLimits {
        at_once: Some(3),
        ..Default::default()
    };
    let older = serde_json::to_value(limits)?;
    let set = "INSERT INTO conversion_limits (limits) VALUES ($1)
               ON CONFLICT (singleton) DO UPDATE SET limits = $1";
    sqlx::query(set).bind(&older).execute(&pool).await?;
    let rules = "INSERT INTO auth_security_settings (admin_password_policy,
            user_password_policy, pin_policy, device_trust_policy)
        VALUES ('{\"enforce\":false,\"min_length\":8,\"require_uppercase\":true,
              \"require_lowercase\":true,\"require_number\":true,
              \"require_special\":false}',
            '{\"enforce\":true,\"min_length\":10,\"require_uppercase\":false,
              \"require_lowercase\":false,\"require_number\":false,
              \"require_special\":false}',
            '{\"min_length\":4,\"max_length\":8,\"require_numeric\":true,
              \"reject_repeated_digits\":true,\"max_consecutive_identical\":2,
              \"reject_sequential_digits\":true}',
            '{\"remember_device_default\":true,\"trust_duration_days\":60,
              \"pin_max_attempts\":3,\"pin_lockout_minutes\":5,
              \"admin_pin_unlock_enabled\":false}')";
    sqlx::query(rules).execute(&pool).await?;

    moved::take_over(&console.state).await?;
    let store = console.state.settings_store();
    let moved: Vec<_> = store.settings().set().iter().map(text).collect();
    assert_eq!(
        moved,
        [
            "conversion.at_once 3",
            "sign_in.devices.days 60",
            "sign_in.devices.remember on",
            "sign_in.everyone.enforce on",
            "sign_in.everyone.length 10",
        ]
    );
    assert_eq!(store.history(None)[0].by.name, "An earlier version");

    // What someone changes afterwards is not brought back by a restart.
    let back = json!({"changes": [{"key": "conversion.at_once"}]});
    let (status, body) = console.change(back).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    moved::take_over(&console.state).await?;
    assert!(store.settings().set().get("conversion.at_once").is_none());
    Ok(())
}

/// A pipe says nothing until somebody writes into it, like a slow disk. So an
/// edit comes just after the server has looked for one.
#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_edit_during_a_change_counts_and_is_on_record(
    pool: PgPool,
) -> Result<()> {
    use rustix::fs::{CWD, Mode, mkfifoat};
    use std::{fs, io::Write, sync::mpsc};
    use tokio::{sync::oneshot, task::spawn_blocking};

    let console = Console::open(&pool).await?;
    let five = json!({"changes": [{"key": EVERY, "value": "5m"}]});
    assert_eq!(console.change(five).await.0, StatusCode::OK);
    let past: Vec<HistoryEntry> = console.get(wire::HISTORY).await;
    let undo = wire::UNDO.replace("{id}", &past[0].id.to_string());

    let home = console.state.settings_store().home().to_owned();
    let file = home.join("history.jsonl");
    let past = fs::read(&file)?;
    fs::remove_file(&file)?;
    mkfifoat(CWD, &file, Mode::RWXU)?;
    let (tell, hangs) = oneshot::channel();
    let (go_on, goes_on) = mpsc::channel();
    let disk = spawn_blocking(move || -> Result<()> {
        // It is read once to describe the change. This waits for that.
        let mut first = fs::File::options().write(true).open(&file)?;
        // Whoever reads it next gets another pipe.
        fs::remove_file(&file)?;
        mkfifoat(CWD, &file, Mode::RWXU)?;
        first.write_all(&past)?;
        drop(first);
        // Now it is read to take the change back, after the look for edits.
        let mut second = fs::File::options().write(true).open(&file)?;
        let settings = home.join("ferrex.toml");
        let mut text = fs::read_to_string(&settings)?;
        text.push_str("\n[conversion]\nlargest = \"720p\"\n");
        fs::write(settings, text)?;
        fs::remove_file(&file)?;
        fs::write(&file, &past)?;
        let _ = tell.send(());
        goes_on.recv_timeout(Duration::from_secs(20))?;
        Ok(second.write_all(&past)?)
    });
    let request = console.server.post(&undo);
    let undone = request.add_header("authorization", &console.bearer);
    let others = async {
        hangs.await?;
        // Nobody else has to wait for the disk.
        let view: SettingsView = console.get(wire::SETTINGS).await;
        go_on.send(())?;
        anyhow::Ok(view)
    };
    let (undone, meanwhile, disk) =
        tokio::join!(async { undone.await }, others, disk);
    disk??;
    assert_eq!(setting(&meanwhile?, EVERY).set, Some("5m".into()));

    assert_eq!(undone.status_code(), StatusCode::OK);
    let undone: SettingsView = data(undone.json());
    assert_eq!(setting(&undone, EVERY).set, None);
    let largest = setting(&undone, "conversion.largest");
    assert_eq!(largest.value, Some("720p".into()));
    let playback: Value = console.get("/api/v1/admin/playback").await;
    assert_eq!(playback["limits"]["largest"], "720p", "it is at work");
    let recorded: Vec<String> = sqlx::query_scalar(
        "SELECT summary FROM server_changes WHERE action ~ '^settings' \
         ORDER BY changed_at",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(
        recorded,
        [
            "Changed settings in Scanning: Time between checks",
            "Edited settings by hand in Conversion: Largest picture",
            "Took back settings in Scanning: Time between checks",
        ]
    );
    Ok(())
}

fn text((key, value): (&'static str, &ferrex_settings::Value)) -> String {
    format!("{key} {value}")
}
