//! Which title had which id.
//!
//! Places in films, collections and channels name titles by id. The ids of a
//! library that is started over or deleted stay here for a while, so that a
//! title that a scan finds again is still the same one for everybody.

pub use super::retitled::follow_filed_episode;
use crate::{
    database::repository_ports::media_references::CatalogKey, error::Result,
    types::LibraryId,
};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// The id that a title or file has, the one that it had, or a new one.
pub async fn id_for(pool: &PgPool, key: CatalogKey<'_>) -> Result<Uuid> {
    let stored =
        match key {
            CatalogKey::Movie { library, tmdb_id } => {
                sqlx::query_scalar!(
                    "SELECT id FROM movie_references
                 WHERE library_id = $1 AND tmdb_id = $2",
                    library.to_uuid(),
                    tmdb_id as i64,
                )
                .fetch_optional(pool)
                .await?
            }
            CatalogKey::Series { library, tmdb_id } => sqlx::query_scalar!(
                "SELECT id FROM series WHERE library_id = $1 AND tmdb_id = $2",
                library.to_uuid(),
                tmdb_id as i64,
            )
            .fetch_optional(pool)
            .await?,
            CatalogKey::Season { series, number } => {
                sqlx::query_scalar!(
                    "SELECT id FROM season_references
                 WHERE series_id = $1 AND season_number = $2",
                    series.to_uuid(),
                    number as i16,
                )
                .fetch_optional(pool)
                .await?
            }
            CatalogKey::Episode {
                series,
                season,
                number,
            } => {
                sqlx::query_scalar!(
                    "SELECT id FROM episode_references
                 WHERE series_id = $1 AND season_number = $2
                   AND episode_number = $3",
                    series.to_uuid(),
                    season as i16,
                    number as i16,
                )
                .fetch_optional(pool)
                .await?
            }
            CatalogKey::File(path) => {
                sqlx::query_scalar!(
                    "SELECT id FROM media_files WHERE file_path = $1",
                    path,
                )
                .fetch_optional(pool)
                .await?
            }
        };
    if let Some(id) = stored {
        return Ok(id);
    }
    let had = known(pool, key.kind(), &key.storage_key()).await?;
    Ok(had.unwrap_or_else(Uuid::now_v7))
}

/// The id that a library had, if one with the same folders was deleted.
pub async fn library_id(
    pool: &PgPool,
    library_type: &str,
    name: &str,
    folders: &[String],
) -> Result<Option<LibraryId>> {
    let key = library_key(library_type, name, folders);
    let id = known(pool, "library", &key).await?;
    Ok(id.map(LibraryId))
}

/// An id that is in use belongs to something else by now, such as a file that
/// was moved or a film that turned out to be another one.
async fn known(pool: &PgPool, kind: &str, key: &str) -> Result<Option<Uuid>> {
    let id = sqlx::query_scalar!(
        "SELECT k.id AS \"id!\" FROM known_titles k
         WHERE k.kind = $1 AND k.key = $2
           AND NOT EXISTS (SELECT 1 FROM libraries l WHERE l.id = k.id)
           AND NOT EXISTS (SELECT 1 FROM media_files f WHERE f.id = k.id)
           AND NOT EXISTS (
               SELECT 1 FROM content_media_libraries t WHERE t.id = k.id
           )",
        kind,
        key,
    )
    .fetch_optional(pool)
    .await?;
    Ok(id)
}

/// The order of its folders makes no other library. All of them together can
/// be too long for an index. One without a folder is known by its name.
fn library_key(library_type: &str, name: &str, folders: &[String]) -> String {
    let mut folders = folders.to_vec();
    folders.sort_unstable();
    if folders.is_empty() {
        // The path of a folder begins in another way.
        folders.push(format!("name:{}", name.trim().to_lowercase()));
    }
    let folders = Sha256::digest(folders.join("\n"));
    format!("{library_type}:{}", hex::encode(folders))
}

/// Forgets everything that scans found in a library, so that the next one
/// starts from nothing. `false` if there is no such library.
///
/// The library itself stays, and so does what people made with it: who may see
/// it, and the collections that belong to it.
pub async fn start_over(
    connection: &mut PgConnection,
    library: LibraryId,
) -> Result<bool> {
    if hold(connection, library).await?.is_none() {
        return Ok(false);
    }
    remember(connection, library).await?;
    let library = library.to_uuid();
    // What sources have comes back as well, and not only once they change it.
    sqlx::query!(
        "UPDATE origin_offers SET episodes_at = NULL WHERE id IN (
             SELECT offer.series_id FROM media_files file
             JOIN origin_offers offer ON offer.id = file.offer_id
             WHERE file.library_id = $1)",
        library,
    )
    .execute(&mut *connection)
    .await?;
    // Whatever was answered about the old titles has to be asked for again,
    // as after the deletion of a library.
    sqlx::query!(
        "UPDATE content_access_server SET corpus_revision = corpus_revision + 1"
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "WITH runs AS (DELETE FROM library_scan_runs WHERE library_id = $1),
              jobs AS (DELETE FROM orchestrator_jobs WHERE library_id = $1),
              states AS (DELETE FROM scan_state WHERE library_id = $1),
              shows AS (DELETE FROM series_scan_state WHERE library_id = $1),
              cursors AS (DELETE FROM scan_cursors WHERE library_id = $1),
              folders AS (DELETE FROM folder_inventory WHERE library_id = $1),
              problems AS (DELETE FROM media_problems WHERE library_id = $1),
              decisions AS (DELETE FROM match_decisions WHERE library_id = $1),
              events AS (DELETE FROM file_watch_events WHERE library_id = $1),
              readers AS (
                  DELETE FROM file_watch_consumer_offsets WHERE library_id = $1
              ),
              orders AS (
                  DELETE FROM library_sorted_indices WHERE library_id = $1
              ),
              batches AS (
                  DELETE FROM movie_reference_batches b WHERE b.library_id = $1
                    AND NOT EXISTS (
                        SELECT FROM movie_references r JOIN ferrex.broadcast_assets a ON a.file_id=r.file_id
                        WHERE r.library_id=b.library_id AND r.batch_id=b.batch_id
                    )
              ),
              next_batch AS (
                  DELETE FROM movie_reference_batch_cursor b WHERE b.library_id = $1
                    AND NOT EXISTS (
                        SELECT FROM movie_references r JOIN ferrex.broadcast_assets a ON a.file_id=r.file_id
                        WHERE r.library_id=b.library_id
                    )
              ),
              contexts AS (
                  DELETE FROM intelligence_media_context WHERE library_id = $1
              ),
              documents AS (
                  DELETE FROM intelligence_search_documents
                  WHERE library_id = $1
              )
         UPDATE libraries SET last_scan = NULL WHERE id = $1",
        library,
    )
    .execute(&mut *connection)
    .await?;
    // The recorder owns files outside the scanned roots. A rescan cannot
    // reconstruct those editions, their progress or their batch addresses.
    sqlx::query!(
        "DELETE FROM movie_references r WHERE r.library_id = $1
           AND NOT EXISTS (SELECT FROM ferrex.broadcast_assets a WHERE a.file_id=r.file_id)",
        library
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!("DELETE FROM series s WHERE s.library_id = $1
           AND NOT EXISTS (
               SELECT FROM episode_references e JOIN ferrex.broadcast_assets a ON a.file_id=e.file_id
               WHERE e.series_id=s.id
           )", library)
        .execute(&mut *connection)
        .await?;
    sqlx::query!("DELETE FROM media_files f WHERE f.library_id = $1
           AND NOT EXISTS (SELECT FROM ferrex.broadcast_assets a WHERE a.file_id=f.id)", library)
        .execute(connection)
        .await?;
    Ok(true)
}

/// Writes down the ids in a library before it is deleted, and its own.
pub async fn remember_library(
    connection: &mut PgConnection,
    library: LibraryId,
) -> Result<()> {
    let Some((library_type, name, folders)) = hold(connection, library).await?
    else {
        return Ok(());
    };
    remember(connection, library).await?;
    sqlx::query!(
        "INSERT INTO known_titles (kind, key, id) VALUES ('library', $1, $2)
         ON CONFLICT (kind, key) DO UPDATE
         SET id = EXCLUDED.id, since = EXCLUDED.since",
        library_key(&library_type, &name, &folders),
        library.to_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Lets nobody add to a library until the transaction ends. Returns its type,
/// its name and its folders.
async fn hold(
    connection: &mut PgConnection,
    library: LibraryId,
) -> Result<Option<(String, String, Vec<String>)>> {
    // Everybody who writes to the catalog takes the locks in this order.
    sqlx::query!("SELECT singleton FROM content_access_server FOR UPDATE")
        .fetch_one(&mut *connection)
        .await?;
    sqlx::query!("SELECT singleton FROM catalog_index_state FOR UPDATE")
        .fetch_one(&mut *connection)
        .await?;
    let row = sqlx::query!(
        "SELECT library_type, name, paths FROM libraries
         WHERE id = $1 FOR UPDATE",
        library.to_uuid(),
    )
    .fetch_optional(connection)
    .await?;
    Ok(row.map(|row| (row.library_type, row.name, row.paths)))
}

/// The keys are those of [`CatalogKey::storage_key`].
async fn remember(
    connection: &mut PgConnection,
    library: LibraryId,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO known_titles (kind, key, id)
         SELECT 'movie', concat(library_id, ':', tmdb_id), id
         FROM movie_references WHERE library_id = $1 AND tmdb_id IS NOT NULL
         UNION ALL
         SELECT 'series', concat(library_id, ':', tmdb_id), id
         FROM series WHERE library_id = $1 AND tmdb_id IS NOT NULL
         UNION ALL
         SELECT 'season', concat(n.series_id, ':', n.season_number), n.id
         FROM season_references n JOIN series s ON s.id = n.series_id
         WHERE s.library_id = $1
         UNION ALL
         SELECT 'episode',
                concat(e.series_id, ':', e.season_number, ':', e.episode_number),
                e.id
         FROM episode_references e JOIN series s ON s.id = e.series_id
         WHERE s.library_id = $1
         UNION ALL
         SELECT 'file', file_path, id FROM media_files WHERE library_id = $1
         ON CONFLICT (kind, key) DO UPDATE
         SET id = EXCLUDED.id, since = EXCLUDED.since",
        library.to_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(())
}
