//! A server that has scanned a few tiny films, with a small TMDB beside it.

use super::{
    console::{Console, data},
    tmdb::{self, Tmdb},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::http::{Method, StatusCode};
use ferrex_console::libraries::{Kind, LIBRARIES, Libraries, Wanted};
use ferrex_core::{
    api::types::ScanRunMode,
    domain::scan::orchestration::LibraryActorConfig,
    types::{LibraryId, LibraryReference},
};
use ferrex_server::infra::scan::scan_manager::ScanControlError::{
    ScanNotFound, ScanTerminal,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;
use tokio::time::sleep;
use uuid::Uuid;

/// Makes a film. A file that is none has other problems than its title.
pub fn film(path: &Path, seconds: u32) -> Result<()> {
    let source = format!("testsrc2=s=64x36:r=4:d={seconds}");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
        .args([source.as_str(), "-c:v", "mpeg4"])
        .arg(path)
        .status()?;
    ensure!(made.success(), "ffmpeg made no film");
    Ok(())
}

/// A server with its libraries, in front of somebody who looks after it.
pub struct Scanned {
    pub console: Console,
    pub pool: PgPool,
    #[allow(unused)]
    pub tmdb: Arc<Tmdb>,
    pub libraries: Vec<Uuid>,
    /// Has a folder for each library, `Films` or `Series`.
    pub folder: PathBuf,
    _media: TempDir,
}

impl Scanned {
    /// Adds these libraries, one after the other.
    pub async fn open(
        pool: &PgPool,
        libraries: &[(Kind, &[&str])],
    ) -> Result<Self> {
        let console = Console::open(pool).await?;
        let tmdb = tmdb::open(console.state.metadata_provider()).await?;
        let media = tempfile::tempdir()?;
        console.state.scan_control().orchestrator().start().await?;
        let mut scanned = Self {
            console,
            pool: pool.clone(),
            tmdb,
            libraries: Vec::new(),
            folder: media.path().canonicalize()?,
            _media: media,
        };
        for (kind, files) in libraries {
            scanned.add(*kind, files).await?;
        }
        Ok(scanned)
    }

    /// Makes a library with these files. The server scans it at once.
    pub async fn add(&mut self, kind: Kind, files: &[&str]) -> Result<()> {
        let name = format!("{kind:?}");
        let folder = self.folder.join(&name);
        for file in files {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().context("a folder")?)?;
            film(&path, 1)?;
        }
        let wanted = Wanted {
            name: name.clone(),
            kind,
            folders: vec![folder.display().to_string()],
            on: true,
            watches: false,
            anime: None,
            lookup: None,
            music_lookup: None,
            regular: false,
            every_minutes: 60,
            seen: None,
        };
        let all: Libraries = self.post(LIBRARIES, json!(wanted)).await?;
        let new = all.all.iter().find(|one| one.name == name);
        self.libraries.push(new.context("a library")?.id);
        Ok(())
    }

    /// Another server with another database, for the same files. This one has
    /// to be at rest.
    #[allow(unused)]
    pub async fn again(self, pool: &PgPool) -> Result<Self> {
        let console = Console::open(pool).await?;
        let tmdb = tmdb::open(console.state.metadata_provider()).await?;
        let scans = console.state.scan_control().orchestrator();
        // A server knows its libraries before it scans.
        let work = console.state.unit_of_work();
        for library in work.libraries.list_libraries().await? {
            let config = LibraryActorConfig {
                root_paths: library.paths.clone(),
                library: LibraryReference {
                    id: library.id,
                    name: library.name,
                    library_type: library.library_type,
                    paths: library.paths,
                },
                max_outstanding_jobs: 8,
            };
            scans.register_library(config, false).await?;
        }
        scans.start().await?;
        Ok(Self {
            console,
            pool: pool.clone(),
            tmdb,
            ..self
        })
    }

    /// What the server answers to Anna.
    pub async fn post<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: Value,
    ) -> Result<T> {
        let request = self.console.server.method(Method::POST, path);
        let bearer = &self.console.bearer;
        let answer = request.json(&body).add_header("authorization", bearer);
        let answer = answer.await;
        let (status, body) = (answer.status_code(), answer.json::<Value>());
        if status != StatusCode::OK {
            bail!("{path}: {status} {body}");
        }
        Ok(data(body))
    }

    /// Looks through all folders again, as somebody who presses `Scan`.
    #[allow(unused)]
    pub async fn scan(&self) -> Result<()> {
        let scans = self.console.state.scan_control();
        // The last one may still wait for pictures, or end by itself right now.
        for scan in scans.active_scans().await {
            let ended = scans.cancel_scan(scan.library_id, &scan.scan_id);
            match ended.await {
                Ok(_) | Err(ScanNotFound | ScanTerminal) => {}
                Err(error) => bail!(error.message()),
            }
        }
        for library in &self.libraries {
            let library = LibraryId(*library);
            let mode = ScanRunMode::Manual;
            let started = scans.start_library_scan(library, None, mode);
            started.await.map_err(|error| anyhow!(error.message()))?;
        }
        self.rest().await
    }

    /// Waits until nothing is left to do. Many files can take a while, but a
    /// scan that does not get on for a minute never ends.
    pub async fn rest(&self) -> Result<()> {
        let (mut quiet, mut stuck, mut before) = (0, 0, (0, 0));
        for _ in 0..6000 {
            sleep(Duration::from_millis(100)).await;
            let jobs = self.jobs().await?;
            quiet = if jobs.0 == 0 { quiet + 1 } else { 0 };
            stuck = if jobs == before { stuck + 1 } else { 0 };
            if quiet == 5 {
                return Ok(());
            }
            if stuck == 600 {
                break;
            }
            before = jobs;
        }
        bail!("the scan does not end: {before:?} jobs")
    }

    /// How many jobs are open, and how many are done. Pictures do not come
    /// without a network, and nobody waits for them.
    async fn jobs(&self) -> Result<(i64, i64)> {
        let jobs = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE state IN ('ready','deferred','leased')), count(*) FILTER (WHERE state = 'completed') FROM orchestrator_jobs WHERE kind <> 5",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(jobs)
    }
}
