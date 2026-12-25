//! The two keys behind passwords and tokens.
//!
//! One is a part of every password before it is hashed, so that a stolen
//! database is not enough to guess any. The other one does the same for
//! tokens. An operator can choose them. Otherwise the server makes them up
//! and keeps them in its home, and its backups contain them: without the
//! first one, no password in a restored database would be right. So a backup
//! also has a sample of its passwords, which shows whether a server would get
//! them right.

use crate::infra::config::AuthConfig;
use anyhow::{Context, anyhow, bail};
use ferrex_core::domain::users::auth::AuthCrypto;
use rand::{Rng, distr::Alphanumeric};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use tracing::info;

/// The file with the keys that a server made up.
pub const FILE: &str = "keys.toml";
const HEAD: &str = "\
# Ferrex made these up for this server. Do not share them, and do not change
# them: passwords and sign-ins only work with the keys they were made with.
";
const LENGTH: usize = 64;
/// What a backup has the hash of, as if it were somebody's password.
const SAMPLE: &str = "a password of nobody";

/// The keys that the server made up.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    password_pepper: Option<String>,
    token_key: Option<String>,
}

impl Kept {
    fn read(home: &Path) -> anyhow::Result<Self> {
        let file = home.join(FILE);
        match fs::read_to_string(&file) {
            Ok(text) => Self::parse(&text)
                .with_context(|| format!("{} is damaged", file.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Ok(Self::default())
            }
            Err(error) => {
                let what = format!("cannot read {}", file.display());
                Err(error).context(what)
            }
        }
    }

    /// What the parser says would quote a key, so only the line is told.
    fn parse(text: &str) -> anyhow::Result<Self> {
        toml::from_str(text).map_err(|error: toml::de::Error| {
            let before = error.span().and_then(|at| text.get(..at.start));
            match before {
                Some(before) => {
                    let line = before.matches('\n').count() + 1;
                    anyhow!("line {line} cannot be read")
                }
                None => anyhow!("it cannot be read"),
            }
        })
    }
}

/// Finds the keys, or makes them up for a new server. A restore can bring
/// back others, so it has to come first.
pub async fn load(
    pool: &PgPool,
    chosen: &AuthConfig,
    home: &Path,
) -> anyhow::Result<AuthCrypto> {
    let file = home.join(FILE);
    let mut kept = Kept::read(home)?;
    let missing =
        chosen.password_pepper.is_none() && kept.password_pepper.is_none();
    if missing && has_accounts(pool).await? {
        bail!(
            "The passwords of this server's accounts need the \
             AUTH_PASSWORD_PEPPER that they were set with. Set it again, or \
             bring back {}.",
            file.display()
        );
    }
    let mut new = false;
    let pepper = match chosen.password_pepper.as_ref() {
        Some(pepper) => pepper,
        None => made_once(&mut kept.password_pepper, &mut new),
    };
    let token_key = match chosen.token_key.as_ref() {
        Some(key) => key,
        None => made_once(&mut kept.token_key, &mut new),
    };
    let crypto = AuthCrypto::new(pepper, token_key)?;
    if new {
        write(&file, &kept)
            .with_context(|| format!("cannot write {}", file.display()))?;
        info!(file = %file.display(), "made up the server's own keys");
    }
    Ok(crypto)
}

fn made_once<'a>(kept: &'a mut Option<String>, new: &mut bool) -> &'a String {
    kept.get_or_insert_with(|| {
        *new = true;
        let letters = rand::rng().sample_iter(Alphanumeric).take(LENGTH);
        letters.map(char::from).collect()
    })
}

/// The pepper of this server, unless only its operator knows it: a command
/// does not always get the variables that the server is started with.
fn pepper(chosen: &AuthConfig, home: &Path) -> anyhow::Result<Option<String>> {
    Ok(match &chosen.password_pepper {
        Some(pepper) => Some(pepper.clone()),
        None => Kept::read(home)?.password_pepper,
    })
}

/// Whether there is something here that [`objection`] can go by.
pub fn are_known(chosen: &AuthConfig, home: &Path) -> anyhow::Result<bool> {
    Ok(pepper(chosen, home)?.is_some())
}

/// What a backup of this server notes about the passwords in it.
pub fn sample(
    chosen: &AuthConfig,
    home: &Path,
) -> anyhow::Result<Option<String>> {
    match pepper(chosen, home)? {
        Some(pepper) => Ok(Some(hashing(&pepper)?.hash_password(SAMPLE)?)),
        None => Ok(None),
    }
}

fn hashing(pepper: &str) -> anyhow::Result<AuthCrypto> {
    Ok(AuthCrypto::new(pepper, "there are no tokens")?)
}

/// Why every password in a backup would be wrong here, if that is so.
///
/// It brings the [`sample`] of the server that made it, unless it is an older
/// one, and that server's [`FILE`], if it made up a key. `is_foreign` says
/// that this was another server.
pub fn objection(
    chosen: &AuthConfig,
    home: &Path,
    sample: Option<&str>,
    keys: Option<&[u8]>,
    is_foreign: bool,
) -> anyhow::Result<Option<&'static str>> {
    let brought = keys.map(|keys| Kept::parse(str::from_utf8(keys)?));
    let brought = brought.transpose();
    let brought = brought.context("the keys in the backup are damaged")?;
    // They take the place of those here, but never that of a chosen one.
    let made_up = match &brought {
        Some(kept) => kept.password_pepper.clone(),
        None => Kept::read(home)?.password_pepper,
    };
    let brought = brought.and_then(|kept| kept.password_pepper);
    let is_right = |pepper: &Option<String>| -> anyhow::Result<bool> {
        match (sample, pepper, &brought) {
            (Some(sample), Some(pepper), _) => {
                Ok(hashing(pepper)?.verify_password(SAMPLE, sample)?)
            }
            (Some(_), None, _) => Ok(false),
            (None, _, Some(_)) => Ok(*pepper == brought),
            (None, _, None) => Ok(!is_foreign),
        }
    };
    Ok(if is_right(&chosen.password_pepper.clone().or(made_up))? {
        None
    } else if brought.is_some() && is_right(&brought)? {
        Some(
            "The passwords in this backup only work with the key that it \
             brings along, but this server has an AUTH_PASSWORD_PEPPER, \
             which counts instead. Give that the value of password_pepper \
             from home/keys.toml in the backup first.",
        )
    } else if sample.is_some() {
        Some(
            "The passwords in this backup only work with the \
             AUTH_PASSWORD_PEPPER of the server that made it. Give this \
             server the same one first.",
        )
    } else {
        Some(
            "This backup is from another server and does not say which \
             AUTH_PASSWORD_PEPPER its passwords need. Give a new server the \
             one of that server, and put the backup into its folder for \
             backups before the first start.",
        )
    })
}

async fn has_accounts(pool: &PgPool) -> sqlx::Result<bool> {
    sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM users) AS "any!""#)
        .fetch_one(pool)
        .await
}

/// Only the server's own user can read it, from the first moment.
fn write(file: &Path, kept: &Kept) -> anyhow::Result<()> {
    let home = file.parent().context("it has no folder")?;
    fs::create_dir_all(home)?;
    let mut new = NamedTempFile::new_in(home)?;
    new.write_all(HEAD.as_bytes())?;
    new.write_all(toml::to_string(kept)?.as_bytes())?;
    new.as_file().sync_all()?;
    new.persist(file)?;
    Ok(())
}
