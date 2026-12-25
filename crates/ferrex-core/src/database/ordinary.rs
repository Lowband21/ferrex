//! What an ordinary PostgreSQL has to offer, and how little it takes.

use crate::error::{MediaError, Result};
use sqlx::{PgPool, migrate::Migrator};

/// The oldest version that every migration runs on.
const OLDEST: i32 = 15;
/// What the migrations create. All of it belongs to PostgreSQL itself, but
/// some systems install its contrib modules only when asked.
const EXTENSIONS: [&str; 4] = ["btree_gist", "citext", "pg_trgm", "pgcrypto"];

/// Few servers have this one, and only their administrators may create it.
const RARE: &str =
    "CREATE EXTENSION IF NOT EXISTS pg_uuidv7 WITH SCHEMA public;";
const INSTEAD: &str = include_str!("uuid_generate_v7.sql");

/// Defines the one function of `pg_uuidv7` that the migrations need, instead
/// of asking for the extension. The files are frozen, and the ledger still
/// gets their checksums, so the history of a database stays the same.
pub(crate) fn without_extension(mut migrator: Migrator) -> Migrator {
    for migration in migrator.migrations.to_mut() {
        if migration.sql.contains(RARE) {
            migration.sql = migration.sql.replace(RARE, INSTEAD).into();
        }
    }
    migrator
}

/// Says what to change if Ferrex cannot use this database. The migrations
/// would only say which of their statements failed.
pub(super) async fn check(pool: &PgPool) -> Result<()> {
    let about = sqlx::query!(
        r#"SELECT current_setting('server_version') AS "version!",
                  current_setting('server_version_num')::int AS "number!",
                  current_user::text AS "role!",
                  current_database()::text AS "database!",
                  has_database_privilege(current_database(), 'CREATE')
                      AS "may_extend!",
                  coalesce(has_schema_privilege(
                      coalesce(
                          to_regnamespace('ferrex'),
                          to_regnamespace('public')
                      )::oid,
                      'CREATE'
                  ), false) AS "may_create!",
                  (SELECT pg_get_userbyid(nspowner)::text FROM pg_namespace
                   WHERE nspname = 'ferrex') AS "creator?""#
    )
    .fetch_one(pool)
    .await?;
    if about.number / 10_000 < OLDEST {
        return Err(MediaError::UnfitDatabase(format!(
            "Ferrex needs PostgreSQL {OLDEST} or newer, and this is {}.",
            about.version
        )));
    }

    let wanted = EXTENSIONS.map(String::from);
    let lacking = sqlx::query!(
        r#"SELECT wanted AS "name!",
                  EXISTS (SELECT 1 FROM pg_available_extensions
                          WHERE name = wanted) AS "available!"
           FROM unnest($1::text[]) AS wanted
           WHERE NOT EXISTS (SELECT 1 FROM pg_extension
                             WHERE extname = wanted)
           ORDER BY wanted"#,
        &wanted[..]
    )
    .fetch_all(pool)
    .await?;
    let unavailable: Vec<_> = lacking
        .iter()
        .filter(|extension| !extension.available)
        .map(|extension| extension.name.as_str())
        .collect();
    if !unavailable.is_empty() {
        return Err(MediaError::UnfitDatabase(format!(
            "This PostgreSQL comes without {}. Install its contrib modules, \
             which many systems call postgresql-contrib.",
            unavailable.join(", ")
        )));
    }

    if about.may_create && (lacking.is_empty() || about.may_extend) {
        return Ok(());
    }
    let (role, database) = (about.role, about.database);
    Err(MediaError::UnfitDatabase(match about.creator {
        Some(creator) if creator != role => format!(
            "The role {role} may not change what {creator} created in the \
             database {database}. Name {creator} in DATABASE_URL instead."
        ),
        _ => format!(
            "The role {role} may not create what Ferrex needs in the database \
             {database}. Make it the owner, as an administrator of \
             PostgreSQL: ALTER DATABASE \"{database}\" OWNER TO \"{role}\";"
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_migration_asks_for_what_few_servers_have() {
        let files = sqlx::migrate!("./migrations");
        let mut changed = Vec::new();
        for (file, ours) in files.iter().zip(crate::MIGRATOR.iter()) {
            assert_eq!(file.version, ours.version);
            assert_eq!(file.checksum, ours.checksum);
            for line in ours.sql.to_lowercase().lines() {
                let asks = line.split_once("create extension");
                assert!(
                    asks.is_none_or(|(_, name)| {
                        EXTENSIONS.iter().any(|known| name.contains(known))
                    }),
                    "migration {}: {line}",
                    ours.version
                );
            }
            if file.sql != ours.sql {
                changed.push(ours.version);
            }
        }
        assert_eq!(changed, [1, 2]);
    }
}
