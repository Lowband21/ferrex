//! The four files: what is in them, and how they are read and replaced.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use thiserror::Error;
use tracing::warn;
use uuid::Uuid;

/// Raise it when an older server would misread the files, and when a migration
/// rewrites what is already in them. Then convert older files on reading.
const VERSION: u32 = 1;

/// Deletions this close together count as one.
const SAME_OCCASION: Duration = Duration::from_secs(3_600);

/// Why nothing is put back or kept.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Trouble {
    /// The others are there, but not this one.
    #[error(
        "{} is missing, but files beside it are there. Put it back from the \
         same backup and restart the server.",
        .0.display()
    )]
    Missing(PathBuf),
    /// It may be in order, but this server cannot tell.
    #[error(
        "{} cannot be read: {why}. Give it to the account that the server \
         runs as, and restart the server.",
        .path.display()
    )]
    Unreadable { path: PathBuf, why: String },
    /// Its content makes no sense. What the parser says is left out, since it
    /// may quote a password hash.
    #[error(
        "{} is damaged at line {line}. Put it back from a backup and restart \
         the server.",
        .path.display()
    )]
    Damaged { path: PathBuf, line: usize },
    /// A server of another version wrote it.
    #[error(
        "{} has version {version}, which this server does not know. Update \
         Ferrex and restart the server.",
        .path.display()
    )]
    Version { path: PathBuf, version: u32 },
    /// It is what another server left there.
    #[error(
        "{} belongs to another server. Move the files of that server out of \
         the folder and restart this one.",
        .0.display()
    )]
    OtherServer(PathBuf),
    /// This is not the database that the server started with.
    #[error(
        "The database was replaced while the server was running. Restart the \
         server to get its accounts and libraries back."
    )]
    Replaced,
    #[error("The database reports: {0}")]
    Database(String),
    /// The disk is full or the folder may not be written, for example.
    #[error(
        "{} cannot be written: {why}. The server tries again by itself.",
        .path.display()
    )]
    Unwritten { path: PathBuf, why: String },
}

impl From<sqlx::Error> for Trouble {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error.to_string())
    }
}

/// Everything that is kept.
pub(super) struct Kept {
    pub server: Server,
    pub libraries: Libraries,
    pub people: People,
    pub matches: Matches,
}

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.libraries.entries() == 0 && self.people.entries() == 0
    }
}

/// One of the files. Nobody edits them, so an unknown field means that a
/// newer server wrote it, and is no reason to guess.
pub(super) trait Document:
    PartialEq + Serialize + DeserializeOwned
{
    const NAME: &'static str;
    fn server_id(&self) -> Uuid;
    /// How many libraries, accounts or titles would be lost with it.
    fn entries(&self) -> usize;
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Server {
    version: u32,
    pub server_id: Uuid,
}

impl Server {
    pub fn new(server_id: Uuid) -> Self {
        Self {
            version: VERSION,
            server_id,
        }
    }
}

impl Document for Server {
    const NAME: &'static str = "server.json";
    fn server_id(&self) -> Uuid {
        self.server_id
    }
    fn entries(&self) -> usize {
        0
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Libraries {
    version: u32,
    server_id: Uuid,
    pub libraries: Vec<Library>,
}

impl Libraries {
    pub fn new(server_id: Uuid, libraries: Vec<Library>) -> Self {
        Self {
            version: VERSION,
            server_id,
            libraries,
        }
    }
}

impl Document for Libraries {
    const NAME: &'static str = "libraries.json";
    fn server_id(&self) -> Uuid {
        self.server_id
    }
    fn entries(&self) -> usize {
        self.libraries.len()
    }
}

/// When it was last scanned is left out: a new database has no titles, so
/// the library has to be scanned at once.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Library {
    pub id: Uuid,
    pub name: String,
    pub library_type: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anime_profile: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime_lookup: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub music_lookup: bool,
    pub paths: Vec<String>,
    pub enabled: bool,
    pub auto_scan: bool,
    pub scan_interval_minutes: i32,
    pub watch_for_changes: bool,
    pub analyze_on_scan: bool,
    pub max_retry_attempts: i32,
    pub movie_ref_batch_size: i32,
    pub created_at: DateTime<Utc>,
    /// Whose private library it is, and who else may see it.
    pub private_owner_id: Option<Uuid>,
    pub members: Vec<Uuid>,
    /// The recorder recreates the audience from its own settings. Without
    /// this marker a recovered root would become an ordinary empty library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_origin: Option<Uuid>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct People {
    version: u32,
    server_id: Uuid,
    pub accounts: Vec<Account>,
    pub roles: Vec<Role>,
    pub permissions: Vec<Permission>,
}

impl People {
    pub fn new(
        server_id: Uuid,
        accounts: Vec<Account>,
        roles: Vec<Role>,
        permissions: Vec<Permission>,
    ) -> Self {
        Self {
            version: VERSION,
            server_id,
            accounts,
            roles,
            permissions,
        }
    }
}

impl Document for People {
    const NAME: &'static str = "people.json";
    fn server_id(&self) -> Uuid {
        self.server_id
    }
    fn entries(&self) -> usize {
        self.accounts.len()
    }
}

/// Sessions, devices, the last sign-in and a lock after wrong passwords are
/// left out. They end with the database.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub preferences: serde_json::Value,
    /// Missing if nobody can sign in with it.
    pub credentials: Option<Credentials>,
    pub roles: Vec<AccountRole>,
    pub permissions: Vec<AccountPermission>,
    pub access: Access,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Credentials {
    pub password_hash: String,
    pub pin_hash: Option<String>,
    /// In hexadecimal digits.
    pub pin_client_salt: String,
    pub pin_updated_at: Option<DateTime<Utc>>,
    /// The sealed authenticator seed, in hexadecimal digits. Absent on
    /// servers that predate enrollment, as are the identity fields below.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp_last_step: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_hashes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_issuer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_link: Option<Uuid>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccountRole {
    pub name: String,
    pub granted_by: Option<Uuid>,
    pub granted_at: Option<DateTime<Utc>>,
}

/// An exception from what the roles allow.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccountPermission {
    pub name: String,
    pub granted: bool,
    pub granted_by: Option<Uuid>,
    pub granted_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
}

/// Which libraries an account may see.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Access {
    pub all_libraries: bool,
    pub libraries: Vec<Uuid>,
    pub updated_at: Option<DateTime<Utc>>,
    pub updated_by: Option<Uuid>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Role {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub is_system: bool,
    pub created_at: Option<DateTime<Utc>>,
    pub permissions: Vec<String>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Permission {
    pub name: String,
    pub category: String,
    pub description: Option<String>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Matches {
    version: u32,
    server_id: Uuid,
    pub matches: Vec<Match>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local: Vec<LocalMatch>,
}

impl Matches {
    pub fn new(server_id: Uuid, matches: Vec<Match>) -> Self {
        Self {
            version: VERSION,
            server_id,
            matches,
            local: Vec::new(),
        }
    }
}

/// A local decision has no network dependencies. A rescan may consume
/// it only when the ordinary scanner recognizes the exact same source.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LocalMatch {
    pub library: Uuid,
    pub source: Uuid,
    pub root: String,
    pub relative: String,
    pub byte_len: i64,
    pub modified_ns: i64,
    pub file_key: Option<String>,
    pub input_kind: String,
    pub correction: serde_json::Value,
    /// A positive anime review can leave all scanned fields unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_with_id: Option<bool>,
}

impl Document for Matches {
    const NAME: &'static str = "matches.json";
    fn server_id(&self) -> Uuid {
        self.server_id
    }
    fn entries(&self) -> usize {
        self.matches.len() + self.local.len()
    }
}

/// What somebody decided about a file or the folder of a series. Everything
/// that it takes to undo it exactly is left out. It ends with the database,
/// and the title that it had before is enough then.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Match {
    pub library: Uuid,
    /// Inside the library, wherever its disk is mounted.
    pub place: String,
    pub verdict: String,
    /// Exact evidence for a local approval. Any drift needs a fresh review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_proposal: Option<serde_json::Value>,
    /// Missing if somebody only ignored it.
    pub subject: Option<String>,
    pub tmdb_id: Option<i64>,
    /// So that people can read the file.
    pub title: Option<String>,
    pub year: Option<i32>,
    pub says: Option<String>,
    /// An ignored file, as it was then.
    pub file_size: Option<i64>,
    pub file_modified: Option<i64>,
    pub was: Option<i64>,
    pub decided_by: Option<Uuid>,
    pub decided_at: DateTime<Utc>,
}

/// Reads what a server left in the folder. `None` means that it left nothing.
pub(super) fn read(folder: &Path) -> Result<Option<Kept>, Trouble> {
    let server = parse::<Server>(&folder.join(Server::NAME))?;
    let libraries = parse::<Libraries>(&folder.join(Libraries::NAME))?;
    let people = parse::<People>(&folder.join(People::NAME))?;
    let matches = parse::<Matches>(&folder.join(Matches::NAME))?;
    if server.is_none() && libraries.is_none() && people.is_none() {
        return Ok(None);
    }
    let missing = |name| Trouble::Missing(folder.join(name));
    let server = server.ok_or_else(|| missing(Server::NAME))?;
    let mut kept = Kept {
        libraries: libraries.ok_or_else(|| missing(Libraries::NAME))?,
        people: people.ok_or_else(|| missing(People::NAME))?,
        // Servers have written this one only since people can choose titles.
        matches: matches
            .unwrap_or_else(|| Matches::new(server.server_id, Vec::new())),
        server,
    };
    for (name, server_id) in [
        (Libraries::NAME, kept.libraries.server_id),
        (People::NAME, kept.people.server_id),
        (Matches::NAME, kept.matches.server_id),
    ] {
        if server_id != kept.server.server_id {
            return Err(Trouble::OtherServer(folder.join(name)));
        }
    }
    // One file is written after the other. If the server stopped in between,
    // one of them knows more than the other.
    kept.libraries.libraries.retain(|library| {
        let owned = library.private_owner_id.is_none_or(|owner| {
            kept.people.accounts.iter().any(|one| one.id == owner)
        });
        if !owned {
            warn!(library = library.name, "a private library has no owner");
        }
        owned
    });
    Ok(Some(kept))
}

/// Brings the files up to date and returns the names of those that changed.
pub(super) fn update(
    folder: &Path,
    new: &Kept,
) -> Result<Vec<&'static str>, Trouble> {
    // Look at all of them before the first is written.
    let server = replaceable::<Server>(folder, new)?;
    let people = replaceable::<People>(folder, new)?;
    let libraries = replaceable::<Libraries>(folder, new)?;
    let matches = replaceable::<Matches>(folder, new)?;
    let mut written = Vec::new();
    written.extend(update_one(folder, server, &new.server)?);
    written.extend(update_one(folder, people, &new.people)?);
    written.extend(update_one(folder, libraries, &new.libraries)?);
    written.extend(update_one(folder, matches, &new.matches)?);
    Ok(written)
}

/// Replaces the files, whatever is in them, and removes those from before.
pub(super) fn write_anew(folder: &Path, new: &Kept) -> Result<(), Trouble> {
    // Names every file, so that a new one cannot be left out.
    let Kept {
        server,
        libraries,
        people,
        matches,
    } = new;
    write(&folder.join(Server::NAME), server)?;
    write_one_anew(folder, people)?;
    write_one_anew(folder, libraries)?;
    write_one_anew(folder, matches)
}

fn write_one_anew<T: Document>(folder: &Path, new: &T) -> Result<(), Trouble> {
    let path = folder.join(T::NAME);
    write(&path, new)?;
    let previous = previous(&path);
    match fs::remove_file(&previous) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(Trouble::Unwritten {
                path: previous,
                why: error.to_string(),
            })
        }
        _ => Ok(()),
    }
}

/// Returns what is in a file that may be written over, if there is one.
fn replaceable<T: Document>(
    folder: &Path,
    new: &Kept,
) -> Result<Option<T>, Trouble> {
    let path = folder.join(T::NAME);
    match parse::<T>(&path) {
        Ok(Some(old))
            if old.server_id() != new.server.server_id && old.entries() > 0 =>
        {
            Err(Trouble::OtherServer(path))
        }
        // The database knows better, unless it knows nothing itself.
        Err(Trouble::Damaged { .. }) if !new.is_empty() => Ok(None),
        found => found,
    }
}

fn update_one<T: Document>(
    folder: &Path,
    old: Option<T>,
    new: &T,
) -> Result<Option<&'static str>, Trouble> {
    if old.as_ref() == Some(new) {
        return Ok(None);
    }
    let path = folder.join(T::NAME);
    let damaged = old.is_none() && path.exists();
    if let Some(old) = old
        && new.entries() < old.entries()
    {
        keep_previous(&path, &old)?;
    }
    write(&path, new)?;
    if damaged {
        warn!("{} was damaged and is written anew", path.display());
    }
    Ok(Some(T::NAME))
}

/// Whoever clears a server deletes one library or account after the other.
/// The file worth keeping is the one from before the first of them.
fn keep_previous<T: Document>(path: &Path, old: &T) -> Result<(), Trouble> {
    let previous = previous(path);
    let recent = fs::metadata(&previous)
        .and_then(|about| about.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < SAME_OCCASION));
    if recent
        && let Ok(Some(kept)) = parse::<T>(&previous)
        && kept.server_id() == old.server_id()
        && kept.entries() >= old.entries()
    {
        return Ok(());
    }
    write(&previous, old)
}

fn previous(path: &Path) -> PathBuf {
    path.with_extension("previous.json")
}

fn parse<T: Document>(path: &Path) -> Result<Option<T>, Trouble> {
    #[derive(Deserialize)]
    struct Head {
        version: u32,
    }

    let text = match fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Trouble::Unreadable {
                path: path.into(),
                why: error.to_string(),
            });
        }
    };
    let damaged = |error: serde_json::Error| Trouble::Damaged {
        path: path.into(),
        line: error.line(),
    };
    // Another version may have other fields, so this comes before the rest.
    let Head { version } = serde_json::from_slice(&text).map_err(damaged)?;
    if version != VERSION {
        return Err(Trouble::Version {
            path: path.into(),
            version,
        });
    }
    serde_json::from_slice(&text).map(Some).map_err(damaged)
}

fn write<T: Serialize>(path: &Path, content: &T) -> Result<(), Trouble> {
    serde_json::to_vec_pretty(content)
        .map_err(io::Error::from)
        .and_then(|text| replace(path, &text))
        .map_err(|error| Trouble::Unwritten {
            path: path.into(),
            why: error.to_string(),
        })
}

/// Replaces a file in one step, so that a power cut leaves the old one or the
/// new one, and never half of it.
fn replace(path: &Path, text: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let new = path.with_extension("new");
    // One that an earlier attempt left may be open to others.
    match fs::remove_file(&new) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(text)?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    // Not every file system can do this, and the file is in place.
    let _ = fs::File::open(folder).and_then(|folder| folder.sync_all());
    Ok(())
}
