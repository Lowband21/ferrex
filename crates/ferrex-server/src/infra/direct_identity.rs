//! Durable transport identity, bound to the existing database server UUID.
use anyhow::{Context, ensure};
use ferrex_connect::SecretKey;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredIdentity {
    version: u32,
    server_id: Uuid,
    secret_key: [u8; 32],
}

pub fn load(path: &Path, expected: Uuid) -> anyhow::Result<SecretKey> {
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
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "invalid direct identity file size");
    let record: StoredIdentity = serde_json::from_slice(&bytes).context("invalid direct identity file; restore its backup rather than regenerating the server key")?;
    ensure!(
        record.version == 1 && record.server_id == expected,
        "{} belongs to the database of another server. Bring back the right \
         file, or move this one away: devices have to be paired again then",
        path.display()
    );
    Ok(SecretKey::from_bytes(&record.secret_key))
}

pub fn load_or_create(
    path: &Path,
    server_id: Uuid,
) -> anyhow::Result<SecretKey> {
    match fs::symlink_metadata(path) {
        Ok(_) => return load(path, server_id),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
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
    let key = SecretKey::generate();
    let record = StoredIdentity {
        version: 1,
        server_id,
        secret_key: key.to_bytes(),
    };
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return load(path, server_id);
        }
        Err(e) => return Err(e).context("create direct identity file"),
    };
    file.write_all(&serde_json::to_vec(&record)?)?;
    file.sync_all()?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_preserves_key_and_wrong_database_cannot_adopt_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state/identity.json");
        let server = Uuid::new_v4();
        let first = load_or_create(&path, server).unwrap().public();
        assert_eq!(first, load_or_create(&path, server).unwrap().public());
        assert!(load_or_create(&path, Uuid::new_v4()).is_err());
        fs::write(&path, b"partial write").unwrap();
        assert!(load_or_create(&path, server).is_err());
    }
}
