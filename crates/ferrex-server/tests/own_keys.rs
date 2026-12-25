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
