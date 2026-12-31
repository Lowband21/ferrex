//! Keeps the logins of origins sealed.
//!
//! A login lies in the database, and what opens it in a file of its own. A
//! backup takes the first and not the second, so nobody gets into a
//! provider's account with a backup alone. After a restore on another machine
//! somebody has to enter the logins again.

use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Context, anyhow};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ferrex_sources::Secret;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use uuid::Uuid;
use zeroize::Zeroizing;

/// The file with the key. Backups only take files of other kinds.
pub const FILE: &str = "origins.key";
const NONCE: usize = 12;

/// Seals logins and opens them.
#[derive(Debug, Clone)]
pub struct Vault {
    file: PathBuf,
}

/// The two words of a login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub user: Secret,
    pub password: Secret,
}

#[derive(Serialize, Deserialize)]
struct Kept<'a> {
    #[serde(borrow)]
    user: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    password: std::borrow::Cow<'a, str>,
}

type Key = Zeroizing<[u8; 32]>;

impl Vault {
    /// Uses the key in the server's home, once there is something to seal.
    pub fn at(home: &Path) -> Self {
        Self {
            file: home.join(FILE),
        }
    }

    /// Seals a login for one origin. For any other it does not open.
    pub fn seal(&self, origin: Uuid, words: &Words) -> anyhow::Result<Vec<u8>> {
        let key = match self.key()? {
            Some(key) => key,
            None => self.make()?,
        };
        let kept = Kept {
            user: words.user.reveal().into(),
            password: words.password.reveal().into(),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&kept)?);
        let mut nonce = [0; NONCE];
        rand::rng().fill_bytes(&mut nonce);
        let payload = Payload {
            msg: &plain,
            aad: &binding(origin),
        };
        let sealed = Aes256Gcm::new((&*key).into())
            .encrypt(Nonce::from_slice(&nonce), payload)
            .map_err(|_| anyhow!("cannot seal a login"))?;
        Ok([&nonce[..], &sealed].concat())
    }

    /// Opens a login. `None` when it was sealed with another key, as after a
    /// restore on another machine.
    pub fn open(
        &self,
        origin: Uuid,
        sealed: &[u8],
    ) -> anyhow::Result<Option<Words>> {
        let Some(key) = self.key()? else {
            return Ok(None);
        };
        let Some((nonce, msg)) = sealed.split_at_checked(NONCE) else {
            return Ok(None);
        };
        let payload = Payload {
            msg,
            aad: &binding(origin),
        };
        let plain = Aes256Gcm::new((&*key).into())
            .decrypt(Nonce::from_slice(nonce), payload)
            .map(Zeroizing::new);
        let Ok(plain) = plain else {
            return Ok(None);
        };
        // The reason would quote what is in it.
        let kept: Kept<'_> = serde_json::from_slice(&plain)
            .map_err(|_| anyhow!("a sealed login is damaged"))?;
        Ok(Some(Words {
            user: Secret::new(kept.user),
            password: Secret::new(kept.password),
        }))
    }

    /// What an origin calls somebody who watches. It is the same each time and
    /// different for every origin, and nobody can tell from it who they are.
    pub fn alias(&self, origin: Uuid, user: Uuid) -> anyhow::Result<String> {
        let key = match self.key()? {
            Some(key) => key,
            None => self.make()?,
        };
        let mut hash = Sha256::new();
        hash.update(b"ferrex/viewer/v1/");
        hash.update(*key);
        hash.update(origin.as_bytes());
        hash.update(user.as_bytes());
        // Once more, so that nobody can go on from the result.
        let hash = Sha256::digest(hash.finalize());
        Ok(URL_SAFE_NO_PAD.encode(&hash[..12]))
    }

    fn key(&self) -> anyhow::Result<Option<Key>> {
        let shown = self.file.display();
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => Zeroizing::new(text),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => {
                return Err(error).context(format!("cannot read {shown}"));
            }
        };
        let mut key = Key::default();
        let length = STANDARD.decode_slice(text.trim(), &mut *key);
        if length != Ok(key.len()) {
            anyhow::bail!("{shown} is damaged");
        }
        Ok(Some(key))
    }

    /// Makes up a key. Another request can have done so at the same time, and
    /// then that one counts.
    fn make(&self) -> anyhow::Result<Key> {
        let home = self.file.parent().context("the key needs a folder")?;
        // A new server may have had nothing to keep yet.
        fs::create_dir_all(home)
            .with_context(|| format!("cannot make {}", home.display()))?;
        let mut key = Key::default();
        rand::rng().fill_bytes(&mut *key);
        // Only the server may read it from the start.
        let mut file = NamedTempFile::new_in(home)?;
        let text = Zeroizing::new(STANDARD.encode(*key));
        writeln!(file, "{}", *text)?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(&self.file) {
            Ok(_) => Ok(key),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                self.key()?.context("the key has just gone")
            }
            Err(error) => Err(error.error)
                .context(format!("cannot write {}", self.file.display())),
        }
    }
}

fn binding(origin: Uuid) -> Vec<u8> {
    format!("ferrex/origin/login/v1/{origin}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Words {
        Words {
            user: Secret::new("ann"),
            password: Secret::new("open sesame"),
        }
    }

    #[test]
    fn a_login_opens_only_for_its_origin_and_with_its_key() {
        let home = tempfile::tempdir().unwrap();
        let vault = Vault::at(&home.path().join("not/there/yet"));
        let origin = Uuid::now_v7();
        let sealed = vault.seal(origin, &words()).unwrap();
        for word in ["ann", "sesame"] {
            let word = word.as_bytes();
            assert!(!sealed.windows(word.len()).any(|part| part == word));
        }
        assert_eq!(vault.open(origin, &sealed).unwrap(), Some(words()));
        assert_eq!(vault.open(Uuid::now_v7(), &sealed).unwrap(), None);
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(vault.open(origin, &changed).unwrap(), None);
        assert_eq!(vault.open(origin, b"short").unwrap(), None);
        // The same words look different each time.
        assert_ne!(vault.seal(origin, &words()).unwrap(), sealed);

        let elsewhere = tempfile::tempdir().unwrap();
        let other = Vault::at(elsewhere.path());
        assert_eq!(other.open(origin, &sealed).unwrap(), None);
        other.seal(origin, &words()).unwrap();
        assert_eq!(other.open(origin, &sealed).unwrap(), None);
    }

    #[test]
    fn a_viewer_has_another_name_everywhere() {
        let home = tempfile::tempdir().unwrap();
        let vault = Vault::at(home.path());
        let [one, two] = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let ann = vault.alias(one, two).unwrap();
        assert_eq!(vault.alias(one, two).unwrap(), ann);
        assert_ne!(vault.alias(two, two).unwrap(), ann);
        assert_ne!(vault.alias(one, one).unwrap(), ann);
        assert_eq!(ann.len(), 16);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_server_reads_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        Vault::at(home.path()).seal(Uuid::nil(), &words()).unwrap();
        let file = home.path().join(FILE);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // A damaged key is said, and never replaced by a new one.
        fs::write(&file, "nonsense").unwrap();
        assert!(Vault::at(home.path()).seal(Uuid::nil(), &words()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "nonsense");
    }
}
