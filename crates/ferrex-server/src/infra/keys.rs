//! The two keys behind passwords and tokens.
//!
//! One is a part of every password before it is hashed, so that a stolen
//! database is not enough to guess any. The other one does the same for
//! tokens. An operator can choose them. Otherwise the server makes them up
//! and keeps them in its home, and its backups contain them: without the
//! first one, no password in a restored database would be right.

use crate::infra::config::AuthConfig;
use anyhow::{Context, bail};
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

const FILE: &str = "keys.toml";
const HEAD: &str = "\
# Ferrex made these up for this server. Do not share them, and do not change
# them: passwords and sign-ins only work with the keys they were made with.
";
const LENGTH: usize = 64;

/// The keys that the server made up.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    password_pepper: Option<String>,
    token_key: Option<String>,
}

/// Finds the keys, or makes them up for a new server. A restore can bring
/// back others, so it has to come first.
pub async fn load(
    pool: &PgPool,
    chosen: &AuthConfig,
    home: &Path,
) -> anyhow::Result<AuthCrypto> {
    let file = home.join(FILE);
    let mut kept = match fs::read_to_string(&file) {
        Ok(text) => toml::from_str(&text)
            .with_context(|| format!("{} is damaged", file.display()))?,
        Err(error) if error.kind() == ErrorKind::NotFound => Kept::default(),
        Err(error) => {
            let what = format!("cannot read {}", file.display());
            return Err(error).context(what);
        }
    };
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
