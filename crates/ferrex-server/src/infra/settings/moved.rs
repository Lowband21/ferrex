//! Moves settings that earlier versions kept in the database.

use super::sign_in;
use crate::infra::{
    app_state::AppState,
    config::store::{Author, ChangeError},
};
use anyhow::Context;
use ferrex_core::database::{
    repositories::security_settings::PostgresSecuritySettingsRepository,
    repository_ports::security_settings::{
        SecuritySettingsRepository, SecuritySettingsUpdate,
    },
};
use ferrex_model::playback::conversion::ConversionLimits;
use ferrex_settings::{Origin, Value, catalog, change::Change};
use sqlx::PgPool;
use tracing::{info, warn};

/// Takes over what was chosen in an earlier version, once for each database.
///
/// The rows stay where they are, so that the earlier version still finds
/// them if someone goes back to it.
pub async fn take_over(state: &AppState) -> anyhow::Result<()> {
    let pool = state.postgres().pool().clone();
    let done = sqlx::query_scalar!("SELECT moved_at FROM settings_moved")
        .fetch_optional(&pool)
        .await?;
    if done.is_some() {
        return Ok(());
    }
    let store = state.settings_store();
    let settings = store.settings();
    let mut changes = sign_in_rules(state, &pool).await?;
    changes.extend(conversion(state).await?);
    changes.extend(discovery(&pool).await?);
    // What the system declares or someone already set goes before it, and what
    // holds anyway need not be written down.
    changes.retain(|change| {
        catalog::find(&change.key).is_some_and(|one| {
            settings.origin(one) == Origin::Default
                && change.value.as_ref() != Some(&settings.value(one))
        })
    });

    let count = changes.len();
    let by = Author {
        id: None,
        name: "An earlier version".into(),
    };
    // One odd value must not keep the others from moving.
    let refused = match store.change(None, &changes, &by) {
        Ok(_) => Vec::new(),
        Err(ChangeError::Refused(refused)) => {
            changes.retain(|one| refused.iter().all(|no| no.key != one.key));
            store
                .change(None, &changes, &by)
                .context("the settings from the database cannot be stored")?;
            refused
        }
        Err(error) => {
            // Nothing is lost: the next start tries again.
            warn!(%error, "the settings stay in the database for now");
            return Ok(());
        }
    };
    for no in &refused {
        warn!(
            "`{}` from the database was left out: {}",
            no.key, no.message
        );
    }
    sqlx::query!("INSERT INTO settings_moved DEFAULT VALUES")
        .execute(&pool)
        .await?;
    if count > 0 {
        info!(
            settings = count - refused.len(),
            "moved out of the database"
        );
    }
    Ok(())
}

async fn sign_in_rules(
    state: &AppState,
    pool: &PgPool,
) -> anyhow::Result<Vec<Change>> {
    let any = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM auth_security_settings) AS "any!""#
    )
    .fetch_one(pool)
    .await?;
    if !any {
        return Ok(Vec::new());
    }
    let older = PostgresSecuritySettingsRepository::new(pool.clone());
    let rules = older.get_settings().await?;
    let rules = SecuritySettingsUpdate {
        admin_password_policy: rules.admin_password_policy,
        user_password_policy: rules.user_password_policy,
        pin_policy: rules.pin_policy,
        device_trust_policy: rules.device_trust_policy,
        updated_by: rules.updated_by,
    };
    Ok(sign_in::changes(&state.settings(), &rules))
}

async fn conversion(state: &AppState) -> anyhow::Result<Vec<Change>> {
    let limits = state.playbacks().earlier_limits().await?;
    Ok(if limits == ConversionLimits::default() {
        Vec::new()
    } else {
        super::conversion_changes(&limits)
    })
}

async fn discovery(pool: &PgPool) -> anyhow::Result<Vec<Change>> {
    let chosen = sqlx::query!(
        "SELECT model, provider FROM discovery_model_settings WHERE singleton"
    )
    .fetch_optional(pool)
    .await?;
    let texts = chosen.map_or([None, None], |row| [row.model, row.provider]);
    let keys = [&catalog::discovery::MODEL, &catalog::discovery::PROVIDER];
    Ok(keys
        .into_iter()
        .zip(texts)
        .filter_map(|(key, text)| {
            let value = Some(Value::Text(text?));
            Some(Change {
                key: key.name().into(),
                value,
            })
        })
        .collect())
}
