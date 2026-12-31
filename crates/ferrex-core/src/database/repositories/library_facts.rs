//! What libraries hold and how their scans went, for whoever looks after the
//! server. A reader only learns of libraries that they may see.

use crate::{domain::scan::orchestration::ProblemCode, error::Result};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// How much is in a library.
#[derive(Debug, Clone)]
pub struct Holding {
    pub library: Uuid,
    /// Managed by Live TV, including when the recording disk is offline.
    pub recordings: bool,
    /// Films or series.
    pub titles: i64,
    pub episodes: i64,
    /// Files and folders that no scan could use.
    pub problems: i64,
}

/// How large the files are that a library has from one of its folders.
#[derive(Debug, Clone)]
pub struct FolderSize {
    pub library: Uuid,
    pub path: String,
    pub bytes: i64,
}

/// Somebody who sees a library.
#[derive(Debug, Clone)]
pub struct Viewer {
    pub library: Uuid,
    pub id: Uuid,
    pub name: String,
}

/// A scan that is over.
#[derive(Debug, Clone)]
pub struct EndedScan {
    pub library: Uuid,
    pub status: String,
    pub mode: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub folders: i64,
    pub unchanged: Option<i64>,
    pub problems: i64,
    pub error: Option<String>,
    pub repeats: i32,
}

/// A scan that took place in some time, or still goes on.
#[derive(Debug, Clone)]
pub struct ScanSince {
    pub library: String,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub repeats: i32,
}

/// Work that the server could not finish, and nobody else is to blame for.
#[derive(Debug, Clone)]
pub struct Crash {
    /// How many files or folders it happened to.
    pub count: i64,
    /// Where the latest of them is.
    pub library: Uuid,
    pub path: String,
    /// What happened there, in a sentence for people.
    pub message: String,
}

/// What is in each library.
pub async fn holdings(pool: &PgPool, reader: Uuid) -> Result<Vec<Holding>> {
    let holdings = sqlx::query_as!(
        Holding,
        r#"
        SELECT l.id AS library,
               EXISTS (SELECT FROM ferrex.broadcast_roots b
                       WHERE b.library_id = l.id) AS "recordings!",
               (SELECT count(*) FROM movie_references m
                WHERE m.library_id = l.id)
               + (SELECT count(*) FROM series s
                  WHERE s.library_id = l.id)
               + (SELECT count(*) FROM ferrex.catalog_items i WHERE i.library_id=l.id
                  AND i.kind IN ('music.recording','film.movie','tv.series')) AS "titles!",
               (SELECT count(*) FROM episode_references e
                JOIN series s ON s.id = e.series_id
                WHERE s.library_id = l.id)
               + (SELECT count(*) FROM ferrex.catalog_items i WHERE i.library_id=l.id
                  AND i.kind='tv.episode') AS "episodes!",
               -- A title without its artwork is still a title.
               (SELECT count(*) FROM media_problems p
                WHERE p.library_id = l.id AND p.resolved_at IS NULL
                  AND p.kind <> 'artwork')
               + (SELECT count(*) FROM ferrex.catalog_assets a WHERE a.library_id=l.id
                  AND a.issue IS NOT NULL) AS "problems!"
        FROM libraries l
        WHERE ferrex.content_account_can_read_library($1, l.id)
        "#,
        reader
    )
    .fetch_all(pool)
    .await?;
    Ok(holdings)
}

/// How large the files from each folder are. It reads every file's row, so
/// nobody should ask for it again and again.
pub async fn sizes(pool: &PgPool) -> Result<Vec<FolderSize>> {
    let sizes = sqlx::query_as!(
        FolderSize,
        r#"
        SELECT l.id AS library, p.path AS "path!",
               (SELECT COALESCE(sum(f.file_size), 0)::bigint
                FROM media_files f
                WHERE f.library_id = l.id AND f.is_available
                  AND starts_with(f.file_path, rtrim(p.path, '/') || '/')
               ) + (SELECT COALESCE(sum(a.byte_len),0)::bigint
                   FROM ferrex.catalog_assets a WHERE a.library_id=l.id
                     AND a.available AND a.root_path=p.path) AS "bytes!"
        FROM libraries l
        CROSS JOIN LATERAL unnest(l.paths) AS p(path)
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(sizes)
}

/// Everybody who sees each library, by name.
pub async fn viewers(pool: &PgPool, reader: Uuid) -> Result<Vec<Viewer>> {
    let viewers = sqlx::query_as!(
        Viewer,
        r#"
        SELECT l.id AS library, u.id, u.display_name AS name
        FROM libraries l
        CROSS JOIN users u
        WHERE u.is_active
          AND ferrex.content_account_can_read_library($1, l.id)
          AND ferrex.content_account_can_read_library(u.id, l.id)
        ORDER BY lower(u.display_name), u.id
        "#,
        reader
    )
    .fetch_all(pool)
    .await?;
    Ok(viewers)
}

/// The last few scans of each library, the latest first.
pub async fn ended_scans(
    pool: &PgPool,
    reader: Uuid,
    each: i64,
) -> Result<Vec<EndedScan>> {
    let scans = sqlx::query_as!(
        EndedScan,
        r#"
        SELECT l.id AS library, r.status AS "status!", r.mode AS "mode!",
               r.started_at AS "started_at!", r.terminal_at AS "ended_at!",
               r.completed_items AS "folders!",
               r.known_unchanged_items AS unchanged,
               r.dead_lettered_items AS "problems!", r.last_error AS error,
               r.repeats AS "repeats!"
        FROM libraries l
        CROSS JOIN LATERAL (
            SELECT * FROM library_scan_runs one
            WHERE one.library_id = l.id AND one.terminal_at IS NOT NULL
            ORDER BY one.terminal_at DESC, one.scan_id DESC
            LIMIT $2
        ) r
        WHERE ferrex.content_account_can_read_library($1, l.id)
        ORDER BY r.terminal_at DESC, r.scan_id DESC
        "#,
        reader,
        each
    )
    .fetch_all(pool)
    .await?;
    let mut scans = scans;
    let local = sqlx::query_as!(
        EndedScan,
        r#"SELECT l.id AS library, w.result AS "status!",
                  CASE WHEN w.asked THEN 'manual' ELSE 'scheduled' END AS "mode!",
                  w.began AS "started_at!", w.finished AS "ended_at!",
                  w.folders AS "folders!", NULL::bigint AS "unchanged?",
                  w.problems AS "problems!", NULL::text AS "error?", 1::int AS "repeats!"
             FROM ferrex.libraries l CROSS JOIN LATERAL (
               SELECT * FROM ferrex.catalog_walks s WHERE s.library_id=l.id
               ORDER BY s.finished DESC, s.id LIMIT $2
             ) w
            WHERE ferrex.content_account_can_read_library($1, l.id)
            ORDER BY w.finished DESC, w.id"#,
        reader, each
    ).fetch_all(pool).await?;
    scans.extend(local);
    Ok(scans)
}

/// The scans since then, the latest first.
pub async fn scans_since(
    pool: &PgPool,
    reader: Uuid,
    since: DateTime<Utc>,
) -> Result<Vec<ScanSince>> {
    let scans = sqlx::query_as!(
        ScanSince,
        r#"
        SELECT l.name AS library, r.status AS "status!", r.started_at,
               r.terminal_at AS ended_at, r.repeats
        FROM library_scan_runs r
        JOIN libraries l ON l.id = r.library_id
        WHERE (r.terminal_at IS NULL OR r.terminal_at >= $2)
          AND ferrex.content_account_can_read_library($1, l.id)
        ORDER BY r.started_at DESC
        LIMIT 2000
        "#,
        reader,
        since
    )
    .fetch_all(pool)
    .await?;
    Ok(scans)
}

/// When the metadata provider last refused a scan because of the key.
pub async fn key_refused(pool: &PgPool) -> Result<Option<DateTime<Utc>>> {
    let refused = sqlx::query_scalar!(
        r#"
        SELECT max(last_seen)
        FROM media_problems
        WHERE resolved_at IS NULL AND code = $1
        "#,
        ProblemCode::ProviderKeyRefused.as_str()
    )
    .fetch_one(pool)
    .await?;
    Ok(refused)
}

/// The latest work that crashed and was not finished since.
pub async fn crashes(pool: &PgPool) -> Result<Option<Crash>> {
    let crash = sqlx::query_as!(
        Crash,
        r#"
        SELECT count(*) OVER () AS "count!", library_id AS library, path,
               message
        FROM media_problems
        WHERE resolved_at IS NULL AND kind = 'internal'
        ORDER BY last_seen DESC, id DESC
        LIMIT 1
        "#
    )
    .fetch_optional(pool)
    .await?;
    Ok(crash)
}
