//! Private, persistent storage in either kind of native webOS installation.
//! Only the native webOS entry point opts in, before the player starts.

use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use aes_gcm::{Aes256Gcm, Key};
use anyhow::{Context, Result, ensure};
use rustix::{fs::OFlags, process::geteuid};
use zeroize::Zeroizing;

static ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Call before starting the runtime or looking up the selected server.
/// Fail at startup if the sandbox has no private, persistent storage.
pub fn initialize() -> Result<&'static Path> {
    if let Some(root) = profile() {
        return Ok(root);
    }
    ensure!(!geteuid().is_root(), "Expected an ordinary webOS app");
    let install = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned));
    let candidates = [
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        Some(PathBuf::from("/media/developer")),
        install,
    ];
    let root = choose(candidates.into_iter().flatten())?;
    Ok(ROOT.get_or_init(|| root))
}

pub(crate) fn profile() -> Option<&'static Path> {
    ROOT.get().map(PathBuf::as_path)
}

// Homebrew launches the ELF directly, with no environment wrapper.
pub(crate) fn release_version(exe: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Build {
        version: String,
    }

    let file = fs::File::open(exe.with_file_name("build-info.json")).ok()?;
    let Build { version } = serde_json::from_reader(file.take(4096)).ok()?;
    let mut numbers = version.split('.');
    for _ in 0..3 {
        let part = numbers.next()?;
        if part.len() > 9 || part.parse::<u32>().ok()?.to_string() != part {
            return None;
        }
    }
    numbers.next().is_none().then_some(version)
}

fn private(metadata: &fs::Metadata) -> bool {
    metadata.uid() == geteuid().as_raw() && metadata.mode() & 0o077 == 0
}

fn prepare(root: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(root) {
        Ok(()) => (),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let stat = fs::symlink_metadata(root)?;
    ensure!(stat.is_dir() && private(&stat), "Unsafe webOS profile");
    // Some directories exist and are readable, but the jail mounts them
    // read-only. Check creation and removal before selecting this one.
    tempfile::NamedTempFile::new_in(root)?.close()?;
    Ok(())
}

fn choose(bases: impl IntoIterator<Item = PathBuf>) -> Result<PathBuf> {
    let mut roots = Vec::new();
    for base in bases {
        if !base.is_absolute() {
            continue;
        }
        let Ok(base) = base.canonicalize() else {
            continue;
        };
        if ["/tmp", "/run", "/var/tmp", "/dev", "/proc", "/sys"]
            .iter()
            .any(|transient| base.starts_with(transient))
            || base == Path::new("/")
        {
            continue;
        }
        // An app home can be a RAM filesystem even when its name looks
        // permanent. Test the mount without creating a profile there.
        let Ok(info) = rustix::fs::statfs(&base) else {
            continue;
        };
        if volatile_type(info.f_type as u32) {
            continue;
        }
        roots.push(base.join(".ferrex-webos"));
    }
    choose_private(roots)
}

fn volatile_type(kind: u32) -> bool {
    const TMPFS: u32 = 0x0102_1994;
    const RAMFS: u32 = 0x8584_58f6;
    matches!(kind, TMPFS | RAMFS)
}

fn choose_private(mut roots: Vec<PathBuf>) -> Result<PathBuf> {
    // A different installation may make an earlier directory writable.
    // Prefer reopening our existing credentials to making a fresh profile.
    roots.sort_by_key(|dir| !dir.is_dir());
    roots
        .into_iter()
        .find(|dir| prepare(dir).is_ok())
        .context("No writable private webOS profile")
}

/// This identifier goes on the wire. It has no relationship to the cache
/// key, and collecting network, disk or memory details is unnecessary.
pub(crate) fn public_id() -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut id = [0u8; 32];
    getrandom::fill(&mut id).map_err(|e| anyhow::anyhow!("Device ID: {e}"))?;
    Ok(format!("{:x}", Sha256::digest(id)))
}

const KEY_FILE: &str = "login.key";

fn load_key(path: &Path) -> Result<Key<Aes256Gcm>> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let stat = file.metadata()?;
    ensure!(
        stat.is_file()
            && stat.nlink() == 1
            && stat.len() == 32
            && private(&stat),
        "Invalid or exposed webOS login key"
    );
    let mut bytes = Zeroizing::new([0u8; 32]);
    file.read_exact(&mut *bytes)?;
    Ok(Key::<Aes256Gcm>::from(*bytes))
}

pub(crate) fn login_key(cache: &Path, saving: bool) -> Result<Key<Aes256Gcm>> {
    let parent = cache.parent().context("Missing login directory")?;
    if saving {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(parent)?;
    }
    let stat = fs::symlink_metadata(parent)?;
    ensure!(
        stat.is_dir()
            && stat.uid() == geteuid().as_raw()
            && stat.mode() & 0o022 == 0
            && parent.canonicalize()? == parent,
        "Unsafe webOS login directory"
    );
    if let Some(root) = profile() {
        ensure!(
            parent.starts_with(root) && private(&fs::symlink_metadata(root)?),
            "Login directory outside private webOS profile"
        );
    }
    let path = parent.join(KEY_FILE);
    // Only first save can generate a key. A lost or invalid key must never
    // make an existing encrypted login silently turn into a new one.
    if saving && !cache.try_exists()? && !path.try_exists()? {
        let mut bytes = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *bytes)
            .map_err(|e| anyhow::anyhow!("Login key: {e}"))?;
        let mut staging = tempfile::NamedTempFile::new_in(parent)?;
        staging.write_all(&*bytes)?;
        staging.as_file().sync_all()?;
        match staging.persist_noclobber(&path) {
            Ok(_) => fs::File::open(parent)?.sync_all()?,
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.error.into()),
        }
    }
    load_key(&path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn profile_uses_writable_private_folders_and_reopens_existing_one() {
        assert!(volatile_type(0x0102_1994));
        assert!(volatile_type(0x8584_58f6));
        assert!(!volatile_type(0xef53));
        let tmp = tempfile::tempdir().unwrap();
        let blocked = tmp.path().join("file");
        fs::write(&blocked, b"").unwrap();
        let public = tmp.path().join("unprotected");
        fs::create_dir(&public).unwrap();
        fs::set_permissions(&public, fs::Permissions::from_mode(0o755))
            .unwrap();
        let link = tmp.path().join("link");
        symlink(tmp.path(), &link).unwrap();
        let good = tmp.path().join("good");
        let chosen = choose_private(vec![
            blocked.clone(),
            public.clone(),
            link.clone(),
            good.clone(),
        ])
        .unwrap();
        assert_eq!(chosen, good);
        assert_eq!(fs::metadata(&chosen).unwrap().mode() & 0o777, 0o700);
        let first = tmp.path().join("now-writable");
        assert_eq!(
            choose_private(vec![first.clone(), good.clone()]).unwrap(),
            good
        );
        assert!(!first.exists());
        assert!(choose_private(vec![public, link, blocked]).is_err());
        assert!(choose([PathBuf::from("."), PathBuf::from("/tmp")]).is_err());
    }

    #[test]
    fn refuses_symlinked_login_directories_and_shared_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let linked = tmp.path().join("linked");
        fs::DirBuilder::new().mode(0o700).create(&real).unwrap();
        symlink(&real, &linked).unwrap();
        assert!(login_key(&linked.join("cache"), true).is_err());
        assert!(!real.join(KEY_FILE).exists());
        let cache = real.join("cache");
        let _secret = login_key(&cache, true).unwrap();
        fs::hard_link(real.join(KEY_FILE), tmp.path().join("exposed")).unwrap();
        assert!(login_key(&cache, false).is_err());
        assert!(login_key(&cache, true).is_err());
    }

    #[test]
    fn reads_the_release_identity_beside_the_player() {
        let tmp = tempfile::tempdir().unwrap();
        let player = tmp.path().join("ferrex-player");
        let info = tmp.path().join("build-info.json");
        assert_eq!(release_version(&player), None);
        for version in
            ["1.02.3", "1.2", "1.2.3.4", "1.2.3-foo", "0.0.0000010000"]
        {
            fs::write(
                &info,
                serde_json::json!({"version":version}).to_string(),
            )
            .unwrap();
            assert_eq!(release_version(&player), None);
        }
        fs::write(info, r#"{"version":"1.23.4","revision":"abcd"}"#).unwrap();
        assert_eq!(release_version(&player).as_deref(), Some("1.23.4"));
    }

    #[test]
    fn rejects_missing_corrupt_public_and_linked_key() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("auth.enc");
        let key = tmp.path().join(KEY_FILE);
        assert!(login_key(&cache, false).is_err());
        assert!(!key.exists());
        let generated = login_key(&cache, true).unwrap();
        assert_eq!(fs::metadata(&key).unwrap().mode() & 0o777, 0o600);
        assert_eq!(generated, login_key(&cache, false).unwrap());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(login_key(&cache, true).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&key, [0; 31]).unwrap();
        assert!(login_key(&cache, true).is_err());
        assert_eq!(fs::metadata(&key).unwrap().len(), 31);
        fs::remove_file(&key).unwrap();
        fs::write(&cache, [0; 32]).unwrap();
        assert!(login_key(&cache, true).is_err());
        assert!(!key.exists());
        symlink(&cache, &key).unwrap();
        assert!(login_key(&cache, false).is_err());
    }
}
