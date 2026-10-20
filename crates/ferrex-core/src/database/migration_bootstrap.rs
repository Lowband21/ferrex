//! Establish one stable SQLx ledger before ordinary migration validation.
//! Never infer applied versions from tables or manufacture history rows.
use sqlx::{
    Connection, PgConnection,
    migrate::{Migrate, MigrateError, Migrator},
};

struct Entry {
    version: i64,
    success: bool,
    checksum: Vec<u8>,
}

fn validate_prefix(
    rows: &[Entry],
    migrator: &Migrator,
) -> Result<(), MigrateError> {
    let expected: Vec<_> = migrator
        .iter()
        .filter(|m| !m.migration_type.is_down_migration())
        .collect();
    for (index, row) in rows.iter().enumerate() {
        if !row.success {
            return Err(MigrateError::Dirty(row.version));
        }
        let Some(migration) =
            expected.iter().find(|m| m.version == row.version)
        else {
            return Err(MigrateError::VersionMissing(row.version));
        };
        if migration.checksum.as_ref() != row.checksum.as_slice() {
            return Err(MigrateError::VersionMismatch(row.version));
        }
        if expected.get(index).map(|m| m.version) != Some(row.version) {
            return Err(refuse("migration_ledger_not_an_applied_prefix"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dirty_conflicting_unknown_and_nonprefix_histories() {
        let first = crate::MIGRATOR.iter().next().unwrap();
        let valid = || Entry {
            version: first.version,
            success: true,
            checksum: first.checksum.to_vec(),
        };
        assert!(validate_prefix(&[valid()], &crate::MIGRATOR).is_ok());
        let mut dirty = valid();
        dirty.success = false;
        assert!(matches!(
            validate_prefix(&[dirty], &crate::MIGRATOR),
            Err(MigrateError::Dirty(_))
        ));
        let mut conflict = valid();
        conflict.checksum = vec![0; 48];
        assert!(matches!(
            validate_prefix(&[conflict], &crate::MIGRATOR),
            Err(MigrateError::VersionMismatch(_))
        ));
        let mut unknown = valid();
        unknown.version = i64::MAX;
        assert!(matches!(
            validate_prefix(&[unknown], &crate::MIGRATOR),
            Err(MigrateError::VersionMissing(_))
        ));
        let second = crate::MIGRATOR.iter().nth(1).unwrap();
        assert!(
            validate_prefix(
                &[Entry {
                    version: second.version,
                    success: true,
                    checksum: second.checksum.to_vec()
                }],
                &crate::MIGRATOR
            )
            .is_err()
        );
    }
}

fn refuse(message: &str) -> MigrateError {
    MigrateError::Execute(sqlx::Error::Protocol(message.into()))
}

/// The caller owns a detached connection which is discarded on every return.
/// Keep the SQLx session lock through bootstrap and its normal runner. Its
/// reentrant runner lock is released normally; socket disposal releases ours.
/// Lock acquisition, validation and atomic rehome share one 30-second window.
pub(super) async fn prepare(
    connection: &mut PgConnection,
    migrator: &Migrator,
) -> Result<(), MigrateError> {
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        prepare_locked(connection, migrator),
    )
    .await
    .map_err(|_| refuse("migration_ledger_bootstrap_timeout"))?
}

async fn prepare_locked(
    connection: &mut PgConnection,
    migrator: &Migrator,
) -> Result<(), MigrateError> {
    connection.lock().await?;
    let mut tx = connection.begin().await?;
    let locations = sqlx::query!(
        r#"SELECT to_regclass('ferrex._sqlx_migrations') IS NOT NULL AS "canonical!",
                  to_regclass('public._sqlx_migrations') IS NOT NULL AS "legacy!",
                  to_regclass('ferrex_migration_recovery._sqlx_migrations') IS NOT NULL AS "archive!""#,
    ).fetch_one(&mut *tx).await?;
    // Stable order and full table locks keep the validated rows fixed through
    // the atomic rehome, including writers outside SQLx's advisory protocol.
    if locations.canonical {
        sqlx::query!(
            "LOCK TABLE ferrex._sqlx_migrations IN ACCESS EXCLUSIVE MODE"
        )
        .execute(&mut *tx)
        .await?;
    }
    if locations.legacy {
        sqlx::query!(
            "LOCK TABLE public._sqlx_migrations IN ACCESS EXCLUSIVE MODE"
        )
        .execute(&mut *tx)
        .await?;
    }
    let canonical = if locations.canonical {
        sqlx::query!("SELECT version, success, checksum FROM ferrex._sqlx_migrations ORDER BY version")
            .fetch_all(&mut *tx).await?.into_iter().map(|row| Entry {
                version: row.version, success: row.success, checksum: row.checksum,
            }).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let legacy = if locations.legacy {
        sqlx::query!("SELECT version, success, checksum FROM public._sqlx_migrations ORDER BY version")
            .fetch_all(&mut *tx).await?.into_iter().map(|row| Entry {
                version: row.version, success: row.success, checksum: row.checksum,
            }).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    validate_prefix(&canonical, migrator)?;
    validate_prefix(&legacy, migrator)?;
    let rehome = legacy.len() > canonical.len();
    if rehome {
        let complete = migrator
            .iter()
            .filter(|m| !m.migration_type.is_down_migration())
            .count();
        if legacy.len() != complete {
            return Err(refuse(
                "migration_ledger_public_authority_incomplete_requires_review",
            ));
        }
        if locations.archive {
            return Err(refuse(
                "migration_ledger_recovery_archive_already_exists",
            ));
        }
    }
    // Must precede SQLx's unqualified CREATE TABLE IF NOT EXISTS: otherwise a
    // bare first boot uses public and an ordinary restart creates a shadow.
    sqlx::query!("CREATE SCHEMA IF NOT EXISTS ferrex")
        .execute(&mut *tx)
        .await?;
    if rehome {
        if locations.canonical {
            sqlx::query!(
                "CREATE SCHEMA IF NOT EXISTS ferrex_migration_recovery"
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!("ALTER TABLE ferrex._sqlx_migrations SET SCHEMA ferrex_migration_recovery")
                .execute(&mut *tx).await?;
        }
        // Move the complete proven authority itself, preserving its OID,
        // installed_on/execution_time/checksums and all rows. Preserve the
        // shadow in a separate namespace, including its index names.
        sqlx::query!("ALTER TABLE public._sqlx_migrations SET SCHEMA ferrex")
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    if rehome {
        tracing::warn!(
            recovered_versions = legacy.len(),
            archived_shadow_versions = canonical.len(),
            "Recovered coherent public SQLx authority into ferrex; original shadow retained in ferrex_migration_recovery"
        );
    }
    sqlx::query!("SET search_path = ferrex, public")
        .execute(&mut *connection)
        .await?;
    Ok(())
}
