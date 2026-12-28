//! The trailers among the files of the libraries. What makes a file one is
//! decided in `domain/scan/trailers.rs`, or by people.

use std::collections::{BTreeMap, HashSet};

use ferrex_model::{EpisodeID, MediaID, MovieID};
use futures::future::BoxFuture;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{
    match_verdicts,
    retitled::{film, remove_files, series},
    transaction_retry::{TransactionIsolation, retry_transaction},
};
use crate::{
    domain::{
        content_access::AuthorizedCorpus,
        scan::{
            orchestration::problem::FileStamp,
            trailers::{FoundTrailer, KnownTrailer, KnownTrailers},
        },
    },
    error::Result,
    types::LibraryId,
};

type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Clone, Debug)]
pub struct Trailers {
    pool: PgPool,
}

/// A trailer of a film or a series.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptTrailer {
    /// The file, by which it plays.
    pub id: Uuid,
    pub path: String,
    /// The folder that it was found in. That can be the one of a season.
    pub seen_in: String,
    pub is_of_series: bool,
    /// Unknown until somebody has looked into the file.
    pub seconds: Option<f64>,
}

impl Trailers {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The trailers of a film or a series that can be played now. Somebody who
    /// may not see its library finds none.
    pub async fn of(
        &self,
        corpus: &AuthorizedCorpus,
        title: Uuid,
    ) -> Result<Vec<KeptTrailer>> {
        let libraries = corpus.library_ids().iter().map(LibraryId::to_uuid);
        let libraries: Vec<_> = libraries.collect();
        Ok(sqlx::query_as!(
            KeptTrailer,
            r#"
            WITH here AS (
                SELECT file.library_id, film.tmdb_id, place.beside,
                       false AS is_series
                FROM ferrex.movie_references film
                JOIN ferrex.media_files file
                  ON file.media_id = film.id AND file.is_available
                CROSS JOIN LATERAL (
                    VALUES (regexp_replace(file.file_path, '/[^/]*$', '')),
                           (regexp_replace(file.file_path, '[.][^./]*$', ''))
                ) AS place(beside)
                WHERE film.id = $1
                UNION
                SELECT folder.library_id, NULL, folder.series_root_path, true
                FROM ferrex.series_scan_state folder
                WHERE folder.series_id = $1
            )
            SELECT DISTINCT file.id AS "id!", file.file_path AS "path!",
                   kept.seen_in AS "seen_in!",
                   here.is_series AS "is_of_series!",
                   (seen.facts->>'duration')::float8 AS seconds
            FROM here
            JOIN ferrex.trailers kept
              ON kept.library_id = here.library_id
             AND (
                 kept.beside = here.beside
                 OR kept.beside IS NULL AND kept.tmdb_id = here.tmdb_id
             )
            JOIN ferrex.media_files file
              ON file.id = kept.file_id AND file.is_available
             AND file.missing_since IS NULL
            LEFT JOIN ferrex.media_inspections seen
              ON seen.media_file_id = file.id
            WHERE here.library_id = ANY($2)
            ORDER BY 2
            "#,
            title,
            &libraries,
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// What is known about the files directly in a folder, whatever their names
    /// say.
    pub async fn known(
        &self,
        library: LibraryId,
        folder: &str,
    ) -> Result<KnownTrailers> {
        let library = library.to_uuid();
        let folder = folder.trim_end_matches('/');
        let kept = sqlx::query!(
            r#"
            SELECT file.file_path, file.file_size, file.fingerprint_mtime_ms,
                   kept.tmdb_id
            FROM ferrex.trailers kept
            JOIN ferrex.media_files file ON file.id = kept.file_id
            WHERE kept.library_id = $1 AND kept.seen_in = $2
              AND kept.tmdb_id IS NOT NULL
            "#,
            library,
            folder,
        )
        .fetch_all(&self.pool)
        .await?;
        let mut known = KnownTrailers::default();
        for row in kept {
            let trailer = KnownTrailer {
                size: Some(row.file_size.unsigned_abs()),
                modified: row.fingerprint_mtime_ms,
                film: row.tmdb_id.map(i64::unsigned_abs),
            };
            known.trailers.insert(row.file_path, trailer);
        }
        let said = match_verdicts::directly_in(&self.pool, library, folder);
        for said in said.await? {
            if said.is_trailer {
                let trailer = KnownTrailer {
                    film: said.film,
                    ..KnownTrailer::default()
                };
                known.trailers.insert(said.path, trailer);
            } else if said.film.is_some() {
                known.films.insert(said.path);
            }
        }
        Ok(known)
    }

    /// Keeps the trailers that the scan of a folder found, and forgets those
    /// that are gone. Returns the films and episodes that any of these files
    /// was until now.
    pub async fn keep(
        &self,
        library: LibraryId,
        folder: &str,
        found: &[FoundTrailer],
    ) -> Result<Vec<MediaID>> {
        let library = library.to_uuid();
        let folder = folder.trim_end_matches('/');
        if self.are_kept(library, folder, found).await? {
            return Ok(Vec::new());
        }
        self.change(|tx| {
            let (folder, found) = (folder.to_owned(), found.to_vec());
            Box::pin(async move {
                let were = add(tx, library, &folder, &found).await?;
                let paths: Vec<_> =
                    found.into_iter().map(|one| one.path).collect();
                sqlx::query!(
                    "DELETE FROM ferrex.media_files file
                     USING ferrex.trailers kept
                     WHERE kept.file_id = file.id AND kept.library_id = $1
                       AND kept.seen_in = $2 AND file.file_path <> ALL($3)",
                    library,
                    folder,
                    &paths,
                )
                .execute(&mut **tx)
                .await?;
                Ok(were)
            })
        })
        .await
    }

    /// Keeps files as trailers that this folder has beside others, until the
    /// next scan of it sorts all of them out. Returns the films that they were
    /// until now.
    pub async fn add(
        &self,
        library: LibraryId,
        folder: &str,
        found: &[FoundTrailer],
    ) -> Result<Vec<MediaID>> {
        let library = library.to_uuid();
        let folder = folder.trim_end_matches('/');
        self.change(|tx| {
            let (folder, found) = (folder.to_owned(), found.to_vec());
            Box::pin(async move {
                let were = add(tx, library, &folder, &found).await?;
                sqlx::query!(
                    "UPDATE ferrex.scan_cursors SET listing_hash = ''
                     WHERE library_id = $1
                       AND folder_path_norm IN ($2::text, $2::text || '/')",
                    library,
                    folder,
                )
                .execute(&mut **tx)
                .await?;
                Ok(were)
            })
        })
        .await
    }

    async fn change<T: Send>(
        &self,
        operation: impl for<'a> FnMut(
            &'a mut Tx<'static>,
        ) -> BoxFuture<'a, Result<T>>,
    ) -> Result<T> {
        let isolation = TransactionIsolation::ReadCommitted;
        retry_transaction(&self.pool, isolation, "keep_trailers", operation)
            .await
    }

    /// Whether everything that a scan found is known already, and nothing else.
    async fn are_kept(
        &self,
        library: Uuid,
        folder: &str,
        found: &[FoundTrailer],
    ) -> Result<bool> {
        let kept = sqlx::query!(
            r#"
            SELECT file.file_path, file.file_size, file.fingerprint_mtime_ms,
                   kept.beside, kept.tmdb_id
            FROM ferrex.trailers kept
            JOIN ferrex.media_files file ON file.id = kept.file_id
            WHERE kept.library_id = $1 AND kept.seen_in = $2
              AND file.is_available AND file.missing_since IS NULL
            "#,
            library,
            folder,
        )
        .fetch_all(&self.pool)
        .await?;
        let mut kept: Vec<_> = kept
            .into_iter()
            .map(|row| FoundTrailer {
                path: row.file_path,
                stamp: FileStamp {
                    size: row.file_size.unsigned_abs(),
                    modified: row.fingerprint_mtime_ms.unwrap_or(-1),
                },
                beside: row.beside,
                film: row.tmdb_id.map(i64::unsigned_abs),
            })
            .collect();
        let mut found = found.to_vec();
        for all in [&mut kept, &mut found] {
            all.sort_by(|one, other| one.path.cmp(&other.path));
        }
        Ok(kept == found)
    }
}

/// Files that another library has stay there.
async fn add(
    tx: &mut Tx<'_>,
    library: Uuid,
    folder: &str,
    found: &[FoundTrailer],
) -> Result<Vec<MediaID>> {
    let paths: Vec<_> = found.iter().map(|one| one.path.clone()).collect();
    let there = sqlx::query!(
        r#"
        SELECT file.id, file.library_id, file.media_id, file.file_path,
               file.media_type = 'episode' AS "is_episode!",
               kept.file_id IS NOT NULL AS "is_trailer!",
               file.library_id <> $1
                   AND ferrex.place_in(file.library_id, file.file_path)
                       <> file.file_path AS "stays!"
        FROM ferrex.media_files file
        LEFT JOIN ferrex.trailers kept ON kept.file_id = file.id
        WHERE file.file_path = ANY($2)
        "#,
        library,
        &paths,
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut were = HashSet::new();
    let mut leaving: BTreeMap<_, (Vec<_>, Vec<_>)> = BTreeMap::new();
    let mut stay = Vec::new();
    for file in there {
        if file.stays {
            stay.push(file.file_path);
        } else if !file.is_trailer {
            let (films, episodes) = leaving.entry(file.library_id).or_default();
            if file.is_episode {
                were.insert(MediaID::Episode(EpisodeID(file.media_id)));
                episodes.push(file.file_path);
            } else {
                were.insert(MediaID::Movie(MovieID(file.media_id)));
                films.push(file.file_path);
            }
        }
    }
    for (from, (films, episodes)) in &leaving {
        if !films.is_empty() {
            film::take_away(tx, *from, films).await?;
        }
        if !episodes.is_empty() {
            series::take_files_away(tx, *from, episodes).await?;
        }
    }
    // Nothing had some of them, as when a server stopped in between.
    let left = sqlx::query_scalar!(
        "SELECT file.id
         FROM ferrex.media_files file
         LEFT JOIN ferrex.trailers kept ON kept.file_id = file.id
         WHERE file.file_path = ANY($1) AND file.file_path <> ALL($2)
           AND kept.file_id IS NULL",
        &paths,
        &stay,
    )
    .fetch_all(&mut **tx)
    .await?;
    remove_files(tx, &left).await?;
    for one in found.iter().filter(|one| !stay.contains(&one.path)) {
        store(tx, library, folder, one).await?;
    }
    // Nobody has to say any more which film it is.
    sqlx::query!(
        "DELETE FROM ferrex.match_decisions
         WHERE id IN (
             SELECT ferrex.place_id($1, path) FROM unnest($2::text[]) AS path
         )",
        library,
        &paths,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        r#"
        WITH open AS (
            SELECT id
            FROM ferrex.media_problems
            WHERE library_id = $1 AND path = ANY($2) AND resolved_at IS NULL
            ORDER BY path, code
            FOR UPDATE
        )
        UPDATE ferrex.media_problems problem
        SET resolved_at = now()
        FROM open
        WHERE problem.id = open.id
        "#,
        library,
        &paths,
    )
    .execute(&mut **tx)
    .await?;
    Ok(were.into_iter().collect())
}

async fn store(
    tx: &mut Tx<'_>,
    library: Uuid,
    folder: &str,
    found: &FoundTrailer,
) -> Result<()> {
    let name = found.path.rsplit('/').next().unwrap_or_default();
    sqlx::query!(
        r#"
        WITH file AS (
            INSERT INTO ferrex.media_files (
                media_id, media_type, library_id, file_path, filename,
                file_size, fingerprint_size, fingerprint_mtime_ms
            )
            VALUES (uuidv7(), 'movie', $1, $2, $3, $4, $4, $5)
            ON CONFLICT (file_path) DO UPDATE
            SET library_id = EXCLUDED.library_id,
                file_size = EXCLUDED.file_size,
                fingerprint_size = EXCLUDED.fingerprint_size,
                fingerprint_mtime_ms = EXCLUDED.fingerprint_mtime_ms,
                is_available = true, tombstoned_at = NULL,
                tombstone_reason = NULL, missing_since = NULL,
                updated_at = now()
            RETURNING id
        )
        INSERT INTO ferrex.trailers (
            file_id, library_id, seen_in, beside, tmdb_id
        )
        SELECT id, $1, $6, $7, $8
        FROM file
        ON CONFLICT (file_id) DO UPDATE
        SET library_id = EXCLUDED.library_id, seen_in = EXCLUDED.seen_in,
            beside = EXCLUDED.beside, tmdb_id = EXCLUDED.tmdb_id
        "#,
        library,
        found.path,
        name,
        i64::try_from(found.stamp.size).unwrap_or(i64::MAX),
        found.stamp.modified,
        folder,
        found.beside,
        found.film.and_then(|film| i64::try_from(film).ok()),
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
