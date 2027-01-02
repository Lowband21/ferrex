//! The ordinary Linux client runs only against a fresh loopback test server.
//! Its profile, credentials, screenshots and generated media share a private
//! temporary directory. Return only bounded, non-identifying measurements.
use super::Console;
use anyhow::{Context, Result, ensure};
use ferrex_core::api::{
    routes::v1, types::native_capabilities::NativeCapabilities,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) async fn run(
    client: &OsStr,
    root: &Path,
    console: &Console,
    pool: &PgPool,
    account: Uuid,
) -> Result<()> {
    let revision = std::env::var("FERREX_NATIVE_SOURCE_REVISION")?;
    ensure!(
        revision.len() == 40 && revision.bytes().all(|c| c.is_ascii_hexdigit())
    );
    let url = console
        .server
        .server_address()
        .context("missing local server")?;
    let origin = url.as_str().trim_end_matches('/');
    ensure!(origin.starts_with("http://127.0.0.1:") && url.port().is_some());
    let caps: NativeCapabilities = console.get(v1::native::CAPABILITIES).await;
    let profile = root.join("client");
    fs::create_dir(&profile)?;
    let manifest = profile.join("manifest.json");
    let run = Uuid::new_v4();
    let input = json!({"schema_version":2,"scenario":"library-playback-v1",
        "fixture":"generated-music-anime","origin":origin, "account_id":account,
        "server_id":caps.server_id,"source_revision":revision,"run_id":run});
    fs::write(&manifest, serde_json::to_vec(&input)?)?;
    let credentials = profile.join("credentials.json");
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let login = json!({"username":"anna", "password":"Password#123","device_id":Uuid::new_v4()});
    options
        .open(&credentials)?
        .write_all(&serde_json::to_vec(&login)?)?;
    let output = profile.join("observations");
    let mut child = Command::new(client)
        .env("FERREX_SERVER_URL", origin)
        .env("FERREX_NATIVE_SERVICE_PROBE", "1")
        .env("FERREX_NATIVE_SERVICE_MANIFEST", manifest)
        .env("FERREX_NATIVE_SERVICE_CREDENTIALS", credentials)
        .env("FERREX_DESIGN_CAPTURE_DIR", &output)
        .env("XDG_CONFIG_HOME", profile.join("config"))
        .env("XDG_DATA_HOME", profile.join("data"))
        .env("XDG_CACHE_HOME", profile.join("cache"))
        .env("XDG_STATE_HOME", profile.join("state"))
        .env("HOME", &profile)
        .env("RUST_LOG", "error")
        .env_remove("DATABASE_URL")
        .env_remove("DATABASE_URL_ADMIN")
        .env_remove("FERREX_TEST_NULL_OUTPUT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(195) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("installed desktop timed out");
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    };
    let receipt = output.join("library-native-receipt.json");
    ensure!(
        fs::metadata(&receipt)
            .context("missing native listening receipt")?
            .len()
            <= 512 * 1024
    );
    let report: Value = serde_json::from_slice(&fs::read(receipt)?)?;
    ensure!(
        report["run_id"] == json!(run)
            && report["source_revision"] == revision
            && report["scenario"] == "library-playback-v1"
    );
    let events = report["events"].as_array().context("no observations")?;
    let mut picture = Vec::new();
    for event in events {
        let obs = &event["observation"];
        let Some(stage) = obs["stage"].as_str() else {
            continue;
        };
        let engine = &obs["engine"];
        eprintln!(
            "visit={stage} attempt={} ms={} rendered={} presented={} placement={}",
            engine["attempt"],
            engine["position_ms"],
            engine["rendered"],
            engine["presented"],
            engine["placement"]
        );
        if matches!(stage, "Inset" | "Hidden" | "Shown" | "Restored") {
            ensure!(engine["video"] == true);
            let expected = match stage {
                "Hidden" => "hidden",
                "Restored" => "full",
                _ => "inset",
            };
            ensure!(
                engine["placement"] == expected
                    && engine["rendered"].as_u64().is_some_and(|n| n > 0),
                "missing video submission during {stage}"
            );
            picture.push((stage, engine));
        }
    }
    ensure!(
        status.success() && report["success"] == true,
        "installed player failed at {:?}: {}",
        events
            .last()
            .and_then(|e| e["observation"]["next"].as_str()),
        report["failure"]
    );
    ensure!(report["captures"].as_array().is_some_and(|v| v.len() == 4));
    ensure!(
        picture
            .iter()
            .map(|(s, _)| *s)
            .eq(["Inset", "Hidden", "Shown", "Restored"])
    );
    for pair in picture.windows(2) {
        let (a, b) = (pair[0].1, pair[1].1);
        ensure!(
            ["attempt", "generation", "surface_generation"]
                .iter()
                .all(|&k| a[k].is_u64() && a[k] == b[k])
        );
        ensure!(
            a["rendered"]
                .as_u64()
                .zip(b["rendered"].as_u64())
                .is_some_and(|(x, y)| y >= x + 2),
            "video submissions stopped between {} and {}",
            pair[0].0,
            pair[1].0
        );
        ensure!(["position_ms", "presented"].iter().all(|&k| {
            a[k].as_u64().zip(b[k].as_u64()).is_some_and(|(x, y)| y > x)
        }));
    }
    let ms = validate(pool, account).await?;
    eprintln!(
        "native journey revision={revision} captures=4 entries=3 queue=3/3 saved_ms={ms}"
    );
    Ok(())
}

pub(super) async fn validate(pool: &PgPool, account: Uuid) -> Result<i64> {
    let saved=sqlx::query_as::<_,(i64,i64,i64)>(
        "SELECT total::bigint,cursor_index::bigint,(cursor_state->>'position_ms')::bigint
           FROM ferrex.working_orders WHERE account_id=$1 AND show_recent"
    ).bind(account).fetch_all(pool).await?;
    ensure!(
        matches!(saved.as_slice(),[(3,2,ms)] if *ms>=2_000),
        "missing resumed play"
    );
    let titles=sqlx::query_scalar::<_,String>(
        "SELECT i.title FROM ferrex.collection_occurrences o JOIN ferrex.catalog_items i
        ON o.library_id=i.library_id AND o.target_id=i.id
        WHERE o.added_by=$1 AND o.kind='catalog' ORDER BY o.position_key"
    ).bind(account).fetch_all(pool).await?;
    ensure!(
        titles == ["Calibration", "Tide", "Quiet"],
        "saved collection lost its order"
    );
    Ok(saved[0].2)
}
