//! The file of a backup.
//!
//! It is an ordinary tar archive, so that anyone can look inside and get
//! single things out of it without Ferrex. `about.json` comes first. The rows
//! of each table follow as compressed text, and then the files from the
//! server's home.

use super::{
    Places,
    copy::{Counter, Moment, Restore, Table},
    server_of, waiting,
};
use crate::infra::{direct_identity, keep};
use anyhow::{Context, bail, ensure};
use chrono::{DateTime, Utc};
use ferrex_console::backup::{Holds, Why};
use ferrexctl::{
    folders::{SILENT, patiently},
    models::direct::IDENTITY,
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};
use tracing::warn;

/// Grows when an older version could no longer read the file.
const FORMAT: u32 = 1;
const ABOUT: &str = "about.json";
const TABLES: &str = "tables/";
const HOME: &str = "home/";
/// How the folder begins that a backup is put together in.
pub const MAKING: &str = ".making-";
/// Settings, accounts and libraries are small. Anything larger is not ours.
const LARGEST_FILE: u64 = 64 << 20;

/// What a backup says about itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct About {
    pub format: u32,
    /// The version of Ferrex that made it.
    pub version: String,
    /// The last migration that its database had had.
    pub migration: i64,
    pub made_at: DateTime<Utc>,
    pub why: Why,
    pub holds: Holds,
    /// Shows whether a server would get the passwords in it right. Older
    /// backups have none.
    pub password_sample: Option<String>,
    tables: Vec<Table>,
    counters: Vec<Counter>,
}

/// Copies the database, the server's home and the key for remote access into
/// a new file.
///
/// It works in the folder of the file, so that a full disk is noticed before
/// anything has the name of a backup.
pub async fn write(
    pool: &PgPool,
    places: &Places,
    file: &Path,
    why: Why,
    version: &str,
    password_sample: Option<String>,
    mut progress: impl FnMut(f32),
) -> anyhow::Result<About> {
    let folder = file.parent().context("a backup needs a folder")?;
    let work = tempfile::Builder::new()
        .prefix(MAKING)
        .tempdir_in(folder)
        .with_context(|| format!("cannot write to {}", folder.display()))?;
    let migration = super::copy::version(pool)
        .await?
        .context("there is nothing to back up yet")?;
    let mut moment = Moment::now(pool).await?;
    let mut tables = moment.tables().await?;
    let count = tables.len();
    for (i, table) in tables.iter_mut().enumerate() {
        let part = File::create(work.path().join(i.to_string()))?;
        let part = BufWriter::new(part);
        let mut part = GzEncoder::new(part, Compression::fast());
        table.rows = moment
            .copy(table, async |piece| Ok(part.write_all(piece)?))
            .await
            .with_context(|| format!("cannot copy the table {}", table.name))?;
        part.finish()?.flush()?;
        progress((i + 1) as f32 / (count + 1) as f32);
    }
    let about = About {
        format: FORMAT,
        version: version.into(),
        migration,
        made_at: Utc::now(),
        why,
        holds: super::copy::holds(pool).await?,
        password_sample,
        counters: moment.counters().await?,
        tables,
    };
    drop(moment);

    let whole = work.path().join("whole.tar");
    let mut archive = tar::Builder::new(BufWriter::new(private(&whole)?));
    add(&mut archive, ABOUT, &serde_json::to_vec_pretty(&about)?)?;
    for (i, table) in about.tables.iter().enumerate() {
        let name = format!("{TABLES}{}.{}.gz", table.schema, table.name);
        let part = work.path().join(i.to_string());
        archive.append_path_with_name(&part, name)?;
        fs::remove_file(part)?;
    }
    let key = chosen_key(places);
    for (name, path) in home_files(&places.home)? {
        // This one can only be left over if there is another one.
        if name != IDENTITY || key.is_none() {
            add(&mut archive, &format!("{HOME}{name}"), &fs::read(path)?)?;
        }
    }
    if let Some(key) = key {
        add(&mut archive, &format!("{HOME}{IDENTITY}"), &key)?;
    }
    let written = archive
        .into_inner()?
        .into_inner()
        .map_err(|e| e.into_error())?;
    written.sync_all()?;
    fs::rename(whole, file)?;
    Ok(about)
}

fn add(
    archive: &mut tar::Builder<BufWriter<File>>,
    name: &str,
    bytes: &[u8],
) -> io::Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(Utc::now().timestamp().try_into().unwrap_or(0));
    archive.append_data(&mut header, name, bytes)
}

/// It holds keys and password hashes, so nobody else may read it.
pub(super) fn private(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// The files that make this server what it is.
pub(super) fn home_files(home: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(home) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(files);
        }
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let (path, about) = (entry.path(), entry.metadata()?);
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if about.is_file() && about.len() <= LARGEST_FILE && is_ours(&name) {
            files.push((name, path));
        }
    }
    files.sort();
    Ok(files)
}

/// The key for remote access, if somebody chose a place for it. A backup
/// without it is better than none.
fn chosen_key(places: &Places) -> Option<Vec<u8>> {
    let place = places.key.clone()?;
    let shown = place.display().to_string();
    let read = patiently(move || direct_identity::read(&place));
    let key = match read.unwrap_or_else(|| Err(io::Error::other(SILENT))) {
        Ok(key) => key,
        Err(error) => {
            // Without remote access there is none.
            if error.kind() != io::ErrorKind::NotFound {
                warn!("the backup goes without the key in {shown}: {error}");
            }
            return None;
        }
    };
    // It can still be that of the server which a restore has replaced.
    let theirs = keep::server_in(&key)?;
    let ours = server_of(&places.home);
    ours.is_none_or(|ours| ours == theirs).then_some(key)
}

fn is_ours(name: &str) -> bool {
    let kind = Path::new(name).extension().and_then(OsStr::to_str);
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    matches!(kind, Some("toml" | "json" | "jsonl"))
        && !name.starts_with('.')
        && name.chars().all(plain)
        && !super::NOTES.contains(&name)
}

/// Reads what a backup says about itself.
pub fn about(file: &Path) -> anyhow::Result<About> {
    let mut archive = tar::Archive::new(BufReader::new(File::open(file)?));
    let first = archive.entries()?.next().context("the file is empty")??;
    read_about(first)
}

fn read_about(first: tar::Entry<'_, impl Read>) -> anyhow::Result<About> {
    ensure!(
        first.path()?.as_os_str() == ABOUT,
        "this is not a backup of Ferrex"
    );
    #[derive(Deserialize)]
    struct Format {
        format: u32,
    }
    let mut text = Vec::new();
    first.take(LARGEST_FILE).read_to_end(&mut text)?;
    let Format { format } = serde_json::from_slice(&text)
        .context("this is not a backup of Ferrex")?;
    ensure!(
        format <= FORMAT,
        "this backup comes from a newer version of Ferrex"
    );
    Ok(serde_json::from_slice(&text)?)
}

/// A file from the server's home, as a backup has it.
pub fn home_file(file: &Path, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let mut archive = tar::Archive::new(BufReader::new(File::open(file)?));
    let place = Path::new(HOME).join(name);
    // It jumps over the rows of all tables.
    for entry in archive.entries_with_seek()? {
        let mut entry = entry.context("the backup is damaged")?;
        if entry.path()? == place {
            let mut bytes = Vec::new();
            entry.by_ref().take(LARGEST_FILE).read_to_end(&mut bytes)?;
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

/// Which files from the home to bring back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    /// All of them, so that everything is as it was.
    All,
    /// Only those that are missing. The others are newer.
    Missing,
}

/// Replaces everything in the database with what a backup has, and the files
/// beside it. Either all of it is there afterwards or nothing has changed.
pub async fn restore(
    pool: &PgPool,
    home: &Path,
    file: &Path,
    files: Files,
) -> anyhow::Result<About> {
    let mut archive = tar::Archive::new(BufReader::new(File::open(file)?));
    let mut entries = archive.entries()?;
    let about = read_about(entries.next().context("the file is empty")??)?;
    let mut into = Restore::begin(pool).await?;
    into.settle(home).await?;
    let filled = fill(&mut into, entries, &about, home, files).await;
    let settled = into.settle(home).await;
    if let Err(error) = filled {
        settled.context("the database from before is not back yet")?;
        return Err(error);
    }
    // From here on the backup counts, and whatever is left can be done again.
    if let Err(error) = settled {
        warn!("not all of the restore is done yet: {error:#}");
    }
    let _ = into.close().await;
    Ok(about)
}

/// Puts every row of a backup into the database, and lays the files ready
/// that are to be in the server's home.
async fn fill(
    into: &mut Restore,
    entries: tar::Entries<'_, impl Read>,
    about: &About,
    home: &Path,
    files: Files,
) -> anyhow::Result<()> {
    into.build(about.migration).await?;
    let mut tables = about.tables.iter();
    let mut kept = Vec::new();
    for entry in entries {
        let mut entry = entry.context("the backup is damaged")?;
        let name = entry.path()?.to_string_lossy().into_owned();
        if let Some(name) = name.strip_prefix(TABLES) {
            let table = tables.next().context("the backup is damaged")?;
            let expected = format!("{}.{}.gz", table.schema, table.name);
            ensure!(name == expected, "the backup is damaged at {expected}");
            let mut rows = GzDecoder::new(entry);
            let mut piece = vec![0; 256 << 10];
            into.copy(table, async || {
                let length = read_some(&mut rows, &mut piece)
                    .context("the backup is damaged")?;
                Ok((length > 0).then(|| piece[..length].to_vec()))
            })
            .await?;
        } else if let Some(name) = name.strip_prefix(HOME) {
            // Nothing in an archive decides where a file goes.
            ensure!(is_ours(name), "the backup has a strange file: {name}");
            let mut bytes = Vec::new();
            entry.by_ref().take(LARGEST_FILE).read_to_end(&mut bytes)?;
            kept.push((name.to_owned(), bytes));
        } else {
            bail!("the backup has a strange part: {name}");
        }
    }
    let complete = tables.next().is_none();
    ensure!(complete, "the backup is damaged: it ends too early");
    if files == Files::Missing && about.migration >= keep::SINCE {
        // Whoever joined or changed their password since then is in them.
        into.files_are_newer().await?;
    }
    waiting::lay_ready(home, &kept, files)?;
    into.finish(&about.counters).await
}

/// Fills the buffer as far as it can, since every piece becomes a message.
fn read_some(from: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut length = 0;
    while length < buffer.len() {
        match from.read(&mut buffer[length..]) {
            Ok(0) => break,
            Ok(more) => length += more,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(length)
}
