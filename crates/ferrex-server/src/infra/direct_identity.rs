//! Durable transport identity, bound to the existing database server UUID.
use crate::infra::keep;
use anyhow::{Context, ensure};
use ferrex_connect::{SecretKey, persistence::atomic_json};
use ferrexctl::models::direct::IDENTITY;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};
use tracing::{info, warn};
use uuid::Uuid;

/// A file with a key is much smaller.
const LARGEST: u64 = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredIdentity {
    version: u32,
    server_id: Uuid,
    secret_key: [u8; 32],
}

/// What a file with a key has in it, whoever it belongs to.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    // To open anything else can take forever.
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("this is not a file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LARGEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGEST {
        return Err(io::Error::other("this is too large for a key"));
    }
    Ok(bytes)
}

fn open(path: &Path, expected: Uuid) -> anyhow::Result<SecretKey> {
    let metadata =
        fs::symlink_metadata(path).context("read direct identity metadata")?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "direct identity must be a regular private file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "direct identity must not be readable by group or other users (chmod 600)"
        );
    }
    let record: StoredIdentity = serde_json::from_slice(&read(path)?).context("invalid direct identity file; restore its backup rather than regenerating the server key")?;
    ensure!(
        record.version == 1 && record.server_id == expected,
        "{} belongs to the database of another server. Bring back the right \
         file, or move this one away: devices have to be paired again then",
        path.display()
    );
    Ok(SecretKey::from_bytes(&record.secret_key))
}

/// The key that this server calls other servers with. It always is the same
/// one, so a friend's server knows this one again. Nobody can get from it to
/// the key that players know this server by.
pub fn calling_key(own: &SecretKey) -> SecretKey {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"ferrex/calls-other-servers/v1/");
    hash.update(own.to_bytes());
    SecretKey::from_bytes(&hash.finalize().into())
}

/// The key that a restore has put into the server's home, if it belongs to
/// this server. If it cannot be used, somebody has to look at it: a new key
/// would lock out every paired device.
fn brought(home: &Path, server_id: Uuid) -> anyhow::Result<Option<SecretKey>> {
    let file = home.join(IDENTITY);
    if !file.is_file() {
        return Ok(None);
    }
    let cannot = || format!("cannot use the key in {}", file.display());
    let theirs = keep::server_in(&read(&file).with_context(cannot)?);
    if theirs.is_some_and(|theirs| theirs != server_id) {
        return Ok(None);
    }
    open(&file, server_id).map(Some).with_context(cannot)
}

/// The key at `path`. If another server's is there, or something that is no
/// key, the one that a restore has put into the server's `home` counts.
pub fn load(
    path: &Path,
    home: &Path,
    server_id: Uuid,
) -> anyhow::Result<SecretKey> {
    let error = match open(path, server_id) {
        Ok(key) => return Ok(key),
        Err(error) => error,
    };
    // One that names this server or cannot be read may be the key that
    // devices know, so somebody has to repair it.
    let is_another = |file: Vec<u8>| keep::server_in(&file) != Some(server_id);
    if read(path).is_ok_and(is_another)
        && let Ok(Some(key)) = brought(home, server_id)
    {
        // It stays there: with copied settings, another server may use it.
        warn!(
            "{} is not the key of this server, so the one in {} counts. Move \
             the first one away, and the next start puts the second one there",
            path.display(),
            home.join(IDENTITY).display()
        );
        return Ok(key);
    }
    Err(error)
}

/// The key at `path`. If there is none, the one that a restore has put into
/// the server's `home` takes its place, or else the server makes a new one.
pub fn load_or_create(
    path: &Path,
    home: &Path,
    server_id: Uuid,
) -> anyhow::Result<SecretKey> {
    match fs::symlink_metadata(path) {
        Ok(_) => return load(path, home, server_id),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let brought = brought(home, server_id)?;
    let parent = path
        .parent()
        .context("direct identity has no parent directory")?;
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory
        .create(parent)
        .context("create private direct identity directory")?;
    let record = |key: &SecretKey| StoredIdentity {
        version: 1,
        server_id,
        secret_key: key.to_bytes(),
    };
    let place = path.display();
    if let Some(key) = brought {
        atomic_json(path, &record(&key))
            .with_context(|| format!("cannot write {place}"))?;
        info!("{place} has the key for remote access from a backup now");
        return Ok(key);
    }
    let key = SecretKey::generate();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return load(path, home, server_id);
        }
        Err(e) => return Err(e).context("create direct identity file"),
    };
    file.write_all(&serde_json::to_vec(&record(&key))?)?;
    file.sync_all()?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The server's home, the default place for its key and a chosen one.
    fn places() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let place = |name| home.path().join(name);
        let (default, chosen) = (place(IDENTITY), place("state/identity.json"));
        (home, default, chosen)
    }

    /// What devices know this server by, or why they cannot reach it.
    fn known(
        path: &Path,
        home: &tempfile::TempDir,
        server: Uuid,
    ) -> Result<String, String> {
        let key = load_or_create(path, home.path(), server);
        key.map(|key| key.public().to_string())
            .map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn restart_preserves_key_and_wrong_database_cannot_adopt_it() {
        let (home, default, chosen) = places();
        for path in [chosen, default] {
            let server = Uuid::new_v4();
            let first = known(&path, &home, server);
            assert!(first.is_ok(), "{first:?}");
            assert_eq!(known(&path, &home, server), first);
            assert!(known(&path, &home, Uuid::new_v4()).is_err());
            fs::write(&path, b"partial write").unwrap();
            assert!(known(&path, &home, server).is_err());
        }
    }

    #[test]
    fn a_key_from_a_backup_takes_the_place_of_a_missing_one() {
        let (home, default, chosen) = places();
        let server = Uuid::new_v4();
        let paired = known(&default, &home, server);
        assert!(paired.is_ok(), "{paired:?}");
        assert_eq!(known(&chosen, &home, server), paired);
        // It is a file of its own, and nobody else can read it.
        fs::remove_file(&default).unwrap();
        assert_eq!(known(&chosen, &home, server), paired);
    }

    #[test]
    fn a_key_that_cannot_be_used_is_not_replaced_without_a_word() {
        let (home, default, chosen) = places();
        fs::write(&default, b"partial write").unwrap();
        let why = known(&chosen, &home, Uuid::new_v4()).unwrap_err();
        assert!(why.contains(IDENTITY), "{why}");
        assert!(!chosen.exists());
    }

    #[test]
    fn the_key_of_another_server_from_a_backup_changes_nothing() {
        let (home, default, chosen) = places();
        let theirs = known(&default, &home, Uuid::new_v4());
        let file = fs::read(&default).unwrap();
        let server = Uuid::new_v4();
        let ours = known(&chosen, &home, server);
        assert!(ours.is_ok() && ours != theirs, "{ours:?}");
        assert_eq!(known(&chosen, &home, server), ours);
        assert_eq!(fs::read(&default).unwrap(), file);
    }

    #[test]
    fn a_key_from_a_backup_counts_while_another_one_is_in_its_place() {
        let (home, default, chosen) = places();
        let server = Uuid::new_v4();
        // The new server has made its own before the backup came.
        assert!(known(&chosen, &home, Uuid::new_v4()).is_ok());
        let paired = known(&default, &home, server);
        for damaged in [false, true] {
            if damaged {
                fs::write(&chosen, b"partial write").unwrap();
            }
            let files = || [&default, &chosen].map(|file| fs::read(file).ok());
            let before = files();
            assert_eq!(known(&chosen, &home, server), paired);
            let shared = load(&chosen, home.path(), server).unwrap();
            assert_eq!(Ok(shared.public().to_string()), paired);
            assert_eq!(files(), before);
        }
        fs::remove_file(&chosen).unwrap();
        assert_eq!(known(&chosen, &home, server), paired);
        assert!(open(&chosen, server).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_key_of_this_server_that_others_can_read_has_to_be_repaired() {
        use std::os::unix::fs::PermissionsExt;
        let (home, default, chosen) = places();
        let server = Uuid::new_v4();
        let paired = known(&chosen, &home, server);
        assert_ne!(known(&default, &home, server), paired);
        let mode = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(&chosen, mode).unwrap();
        };
        mode(0o644);
        let why = known(&chosen, &home, server).unwrap_err();
        assert!(why.contains("chmod 600"), "{why}");
        mode(0o600);
        assert_eq!(known(&chosen, &home, server), paired);
    }
}
