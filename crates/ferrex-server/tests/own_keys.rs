//! A server without chosen secrets makes up its own and never loses them.

use anyhow::Result;
use ferrex_server::infra::{config::AuthConfig, keys};
use sqlx::PgPool;
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

const NOTHING: AuthConfig = AuthConfig {
    password_pepper: None,
    token_key: None,
    setup_token: None,
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn passwords_stay_right_without_a_chosen_secret(
    pool: PgPool,
) -> Result<()> {
    let home = tempdir()?;
    let first = keys::load(&pool, &NOTHING, home.path()).await?;
    let password = first.hash_password("correct horse")?;
    let token = first.hash_token("a token");
    sqlx::query("INSERT INTO users(id, username, display_name) VALUES ($1, 'anna', 'Anna')")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await?;

    let again = keys::load(&pool, &NOTHING, home.path()).await?;
    assert!(again.verify_password("correct horse", &password)?);
    assert_eq!(again.hash_token("a token"), token);

    // New ones would lock everybody out without a word.
    let empty = tempdir()?;
    let lost = keys::load(&pool, &NOTHING, empty.path()).await.unwrap_err();
    assert!(lost.to_string().contains("AUTH_PASSWORD_PEPPER"), "{lost}");
    assert_eq!(fs::read_dir(empty.path())?.count(), 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = fs::metadata(home.path().join("keys.toml"))?;
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
    Ok(())
}

#[test]
fn a_damaged_file_does_not_bring_its_keys_into_the_log() -> Result<()> {
    let home = tempdir()?;
    for damaged in ["\"48213377", "48213377", "\"\" 48213377"] {
        let text = format!("# Ours\npassword_pepper = {damaged}\n");
        fs::write(home.path().join("keys.toml"), text)?;
        let why = keys::sample(&NOTHING, home.path()).unwrap_err();
        let why = format!("{why:#}");
        let line = "keys.toml is damaged: line 2 cannot be read";
        assert!(why.ends_with(line), "{why}");
    }
    Ok(())
}

#[test]
fn an_older_backup_says_less_about_its_passwords() -> Result<()> {
    let home = tempdir()?;
    let ours = "password_pepper = \"ours\"\n";
    fs::write(home.path().join("keys.toml"), ours)?;
    let theirs: &[u8] = b"password_pepper = \"theirs\"\n";
    let chosen = |pepper: &str| AuthConfig {
        password_pepper: Some(pepper.into()),
        ..NOTHING
    };
    let objection = |chosen: &AuthConfig, keys, is_foreign| {
        keys::objection(chosen, home.path(), None, keys, is_foreign)
    };
    // Every server had a chosen one then, and this one has it still.
    assert_eq!(objection(&chosen("any"), None, false)?, None);
    let why = objection(&chosen("any"), None, true)?.unwrap();
    assert!(why.contains("another server"), "{why}");

    // One that was made up is in the backup and takes the place of ours.
    assert_eq!(objection(&NOTHING, Some(theirs), true)?, None);
    assert_eq!(objection(&chosen("theirs"), Some(theirs), true)?, None);
    let why = objection(&chosen("ours"), Some(theirs), true)?.unwrap();
    assert!(why.contains("password_pepper"), "{why}");
    let half = objection(&NOTHING, Some(b"password_pepper = \"their"), true);
    let why = format!("{:#}", half.unwrap_err());
    assert!(why.contains("damaged") && !why.contains("their"), "{why}");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_chosen_secret_counts_and_is_written_nowhere(
    pool: PgPool,
) -> Result<()> {
    let home = tempdir()?;
    let chosen = AuthConfig {
        password_pepper: Some("chosen-chosen-chosen-chosen-chosen".into()),
        ..NOTHING
    };
    let crypto = keys::load(&pool, &chosen, home.path()).await?;
    let password = crypto.hash_password("correct horse")?;
    let file = fs::read_to_string(home.path().join("keys.toml"))?;
    assert!(!file.contains("chosen-chosen"), "{file}");
    assert!(
        file.contains("token_key"),
        "the other one was made up: {file}"
    );

    let made_up = keys::load(&pool, &NOTHING, home.path()).await?;
    assert!(!made_up.verify_password("correct horse", &password)?);
    let again = keys::load(&pool, &chosen, home.path()).await?;
    assert!(again.verify_password("correct horse", &password)?);
    Ok(())
}
