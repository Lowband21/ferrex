//! What this server lets other servers use.
//!
//! A share begins as an invitation that works once. Whoever uses it is known
//! by the key of their server from then on, and gets nothing until somebody
//! here agrees. Every question about a title goes through the view
//! `shared_files`, which only knows files of this server itself.

pub mod seen;

use crate::error::{MediaError, Result};
use chrono::{DateTime, Utc};
use ferrex_model::LibraryId;
use ferrex_sources::{
    edition::Cut,
    offer::{Claims, Offer, OfferKind, Release, Section, SectionOf},
};
use sqlx::{PgConnection, PgExecutor, PgPool};
use std::path::Path;
use uuid::Uuid;

/// How far a share is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Nobody has used its invitation yet.
    Invited,
    /// Another server has, and waits for somebody here to agree.
    Asked,
    /// It can be used.
    Active,
    /// It can be used again as soon as somebody here says so.
    Paused,
    /// It is over, or its last day is.
    Ended,
}

/// What the other side may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Streams at once.
    pub streams: i32,
    /// Different people.
    pub viewers: Option<i32>,
    /// The largest picture. A file whose picture nobody knows is left out.
    pub max_height: Option<i32>,
    pub ends_at: Option<DateTime<Utc>>,
}

/// A share as its owner sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub id: Uuid,
    pub name: String,
    /// What this server calls itself there.
    pub own_name: String,
    pub stage: Stage,
    pub invitation_ends: Option<DateTime<Utc>>,
    /// The key of the other server.
    pub caller: Option<String>,
    /// What it calls itself.
    pub caller_name: Option<String>,
    /// The digits that both owners compare.
    pub code: Option<String>,
    pub asked_at: Option<DateTime<Utc>>,
    pub agreed_at: Option<DateTime<Utc>>,
    pub limits: Limits,
    pub ended_at: Option<DateTime<Utc>>,
    pub ended_by_them: bool,
}

/// What is in a share.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Content {
    pub libraries: Vec<LibraryId>,
    pub collections: Vec<Uuid>,
    /// Films that are in it or not, whatever the two above say.
    pub films: Vec<(Uuid, bool)>,
    /// The same for series.
    pub series: Vec<(Uuid, bool)>,
}

macro_rules! shares {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"SELECT id, name, own_name, invitation_ends, caller, caller_name,
                      code, asked_at, agreed_at, paused, streams, viewers,
                      max_height, ends_at,
                      ended_at, ended_by_them,
                      (ended_at IS NOT NULL OR ends_at <= now()
                       OR (caller IS NULL AND invitation_ends <= now()))
                      IS TRUE AS "over!"
               FROM ferrex.shares "# + $tail
            $(, $arg)*
        )
    };
}

macro_rules! share {
    ($row:expr) => {{
        let row = $row;
        Share {
            id: row.id,
            name: row.name,
            own_name: row.own_name,
            stage: match (row.over, &row.caller, row.agreed_at, row.paused) {
                (true, ..) => Stage::Ended,
                (_, None, ..) => Stage::Invited,
                (_, _, None, _) => Stage::Asked,
                (_, _, _, true) => Stage::Paused,
                _ => Stage::Active,
            },
            invitation_ends: row.invitation_ends,
            caller: row.caller,
            caller_name: row.caller_name,
            code: row.code,
            asked_at: row.asked_at,
            agreed_at: row.agreed_at,
            limits: Limits {
                streams: row.streams,
                viewers: row.viewers,
                max_height: row.max_height,
                ends_at: row.ends_at,
            },
            ended_at: row.ended_at,
            ended_by_them: row.ended_by_them,
        }
    }};
}

/// Every share, the newest first. One that has ended is only worth a look for
/// a month.
pub async fn all(pool: &PgPool) -> Result<Vec<Share>> {
    let rows = shares!(
        "WHERE ended_at IS NULL OR ended_at > now() - interval '30 days'
         ORDER BY created_at DESC, id DESC"
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows.map(|row| share!(row)).collect())
}

/// One of them.
pub async fn find(
    store: impl PgExecutor<'_>,
    id: Uuid,
) -> Result<Option<Share>> {
    let row = shares!("WHERE id = $1", id).fetch_optional(store).await?;
    Ok(row.map(|row| share!(row)))
}

/// The share of the server that calls with this key.
pub async fn of_caller(pool: &PgPool, key: &str) -> Result<Option<Share>> {
    let row = shares!("WHERE caller = $1", key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|row| share!(row)))
}

/// Makes a share with an invitation. `invitation` is the hash of its secret.
pub async fn invite(
    connection: &mut PgConnection,
    (name, own_name): (&str, &str),
    invitation: &[u8],
    until: DateTime<Utc>,
    limits: &Limits,
    by: Option<Uuid>,
) -> Result<Uuid> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO ferrex.shares (
             name, invitation, invitation_ends, streams, viewers, max_height,
             ends_at, created_by, own_name
         ) VALUES (btrim($1), $2, $3, $4, $5, $6, $7, $8, btrim($9))
         RETURNING id",
        name,
        invitation,
        until,
        limits.streams,
        limits.viewers,
        limits.max_height,
        limits.ends_at,
        by,
        own_name,
    )
    .fetch_one(connection)
    .await?)
}

/// Changes the name and the limits of a share. What is no longer allowed
/// counts from the next request on.
pub async fn change(
    connection: &mut PgConnection,
    id: Uuid,
    name: &str,
    limits: &Limits,
) -> Result<bool> {
    let changed = sqlx::query!(
        "UPDATE ferrex.shares SET
             name = btrim($2), streams = $3, viewers = $4, max_height = $5,
             ends_at = $6
         WHERE id = $1 AND ended_at IS NULL",
        id,
        name,
        limits.streams,
        limits.viewers,
        limits.max_height,
        limits.ends_at,
    );
    Ok(changed.execute(connection).await?.rows_affected() > 0)
}

/// Puts this content in place of what a share has. A private library is
/// refused, because it is nobody's to share.
pub async fn fill(
    connection: &mut PgConnection,
    id: Uuid,
    content: &Content,
) -> Result<()> {
    sqlx::query!(
        "WITH titles AS (DELETE FROM ferrex.share_titles WHERE share_id = $1),
              kept AS (DELETE FROM ferrex.share_collections WHERE share_id = $1)
         DELETE FROM ferrex.share_libraries WHERE share_id = $1",
        id,
    )
    .execute(&mut *connection)
    .await?;
    let mut libraries: Vec<Uuid> =
        content.libraries.iter().map(|one| one.0).collect();
    libraries.sort_unstable();
    libraries.dedup();
    let added = sqlx::query!(
        "INSERT INTO ferrex.share_libraries (share_id, library_id)
         SELECT $1, id FROM ferrex.libraries
         WHERE id = ANY($2) AND private_owner_id IS NULL
           AND library_type IN ('movies', 'tvshows')",
        id,
        &libraries,
    );
    let added = added.execute(&mut *connection).await?.rows_affected();
    if added != libraries.len() as u64 {
        return Err(MediaError::InvalidMedia(
            "Only libraries of films and series that are not private can be \
             shared"
                .into(),
        ));
    }
    let mut collections = content.collections.clone();
    collections.sort_unstable();
    collections.dedup();
    let added = sqlx::query!(
        "INSERT INTO ferrex.share_collections (share_id, collection_id)
         SELECT $1, id FROM ferrex.open_collections WHERE id = ANY($2)",
        id,
        &collections,
    );
    let added = added.execute(&mut *connection).await?.rows_affected();
    if added != collections.len() as u64 {
        return Err(MediaError::InvalidMedia(
            "Only collections that somebody fills by hand and that others see \
             can be shared"
                .into(),
        ));
    }
    let parts = |all: &[(Uuid, bool)]| -> (Vec<Uuid>, Vec<bool>) {
        all.iter().copied().unzip()
    };
    let (films, film_in) = parts(&content.films);
    let (series, series_in) = parts(&content.series);
    sqlx::query!(
        "INSERT INTO ferrex.share_titles (share_id, film_id, shared)
         SELECT $1, one.id, one.shared
         FROM unnest($2::uuid[], $3::boolean[]) AS one(id, shared)
         JOIN ferrex.movie_references film ON film.id = one.id
         ON CONFLICT (share_id, film_id) DO UPDATE SET shared = EXCLUDED.shared",
        id,
        &films,
        &film_in,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO ferrex.share_titles (share_id, series_id, shared)
         SELECT $1, one.id, one.shared
         FROM unnest($2::uuid[], $3::boolean[]) AS one(id, shared)
         JOIN ferrex.series show ON show.id = one.id
         ON CONFLICT (share_id, series_id)
         DO UPDATE SET shared = EXCLUDED.shared",
        id,
        &series,
        &series_in,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// What is in a share. A library or a collection that somebody has made private
/// since is not in it any more, and [`fill`] would refuse it.
pub async fn content(pool: &PgPool, id: Uuid) -> Result<Content> {
    let libraries = sqlx::query_scalar!(
        "SELECT part.library_id FROM ferrex.share_libraries part
         JOIN ferrex.libraries library ON library.id = part.library_id
         WHERE part.share_id = $1 AND library.private_owner_id IS NULL
         ORDER BY part.library_id",
        id,
    );
    let collections = sqlx::query_scalar!(
        "SELECT part.collection_id FROM ferrex.share_collections part
         JOIN ferrex.open_collections kept ON kept.id = part.collection_id
         WHERE part.share_id = $1 ORDER BY part.collection_id",
        id,
    );
    let titles = sqlx::query!(
        "SELECT film_id, series_id, shared FROM ferrex.share_titles
         WHERE share_id = $1 ORDER BY film_id, series_id",
        id,
    );
    let titles = titles.fetch_all(pool).await?;
    let films = titles
        .iter()
        .filter_map(|one| Some((one.film_id?, one.shared)));
    let series = titles
        .iter()
        .filter_map(|one| Some((one.series_id?, one.shared)));
    Ok(Content {
        libraries: libraries
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(LibraryId)
            .collect(),
        collections: collections.fetch_all(pool).await?,
        films: films.collect(),
        series: series.collect(),
    })
}

/// What two servers need for the digits that their owners compare.
#[derive(Debug, Clone, Copy)]
pub struct Halves<'a> {
    /// What the other server has bound itself to.
    pub seal: &'a str,
    /// The half of this one.
    pub own: &'a str,
}

/// Another server uses an invitation. It works once, and only for a server
/// that has no other share here, unless the last day of that one is over.
/// `None` if there is no such invitation.
pub async fn ask(
    pool: &PgPool,
    invitation: &[u8],
    caller: &str,
    name: &str,
    halves: Halves<'_>,
) -> Result<Option<Share>> {
    let name: String = name.trim().chars().take(80).collect();
    let mut both = pool.begin().await?;
    // Nobody ends a share by hand that is over already, so its key would be
    // taken for good.
    sqlx::query!(
        "UPDATE ferrex.shares SET
             ended_at = ends_at, caller = NULL, caller_seal = NULL,
             half = NULL, code = NULL
         WHERE caller = $2 AND ended_at IS NULL AND ends_at <= now()
           AND EXISTS (SELECT FROM ferrex.shares new
                       WHERE new.invitation = $1
                         AND new.invitation_ends > now()
                         AND new.ended_at IS NULL)",
        invitation,
        caller,
    )
    .execute(&mut *both)
    .await?;
    let id = sqlx::query_scalar!(
        "UPDATE ferrex.shares SET
             invitation = NULL, invitation_ends = NULL, caller = $2,
             caller_name = nullif($3, ''), asked_at = now(),
             caller_seal = $4, half = $5, tries = 1
         WHERE invitation = $1 AND invitation_ends > now()
           AND ended_at IS NULL
         RETURNING id",
        invitation,
        caller,
        name,
        halves.seal,
        halves.own,
    );
    let id = id.fetch_optional(&mut *both).await.map_err(|error| {
        let database = error.as_database_error();
        let taken = Some("shares_caller_key");
        if database.is_some_and(|one| one.constraint() == taken) {
            MediaError::Conflict("This server has a share here already".into())
        } else {
            error.into()
        }
    })?;
    both.commit().await?;
    match id {
        Some(id) => find(pool, id).await,
        None => Ok(None),
    }
}

/// The same server asks once more, because it has not heard the answer. That
/// makes new digits. `false` if it has asked too often, or was let in.
pub async fn ask_again(
    pool: &PgPool,
    id: Uuid,
    halves: Halves<'_>,
) -> Result<bool> {
    let asked = sqlx::query!(
        "UPDATE ferrex.shares SET
             caller_seal = $2, half = $3, code = NULL, tries = tries + 1
         WHERE id = $1 AND caller IS NOT NULL AND agreed_at IS NULL
           AND ended_at IS NULL AND tries < 5",
        id,
        halves.seal,
        halves.own,
    );
    Ok(asked.execute(pool).await?.rows_affected() > 0)
}

/// What the other server has bound itself to, and this one's half, until both
/// know the digits.
pub async fn halves(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<(String, String)>> {
    let row = sqlx::query!(
        "SELECT caller_seal, half FROM ferrex.shares
         WHERE id = $1 AND agreed_at IS NULL AND ended_at IS NULL",
        id,
    );
    let row = row.fetch_optional(pool).await?;
    Ok(row.and_then(|row| row.caller_seal.zip(row.half)))
}

/// Keeps the digits that came of this. `false` if something else is true now.
pub async fn compare(
    pool: &PgPool,
    id: Uuid,
    seal: &str,
    code: &str,
) -> Result<bool> {
    let kept = sqlx::query!(
        "UPDATE ferrex.shares SET code = $3, caller_seal = NULL, half = NULL
         WHERE id = $1 AND caller_seal = $2 AND agreed_at IS NULL
           AND ended_at IS NULL",
        id,
        seal,
        code,
    );
    Ok(kept.execute(pool).await?.rows_affected() > 0)
}

/// Lets a server in that has asked, once there are digits to compare.
pub async fn agree(
    connection: &mut PgConnection,
    id: Uuid,
    by: Option<Uuid>,
) -> Result<bool> {
    let agreed = sqlx::query!(
        "UPDATE ferrex.shares SET agreed_at = now(), agreed_by = $2
         WHERE id = $1 AND caller IS NOT NULL AND code IS NOT NULL
           AND agreed_at IS NULL AND ended_at IS NULL",
        id,
        by,
    );
    Ok(agreed.execute(connection).await?.rows_affected() > 0)
}

/// Stops a share for a while, or lets it go on.
pub async fn pause(
    connection: &mut PgConnection,
    id: Uuid,
    paused: bool,
) -> Result<bool> {
    let changed = sqlx::query!(
        "UPDATE ferrex.shares SET paused = $2
         WHERE id = $1 AND ended_at IS NULL AND paused <> $2",
        id,
        paused,
    );
    Ok(changed.execute(connection).await?.rows_affected() > 0)
}

/// Ends a share for good. The key of the other server opens nothing from here
/// on, and neither does an invitation that nobody has used. The name comes
/// back, for the record of the change.
pub async fn end(
    connection: &mut PgConnection,
    id: Uuid,
    by_them: bool,
) -> Result<Option<String>> {
    let name = sqlx::query_scalar!(
        "UPDATE ferrex.shares SET
             ended_at = now(), ended_by_them = $2, caller = NULL,
             caller_seal = NULL, half = NULL, code = NULL,
             invitation = NULL, invitation_ends = NULL
         WHERE id = $1 AND ended_at IS NULL RETURNING name",
        id,
        by_them,
    );
    Ok(name.fetch_optional(connection).await?)
}

/// A collection that can be shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub id: Uuid,
    pub title: String,
    /// Films and series in it, wherever they come from.
    pub titles: i64,
}

/// Every collection that can be shared, by its name.
pub async fn collections(pool: &PgPool) -> Result<Vec<Collection>> {
    Ok(sqlx::query_as!(
        Collection,
        r#"
        SELECT kept.id AS "id!", kept.title AS "title!",
               count(member.id) AS "titles!"
        FROM ferrex.open_collections kept
        LEFT JOIN ferrex.collection_manual_memberships member
          ON member.collection_id = kept.id
         AND member.media_type IN ('movie', 'series')
        GROUP BY kept.id, kept.title ORDER BY lower(kept.title), kept.id
        "#,
    )
    .fetch_all(pool)
    .await?)
}

/// What the other server calls the titles that are shared one by one.
const SINGLE: &str = "Single titles";

/// The libraries and collections of a share, as the other server can choose
/// from them. A collection can hold films and series. A library that is not
/// shared as a whole is not named, because nobody has shared its name.
pub async fn sections(pool: &PgPool, share: Uuid) -> Result<Vec<Section>> {
    let rows = sqlx::query!(
        r#"
        SELECT library.id AS "id!", library.name AS "name!",
               library.library_type = 'tvshows' AS "is_series!"
        FROM ferrex.libraries library
        WHERE EXISTS (
            SELECT FROM ferrex.shared_files file
            JOIN ferrex.own_files own ON own.id = file.file_id
            WHERE file.share_id = $1 AND own.library_id = library.id)
          AND EXISTS (
            SELECT FROM ferrex.share_libraries part
            WHERE part.share_id = $1 AND part.library_id = library.id)
        UNION
        SELECT part.id, part.title, file.kind = 'episode'
        FROM ferrex.shared_collections part
        JOIN ferrex.shared_files file ON file.share_id = part.share_id
         AND part.media_id = coalesce(file.series_id, file.title_id)
        WHERE part.share_id = $1
        UNION
        SELECT $1::uuid, $2::text, file.kind = 'episode'
        FROM ferrex.shared_files file
        JOIN ferrex.own_files own ON own.id = file.file_id
        WHERE file.share_id = $1 AND NOT EXISTS (
            SELECT FROM ferrex.share_libraries part
            WHERE part.share_id = $1 AND part.library_id = own.library_id)
          AND NOT EXISTS (
            SELECT FROM ferrex.shared_collections part
            WHERE part.share_id = $1
              AND part.media_id = coalesce(file.series_id, file.title_id))
        ORDER BY 3, 2, 1
        "#,
        share,
        SINGLE,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| Section {
            key: row.id.to_string(),
            of: match row.is_series {
                true => SectionOf::Series,
                false => SectionOf::Films,
            },
            name: row.name,
        })
        .collect())
}

/// Where a title is, among the sections of a share.
fn sections_of(
    share: Uuid,
    library: Option<Uuid>,
    collections: &[Uuid],
) -> Vec<String> {
    let all = library.into_iter().chain(collections.iter().copied());
    let all: Vec<_> = all.map(|one| one.to_string()).collect();
    if all.is_empty() {
        return vec![share.to_string()];
    }
    all
}

/// How many titles go over at once.
pub const PAGE: i64 = 500;

/// What the address of a picture at TMDB begins with.
const TMDB_PICTURES: &str = "https://image.tmdb.org/t/p/original/";

fn number<T: TryFrom<i64>>(value: Option<i64>) -> Option<T> {
    value.and_then(|value| T::try_from(value).ok())
}

/// What this server knows about one of its files, without its name or place.
fn release(metadata: Option<&serde_json::Value>, file: &str) -> Release {
    let field = |name: &str| metadata.and_then(|all| all.get(name));
    let whole = |name| field(name).and_then(serde_json::Value::as_i64);
    let word = |name| field(name).and_then(|word| word.as_str());
    let seconds = field("duration").and_then(serde_json::Value::as_f64);
    let transfer = word("color_transfer");
    let kind = Path::new(file).extension().and_then(|kind| kind.to_str());
    Release {
        container: kind.map(str::to_ascii_lowercase),
        duration_ms: seconds.map(|seconds| (seconds * 1000.0) as u64),
        width: number(whole("width")),
        height: number(whole("height")),
        hdr: transfer.map(|one| matches!(one, "smpte2084" | "arib-std-b67")),
        video: word("video_codec").map(str::to_owned),
        audio: word("audio_codec").map(str::to_owned),
        channels: None,
        bit_rate: number(whole("bitrate")),
    }
}

/// Where the poster of a title is, for everybody.
fn poster(path: Option<&str>) -> Option<String> {
    let name = path?.trim_start_matches('/');
    (!name.is_empty()).then(|| format!("{TMDB_PICTURES}{name}"))
}

/// The name that the other server reads. The file's own name stays here, and
/// only the cut that it mentions goes along.
fn name(title: &str, year: Option<i32>, file: &str) -> String {
    let stem = Path::new(file).file_stem().and_then(|name| name.to_str());
    // What stands before the year is the title, and can be called anything.
    let tags = year.and_then(|year| stem?.split_once(&year.to_string()));
    let cut = tags.and_then(|(_, tags)| Cut::named_in(tags));
    let year = year.map(|year| format!(" ({year})")).unwrap_or_default();
    let cut = cut
        .map(|cut| format!(" {}", cut.label()))
        .unwrap_or_default();
    format!("{title}{year}{cut}")
}

/// Films of a share, in the order of their keys. `after` is the last key of
/// the page before.
pub async fn films(
    pool: &PgPool,
    share: Uuid,
    after: Option<Uuid>,
) -> Result<Vec<Offer>> {
    let rows = sqlx::query!(
        r#"
        SELECT shared.key AS "key!", shared.title AS "title!", film.tmdb_id,
               about.imdb_id, about.release_date AS "released?",
               about.poster_path,
               (SELECT part.library_id FROM ferrex.share_libraries part
                WHERE part.share_id = $1 AND part.library_id = file.library_id)
                   AS library,
               file.filename AS "filename!",
               file.metadata, file.updated_at AS "changed!",
               ARRAY(SELECT part.id FROM ferrex.shared_collections part
                     WHERE part.share_id = $1 AND part.media_id = film.id)
                   AS "collections!: Vec<Uuid>"
        FROM ferrex.shared_files shared
        JOIN ferrex.own_files file ON file.id = shared.file_id
        JOIN ferrex.movie_references film ON film.id = shared.title_id
        LEFT JOIN ferrex.movie_metadata about ON about.movie_id = film.id
        WHERE shared.share_id = $1 AND shared.kind = 'film'
          AND ($2::uuid IS NULL OR shared.key > $2)
        ORDER BY shared.key LIMIT $3
        "#,
        share,
        after,
        PAGE,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| {
            let year = row.released.map(|date| chrono::Datelike::year(&date));
            Offer {
                key: row.key.to_string(),
                kind: OfferKind::Film,
                name: name(&row.title, year, &row.filename),
                year: year.and_then(|year| u16::try_from(year).ok()),
                released: row.released,
                claims: Claims {
                    tmdb: number(row.tmdb_id),
                    imdb: row.imdb_id,
                },
                sections: sections_of(share, row.library, &row.collections),
                release: release(row.metadata.as_ref(), &row.filename),
                adult: false,
                cover: poster(row.poster_path.as_deref()),
                changed: Some(row.changed),
            }
        })
        .collect())
}

/// Series of a share that have an episode to play, in the order of their ids.
pub async fn series(
    pool: &PgPool,
    share: Uuid,
    after: Option<Uuid>,
) -> Result<Vec<Offer>> {
    let rows = sqlx::query!(
        r#"
        SELECT show.id, show.title, show.tmdb_id,
               (SELECT part.library_id FROM ferrex.share_libraries part
                WHERE part.share_id = $1 AND part.library_id = show.library_id)
                   AS library,
               about.imdb_id, about.first_air_date AS "released?",
               about.poster_path,
               parts.changed AS "changed!",
               ARRAY(SELECT part.id FROM ferrex.shared_collections part
                     WHERE part.share_id = $1 AND part.media_id = show.id)
                   AS "collections!: Vec<Uuid>"
        FROM ferrex.series show
        LEFT JOIN ferrex.series_metadata about ON about.series_id = show.id
        CROSS JOIN LATERAL (
            SELECT max(file.updated_at) AS changed
            FROM ferrex.shared_files shared
            JOIN ferrex.own_files file ON file.id = shared.file_id
            WHERE shared.share_id = $1 AND shared.series_id = show.id
        ) parts
        WHERE parts.changed IS NOT NULL
          AND ferrex.is_shared($1, show.library_id, NULL, show.id)
          AND ($2::uuid IS NULL OR show.id > $2)
        ORDER BY show.id LIMIT $3
        "#,
        share,
        after,
        PAGE,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| {
            let year = row.released.map(|date| chrono::Datelike::year(&date));
            Offer {
                key: row.id.to_string(),
                kind: OfferKind::Series,
                name: name(&row.title, year, ""),
                year: year.and_then(|year| u16::try_from(year).ok()),
                released: row.released,
                claims: Claims {
                    tmdb: number(row.tmdb_id),
                    imdb: row.imdb_id,
                },
                sections: sections_of(share, row.library, &row.collections),
                release: Release::default(),
                adult: false,
                cover: poster(row.poster_path.as_deref()),
                changed: Some(row.changed),
            }
        })
        .collect())
}

/// The episodes of a series in a share.
pub async fn episodes(
    pool: &PgPool,
    share: Uuid,
    series: Uuid,
) -> Result<Vec<Offer>> {
    let rows = sqlx::query!(
        r#"
        SELECT shared.key AS "key!", shared.season AS "season!",
               shared.episode AS "episode!", about.name AS "name?",
               about.air_date AS "released?", file.filename AS "filename!",
               file.metadata, file.updated_at AS "changed!"
        FROM ferrex.shared_files shared
        JOIN ferrex.own_files file ON file.id = shared.file_id
        LEFT JOIN ferrex.episode_metadata about ON about.episode_id = shared.key
        WHERE shared.share_id = $1 AND shared.series_id = $2
        ORDER BY shared.season, shared.episode
        "#,
        share,
        series,
    );
    let rows = rows.fetch_all(pool).await?.into_iter();
    Ok(rows
        .map(|row| {
            let small = |one: i16| u16::try_from(one).unwrap_or_default();
            let name = row.name.filter(|name| !name.trim().is_empty());
            Offer {
                key: row.key.to_string(),
                kind: OfferKind::Episode {
                    series: series.to_string(),
                    season: small(row.season),
                    episode: small(row.episode),
                },
                name: name
                    .unwrap_or_else(|| format!("Episode {}", row.episode)),
                year: None,
                released: row.released,
                claims: Claims::default(),
                sections: Vec::new(),
                release: release(row.metadata.as_ref(), &row.filename),
                adult: false,
                cover: None,
                changed: Some(row.changed),
            }
        })
        .collect())
}

/// A film or a series of this server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Title {
    pub id: Uuid,
    pub is_series: bool,
    pub title: String,
    pub year: Option<i32>,
    pub library: Uuid,
    /// Where TMDB has its poster.
    pub poster: Option<String>,
}

/// Titles that can be shared and have these words in their name, the best
/// match first.
pub async fn titles(
    pool: &PgPool,
    words: &str,
    limit: i64,
) -> Result<Vec<Title>> {
    Ok(sqlx::query_as!(
        Title,
        r#"
        SELECT id AS "id!", is_series AS "is_series!", title AS "title!",
               year, library_id AS "library!", poster
        FROM (
            SELECT film.id, false AS is_series, film.title, film.library_id,
                   extract(year FROM about.release_date)::integer AS year,
                   about.poster_path AS poster,
                   strpos(lower(film.title), lower(btrim($1))) AS place
            FROM ferrex.movie_references film
            LEFT JOIN ferrex.movie_metadata about ON about.movie_id = film.id
            WHERE EXISTS (
                SELECT FROM ferrex.own_files file WHERE file.media_id = film.id)
            UNION ALL
            SELECT show.id, true, show.title, show.library_id,
                   extract(year FROM about.first_air_date)::integer,
                   about.poster_path,
                   strpos(lower(show.title), lower(btrim($1)))
            FROM ferrex.series show
            LEFT JOIN ferrex.series_metadata about ON about.series_id = show.id
            WHERE EXISTS (
                SELECT FROM ferrex.episode_references episode
                JOIN ferrex.own_files file ON file.id = episode.file_id
                WHERE episode.series_id = show.id)
        ) found
        WHERE place > 0
        ORDER BY place, length(title), title, year, id
        LIMIT $2
        "#,
        words,
        limit,
    )
    .fetch_all(pool)
    .await?)
}

/// What films and series are called, wherever they are.
pub async fn named(
    pool: &PgPool,
    films: &[Uuid],
    series: &[Uuid],
) -> Result<Vec<Title>> {
    Ok(sqlx::query_as!(
        Title,
        r#"
        SELECT film.id AS "id!", false AS "is_series!", film.title AS "title!",
               extract(year FROM about.release_date)::integer AS year,
               film.library_id AS "library!", about.poster_path AS poster
        FROM ferrex.movie_references film
        LEFT JOIN ferrex.movie_metadata about ON about.movie_id = film.id
        WHERE film.id = ANY($1)
        UNION ALL
        SELECT show.id, true, show.title,
               extract(year FROM about.first_air_date)::integer,
               show.library_id, about.poster_path
        FROM ferrex.series show
        LEFT JOIN ferrex.series_metadata about ON about.series_id = show.id
        WHERE show.id = ANY($2)
        ORDER BY 3, 4, 1
        "#,
        films,
        series,
    )
    .fetch_all(pool)
    .await?)
}

/// A file that the other server may play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    pub file: Uuid,
    pub path: std::path::PathBuf,
    /// For the owner, who sees what is watched.
    pub title: String,
}

/// The file behind a key. `None` for everything that is not in the share, so
/// nobody finds out what else there is.
pub async fn file(
    pool: &PgPool,
    share: Uuid,
    key: Uuid,
) -> Result<Option<Shared>> {
    let row = sqlx::query!(
        r#"
        SELECT shared.file_id AS "file!", file.file_path AS "path!",
               shared.title AS "title!", shared.season, shared.episode
        FROM ferrex.shared_files shared
        JOIN ferrex.own_files file ON file.id = shared.file_id
        WHERE shared.share_id = $1 AND shared.key = $2
        "#,
        share,
        key,
    );
    let row = row.fetch_optional(pool).await?;
    Ok(row.map(|row| Shared {
        file: row.file,
        path: row.path.into(),
        title: match row.season.zip(row.episode) {
            Some((season, episode)) => {
                format!("{} S{season:02}E{episode:02}", row.title)
            }
            None => row.title,
        },
    }))
}

/// Somebody at the other server watches. `false` if that would be one viewer
/// too many. Two who come at once are counted one after the other. No family
/// is as large as what counts where nobody has set a limit.
pub async fn admit(pool: &PgPool, share: Uuid, alias: &str) -> Result<bool> {
    let mut transaction = pool.begin().await?;
    let limit = sqlx::query_scalar!(
        "SELECT viewers FROM ferrex.shares WHERE id = $1 FOR UPDATE",
        share,
    );
    let limit = limit.fetch_optional(&mut *transaction).await?.flatten();
    let admitted = sqlx::query!(
        "INSERT INTO ferrex.share_viewers (share_id, alias)
         SELECT $1, $2
         WHERE EXISTS (SELECT FROM ferrex.share_viewers
                       WHERE share_id = $1 AND alias = $2)
            OR (SELECT count(*) FROM ferrex.share_viewers
                WHERE share_id = $1) < coalesce($3::integer, 1000)
         ON CONFLICT (share_id, alias) DO UPDATE SET last_seen = now()",
        share,
        alias,
        limit,
    );
    let admitted = admitted.execute(&mut *transaction).await?;
    transaction.commit().await?;
    Ok(admitted.rows_affected() > 0)
}

/// Lets somebody else watch in place of a viewer who no longer does.
pub async fn forget_viewer(
    connection: &mut PgConnection,
    share: Uuid,
    alias: &str,
) -> Result<bool> {
    let gone = sqlx::query!(
        "DELETE FROM ferrex.share_viewers WHERE share_id = $1 AND alias = $2",
        share,
        alias,
    );
    Ok(gone.execute(connection).await?.rows_affected() > 0)
}

/// Writes down what was sent. A film that somebody goes on with within a few
/// hours is one line, however often its player asked for a part.
pub async fn sent(
    pool: &PgPool,
    share: Uuid,
    alias: &str,
    shared: &Shared,
    bytes: u64,
) -> Result<()> {
    let bytes = i64::try_from(bytes).unwrap_or(i64::MAX);
    sqlx::query!(
        "WITH before AS (
             SELECT id FROM ferrex.share_plays
             WHERE share_id = $1 AND alias = $2 AND file_id = $3
               AND last_at > now() - interval '4 hours'
             ORDER BY last_at DESC LIMIT 1
         ), more AS (
             UPDATE ferrex.share_plays play
             SET last_at = now(), bytes = play.bytes + $5
             FROM before WHERE play.id = before.id
         )
         INSERT INTO ferrex.share_plays (share_id, alias, file_id, title, bytes)
         SELECT $1, $2, $3, $4, $5 WHERE NOT EXISTS (SELECT FROM before)",
        share,
        alias,
        shared.file,
        shared.title,
        bytes,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Something that was watched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    pub alias: String,
    pub title: String,
    pub began_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub bytes: i64,
}

/// What was watched last, the newest first.
pub async fn plays(
    pool: &PgPool,
    share: Uuid,
    limit: i64,
) -> Result<Vec<Play>> {
    Ok(sqlx::query_as!(
        Play,
        "SELECT alias, title, began_at, last_at, bytes
         FROM ferrex.share_plays WHERE share_id = $1
         ORDER BY last_at DESC, id DESC LIMIT $2",
        share,
        limit,
    )
    .fetch_all(pool)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_the_cut_and_nothing_else_of_the_file() {
        let cases = [
            (
                "Heat.1995.Directors.Cut.2160p-GROUP.mkv",
                "Heat (1995) Director's cut",
            ),
            ("Heat (1995) [secret folder].mkv", "Heat (1995)"),
            // The title is no tag.
            ("Final Cut 1995.mkv", "Heat (1995)"),
            ("anything.mkv", "Heat (1995)"),
        ];
        for (file, expected) in cases {
            assert_eq!(name("Heat", Some(1995), file), expected, "{file}");
        }
        assert_eq!(name("Heat", None, "Heat.Extended.mkv"), "Heat");
    }
}
