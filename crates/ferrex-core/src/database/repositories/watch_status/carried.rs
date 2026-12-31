//! What people watched goes along when a title turns out to be another one.
//!
//! All of it happens in the transaction that changes the title. Every row is
//! remembered as it was, so that it comes back when the change is taken back.

use std::collections::BTreeSet;

use ferrex_model::{
    EpisodeID, MediaID, MovieID,
    channels::{CanonicalMediaKey, CanonicalProvider},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::ledger::{channel_progress_on, project_on, signed};
use crate::{
    error::{MediaError, Result},
    traits::prelude::MediaIDLike,
};

type Tx<'a> = Transaction<'a, Postgres>;

/// A film or an episode, as the library and TMDB know it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Watchable {
    media: MediaID,
    key: CanonicalMediaKey,
}

impl Watchable {
    pub fn film(id: Uuid, tmdb_id: u64) -> Self {
        Self {
            media: MediaID::Movie(MovieID(id)),
            key: CanonicalMediaKey::Movie {
                provider: CanonicalProvider::Tmdb,
                movie_id: tmdb_id,
            },
        }
    }

    pub fn episode(id: Uuid, series: u64, season: u16, number: u16) -> Self {
        Self {
            media: MediaID::Episode(EpisodeID(id)),
            key: CanonicalMediaKey::Episode {
                provider: CanonicalProvider::Tmdb,
                series_id: series,
                season_number: season,
                episode_number: number,
            },
        }
    }

    pub fn id(&self) -> Uuid {
        self.media.to_uuid()
    }
}

/// Something that turned out to be something else.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Move {
    pub from: Watchable,
    pub into: Watchable,
}

/// What [`carry`] did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Carried {
    /// Everything about both titles, before and after.
    was: Rows,
    made: Rows,
    /// Entries of the ledger that went along, and those that were added.
    moved: Vec<Moved>,
    added: Vec<Added>,
    keys: BTreeSet<CanonicalMediaKey>,
}

/// Rows of the tables that say what people watched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Rows {
    progress: Value,
    completed: Value,
    resume: Value,
    episodes: Value,
    resume_episodes: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Moved {
    owner: Uuid,
    event: Uuid,
    /// What it was about.
    media: Value,
    from: CanonicalMediaKey,
    into: CanonicalMediaKey,
    /// Only one entry can stand for all that somebody had watched before the
    /// ledger began. This would have been the second one.
    repeated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Added {
    owner: Uuid,
    event: Uuid,
    key: CanonicalMediaKey,
}

/// Nobody can watch on until this transaction ends. Whoever writes down what
/// an account watched locks that account first.
pub(crate) async fn lock_accounts(tx: &mut Tx<'_>) -> Result<()> {
    sqlx::query!("SELECT id FROM ferrex.users ORDER BY id FOR KEY SHARE")
        .fetch_all(&mut **tx)
        .await?;
    sqlx::query!(
        "SELECT sequence FROM ferrex.catalog_index_watch_sequence
         ORDER BY account_id FOR UPDATE"
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(())
}

/// Whoever has watched the one has now watched the other. The further position
/// counts, and having seen it to the end counts more. Unless the title `stays`
/// in the library, nothing is left there.
pub(crate) async fn carry(
    tx: &mut Tx<'_>,
    moves: &[Move],
    stays: bool,
) -> Result<Carried> {
    let was = rows(tx, moves).await?;
    // Triggers would mix up what people and what channels played last.
    channel_progress_on(tx, true).await?;
    carry_ids(tx, moves, stays).await?;
    carry_numbers(tx, moves, stays).await?;
    channel_progress_on(tx, false).await?;
    let (moved, added) = if stays {
        (Vec::new(), add_events(tx, moves).await?)
    } else {
        (move_events(tx, moves).await?, Vec::new())
    };
    let carried = Carried {
        was,
        made: rows(tx, moves).await?,
        moved,
        added,
        keys: moves
            .iter()
            .flat_map(|one| [one.from.key, one.into.key])
            .collect(),
    };
    carried.settle(tx).await?;
    Ok(carried)
}

/// Undoes that, except for what somebody has watched since.
pub(crate) async fn take_back(
    tx: &mut Tx<'_>,
    carried: &Carried,
) -> Result<()> {
    channel_progress_on(tx, true).await?;
    remove(tx, &carried.made).await?;
    put_back(tx, &carried.was).await?;
    channel_progress_on(tx, false).await?;
    let (mut events, mut keys) = (Vec::new(), Vec::new());
    let (mut media, mut repeated) = (Vec::new(), Vec::new());
    for one in &carried.moved {
        events.push(one.event);
        keys.push(one.from.storage_key());
        media.push(one.media.clone());
        repeated.push(one.repeated);
    }
    sqlx::query!(
        r#"
        UPDATE ferrex.watch_events event
        SET canonical_media_key = moved.key,
            media_id = moved.media,
            kind = CASE WHEN moved.repeated THEN 'baseline'
                   ELSE event.kind END,
            count_contribution = CASE WHEN moved.repeated THEN 1
                                 ELSE event.count_contribution END
        FROM unnest($1::uuid[], $2::text[], $3::jsonb[], $4::boolean[])
             AS moved(event, key, media, repeated)
        WHERE event.event_id = moved.event
        "#,
        &events,
        &keys,
        &media,
        &repeated,
    )
    .execute(&mut **tx)
    .await?;
    let added: Vec<_> = carried.added.iter().map(|one| one.event).collect();
    sqlx::query!(
        "DELETE FROM ferrex.watch_events WHERE event_id = ANY($1)",
        &added,
    )
    .execute(&mut **tx)
    .await?;
    carried.settle(tx).await
}

impl Carried {
    /// Counts anew what the ledger says. Whoever still has an older state in
    /// mind cannot change this one.
    async fn settle(&self, tx: &mut Tx<'_>) -> Result<()> {
        let moved = self.moved.iter();
        let moved = moved
            .flat_map(|one| [(one.owner, one.from), (one.owner, one.into)]);
        let added = self.added.iter().map(|one| (one.owner, one.key));
        let counted: BTreeSet<_> = moved.chain(added).collect();
        for (owner, key) in &counted {
            project_on(tx, *owner, *key).await?;
        }
        let owners: BTreeSet<_> = [&self.was, &self.made]
            .into_iter()
            .flat_map(Rows::owners)
            .chain(counted.iter().map(|(owner, _)| *owner))
            .collect();
        let owners: Vec<_> = owners.into_iter().collect();
        let keys: Vec<_> =
            self.keys.iter().map(|key| key.storage_key()).collect();
        sqlx::query!(
            r#"
            INSERT INTO ferrex.watch_ordinary_mutations AS known
                (owner_id, canonical_media_key, revision)
            SELECT one.id, touched.key, 1
            FROM ferrex.users one
            CROSS JOIN unnest($2::text[]) AS touched(key)
            WHERE one.id = ANY($1)
            ON CONFLICT (owner_id, canonical_media_key) DO UPDATE
            SET revision = known.revision + 1, last_action_id = NULL,
                last_viewing_id = NULL
            "#,
            &owners,
            &keys,
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

impl Rows {
    fn owners(&self) -> impl Iterator<Item = Uuid> {
        [
            &self.progress,
            &self.completed,
            &self.resume,
            &self.episodes,
            &self.resume_episodes,
        ]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|row| row.get("user_id")?.as_str()?.parse().ok())
    }
}

/// All rows about the titles, on both sides.
async fn rows(tx: &mut Tx<'_>, moves: &[Move]) -> Result<Rows> {
    let sides = moves.iter().flat_map(|one| [one.from, one.into]);
    let ids: Vec<_> = sides.clone().map(|side| side.id()).collect();
    let keys: Vec<_> = sides.map(|side| side.key).collect();
    let Numbers {
        series,
        seasons,
        episodes,
    } = Numbers::of(&keys)?;
    Ok(sqlx::query_as!(
        Rows,
        r#"
        WITH number AS (
            SELECT DISTINCT *
            FROM unnest($2::bigint[], $3::smallint[], $4::smallint[])
                 AS one(series, season, episode)
        )
        SELECT (
            SELECT COALESCE(jsonb_agg(to_jsonb(seen)), '[]')
            FROM ferrex.user_watch_progress seen
            WHERE seen.media_uuid = ANY($1)
        ) AS "progress!", (
            SELECT COALESCE(jsonb_agg(to_jsonb(seen)), '[]')
            FROM ferrex.user_completed_media seen
            WHERE seen.media_uuid = ANY($1)
        ) AS "completed!", (
            SELECT COALESCE(jsonb_agg(to_jsonb(seen)), '[]')
            FROM ferrex.user_resume_movies seen
            WHERE seen.media_uuid = ANY($1)
        ) AS "resume!", (
            SELECT COALESCE(jsonb_agg(to_jsonb(seen)), '[]')
            FROM number
            JOIN ferrex.user_episode_state seen
              ON seen.tmdb_series_id = number.series
             AND seen.season_number = number.season
             AND seen.episode_number = number.episode
        ) AS "episodes!", (
            SELECT COALESCE(jsonb_agg(to_jsonb(seen)), '[]')
            FROM number
            JOIN ferrex.user_resume_episodes seen
              ON seen.tmdb_series_id = number.series
             AND seen.season_number = number.season
             AND seen.episode_number = number.episode
        ) AS "resume_episodes!"
        "#,
        &ids,
        &series,
        &seasons,
        &episodes,
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// The numbers of episodes at TMDB. Films have none.
#[derive(Default)]
struct Numbers {
    series: Vec<i64>,
    seasons: Vec<i16>,
    episodes: Vec<i16>,
}

impl Numbers {
    fn of(keys: &[CanonicalMediaKey]) -> Result<Self> {
        let mut numbers = Self::default();
        for key in keys {
            if let CanonicalMediaKey::Episode {
                series_id,
                season_number,
                episode_number,
                ..
            } = key
            {
                numbers.series.push(signed(*series_id)?);
                numbers.seasons.push(small(*season_number)?);
                numbers.episodes.push(small(*episode_number)?);
            }
        }
        Ok(numbers)
    }
}

fn small(number: u16) -> Result<i16> {
    i16::try_from(number)
        .map_err(|_| MediaError::InvalidMedia("watch_episode_bounds".into()))
}

/// Takes along what is kept by the id in the library.
async fn carry_ids(tx: &mut Tx<'_>, moves: &[Move], stays: bool) -> Result<()> {
    let changed = moves.iter().filter(|one| one.from.id() != one.into.id());
    let (old, new): (Vec<_>, Vec<_>) =
        changed.map(|one| (one.from.id(), one.into.id())).unzip();
    if old.is_empty() {
        return Ok(());
    }
    // The file that somebody picked, and where they were in another cut. This
    // comes first, because it goes with the position that goes below.
    sqlx::query!(
        r#"
        WITH move AS (
            SELECT * FROM unnest($1::uuid[], $2::uuid[]) AS one(old, new)
        ),
        picked AS (
            INSERT INTO ferrex.source_choices
                (user_id, media_uuid, file_id, chosen_at)
            SELECT DISTINCT ON (seen.user_id, move.new)
                   seen.user_id, move.new, seen.file_id, seen.chosen_at
            FROM move
            JOIN ferrex.source_choices seen ON seen.media_uuid = move.old
            ORDER BY seen.user_id, move.new, seen.chosen_at DESC
            ON CONFLICT (user_id, media_uuid) DO NOTHING
        )
        INSERT INTO ferrex.cut_positions
            (user_id, media_uuid, duration, "position", last_watched)
        SELECT DISTINCT ON (seen.user_id, move.new, seen.duration)
               seen.user_id, move.new, seen.duration, seen."position",
               seen.last_watched
        FROM move
        JOIN ferrex.cut_positions seen ON seen.media_uuid = move.old
        ORDER BY seen.user_id, move.new, seen.duration, seen.last_watched DESC
        ON CONFLICT (user_id, media_uuid, duration) DO NOTHING
        "#,
        &old,
        &new,
    )
    .execute(&mut **tx)
    .await?;
    if !stays {
        sqlx::query!(
            "WITH picked AS (
                 DELETE FROM ferrex.source_choices WHERE media_uuid = ANY($1)
             )
             DELETE FROM ferrex.cut_positions WHERE media_uuid = ANY($1)",
            &old,
        )
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query!(
        r#"
        INSERT INTO ferrex.user_completed_media AS known
            (user_id, media_uuid, media_type, completed_at)
        SELECT seen.user_id, move.new, seen.media_type, seen.completed_at
        FROM unnest($1::uuid[], $2::uuid[]) AS move(old, new)
        JOIN ferrex.user_completed_media seen ON seen.media_uuid = move.old
        ON CONFLICT (user_id, media_uuid) DO UPDATE
        SET completed_at = GREATEST(known.completed_at, EXCLUDED.completed_at)
        "#,
        &old,
        &new,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        r#"
        WITH move AS (
            SELECT * FROM unnest($1::uuid[], $2::uuid[]) AS one(old, new)
        ),
        progress AS (
            INSERT INTO ferrex.user_watch_progress AS known (
                user_id, media_uuid, media_type, position, duration,
                last_watched, updated_at, ending_file_id, ending_source_revision, reached_credits
            )
            SELECT seen.user_id, move.new, seen.media_type, seen.position,
                   seen.duration, seen.last_watched, seen.updated_at,
                   seen.ending_file_id, seen.ending_source_revision, seen.reached_credits
            FROM move
            JOIN ferrex.user_watch_progress seen ON seen.media_uuid = move.old
            ON CONFLICT (user_id, media_uuid) DO UPDATE
            SET position = EXCLUDED.position, duration = EXCLUDED.duration,
                last_watched = EXCLUDED.last_watched,
                updated_at = EXCLUDED.updated_at,
                reached_credits = EXCLUDED.reached_credits,
                ending_source_revision = EXCLUDED.ending_source_revision,
                ending_file_id = EXCLUDED.ending_file_id
            WHERE EXCLUDED.position > known.position
        )
        INSERT INTO ferrex.user_resume_movies AS known (
            user_id, media_uuid, media_type, position, duration, last_watched, ending_file_id, ending_source_revision
        )
        SELECT seen.user_id, move.new, seen.media_type, seen.position,
               seen.duration, seen.last_watched, seen.ending_file_id, seen.ending_source_revision
        FROM move
        JOIN ferrex.user_resume_movies seen ON seen.media_uuid = move.old
        ON CONFLICT (user_id, media_uuid) DO UPDATE
        SET position = EXCLUDED.position, duration = EXCLUDED.duration,
            last_watched = EXCLUDED.last_watched,
            ending_source_revision = EXCLUDED.ending_source_revision,
            ending_file_id = EXCLUDED.ending_file_id
        WHERE EXCLUDED.position > known.position
        "#,
        &old,
        &new,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        r#"
        WITH progress AS (
            DELETE FROM ferrex.user_watch_progress begun
            USING ferrex.user_completed_media seen
            WHERE begun.media_uuid = ANY($1)
              AND seen.media_uuid = begun.media_uuid
              AND seen.user_id = begun.user_id
        )
        DELETE FROM ferrex.user_resume_movies begun
        USING ferrex.user_completed_media seen
        WHERE begun.media_uuid = ANY($1)
          AND seen.media_uuid = begun.media_uuid
          AND seen.user_id = begun.user_id
        "#,
        &new,
    )
    .execute(&mut **tx)
    .await?;
    if !stays {
        sqlx::query!(
            r#"
            WITH progress AS (
                DELETE FROM ferrex.user_watch_progress
                WHERE media_uuid = ANY($1)
            ),
            completed AS (
                DELETE FROM ferrex.user_completed_media
                WHERE media_uuid = ANY($1)
            ),
            episodes AS (
                UPDATE ferrex.user_episode_state seen
                SET last_media_uuid = move.new
                FROM unnest($1::uuid[], $2::uuid[]) AS move(old, new)
                WHERE seen.last_media_uuid = move.old
            )
            DELETE FROM ferrex.user_resume_movies WHERE media_uuid = ANY($1)
            "#,
            &old,
            &new,
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Takes along what is kept by the number of an episode at TMDB.
async fn carry_numbers(
    tx: &mut Tx<'_>,
    moves: &[Move],
    stays: bool,
) -> Result<()> {
    let changed = moves.iter().filter(|one| one.from.key != one.into.key);
    let (old, new): (Vec<_>, Vec<_>) =
        changed.map(|one| (one.from.key, one.into.key)).unzip();
    let (old, new) = (Numbers::of(&old)?, Numbers::of(&new)?);
    if old.series.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        r#"
        WITH move AS (
            SELECT *
            FROM unnest(
                $1::bigint[], $2::smallint[], $3::smallint[],
                $4::bigint[], $5::smallint[], $6::smallint[]
            ) AS one(
                series, season, episode, new_series, new_season, new_episode
            )
        ),
        state AS (
            INSERT INTO ferrex.user_episode_state AS known (
                user_id, tmdb_series_id, season_number, episode_number,
                position, duration, last_watched, is_completed,
                last_media_uuid, ending_file_id, ending_source_revision, reached_credits
            )
            SELECT seen.user_id, move.new_series, move.new_season,
                   move.new_episode, seen.position, seen.duration,
                   seen.last_watched, seen.is_completed, seen.last_media_uuid,
                   seen.ending_file_id, seen.ending_source_revision, seen.reached_credits
            FROM move
            JOIN ferrex.user_episode_state seen
              ON seen.tmdb_series_id = move.series
             AND seen.season_number = move.season
             AND seen.episode_number = move.episode
            ON CONFLICT (
                user_id, tmdb_series_id, season_number, episode_number
            ) DO UPDATE
            SET position = GREATEST(known.position, EXCLUDED.position),
                duration = CASE WHEN EXCLUDED.position > known.position
                           THEN EXCLUDED.duration ELSE known.duration END,
                last_watched = GREATEST(
                    known.last_watched, EXCLUDED.last_watched
                ),
                ending_file_id = CASE WHEN known.is_completed OR EXCLUDED.is_completed THEN NULL
                    WHEN EXCLUDED.position > known.position THEN EXCLUDED.ending_file_id
                    ELSE known.ending_file_id END,
                ending_source_revision = CASE WHEN known.is_completed OR EXCLUDED.is_completed THEN NULL
                    WHEN EXCLUDED.position > known.position THEN EXCLUDED.ending_source_revision
                    ELSE known.ending_source_revision END,
                reached_credits = CASE WHEN known.is_completed OR EXCLUDED.is_completed THEN NULL
                    WHEN EXCLUDED.position > known.position THEN EXCLUDED.reached_credits
                    ELSE known.reached_credits END,
                is_completed = known.is_completed OR EXCLUDED.is_completed,
                last_media_uuid = COALESCE(
                    known.last_media_uuid, EXCLUDED.last_media_uuid
                )
        )
        INSERT INTO ferrex.user_resume_episodes AS known (
            user_id, tmdb_series_id, season_number, episode_number,
            position, duration, last_watched, is_completed, ending_file_id, ending_source_revision, reached_credits
        )
        SELECT seen.user_id, move.new_series, move.new_season,
               move.new_episode, seen.position, seen.duration,
               seen.last_watched, seen.is_completed, seen.ending_file_id, seen.ending_source_revision, seen.reached_credits
        FROM move
        JOIN ferrex.user_resume_episodes seen
          ON seen.tmdb_series_id = move.series
         AND seen.season_number = move.season
         AND seen.episode_number = move.episode
        ON CONFLICT (
            user_id, tmdb_series_id, season_number, episode_number
        ) DO UPDATE
        SET position = GREATEST(known.position, EXCLUDED.position),
            duration = CASE WHEN EXCLUDED.position > known.position
                       THEN EXCLUDED.duration ELSE known.duration END,
            last_watched = GREATEST(
                known.last_watched, EXCLUDED.last_watched
            ),
            ending_file_id = CASE WHEN known.is_completed OR EXCLUDED.is_completed THEN NULL
                WHEN EXCLUDED.position > known.position THEN EXCLUDED.ending_file_id
                ELSE known.ending_file_id END,
            ending_source_revision = CASE WHEN known.is_completed OR EXCLUDED.is_completed THEN NULL
                WHEN EXCLUDED.position > known.position THEN EXCLUDED.ending_source_revision
                ELSE known.ending_source_revision END,
            reached_credits = CASE WHEN known.is_completed OR EXCLUDED.is_completed THEN NULL
                WHEN EXCLUDED.position > known.position THEN EXCLUDED.reached_credits
                ELSE known.reached_credits END,
            is_completed = known.is_completed OR EXCLUDED.is_completed
        "#,
        &old.series,
        &old.seasons,
        &old.episodes,
        &new.series,
        &new.seasons,
        &new.episodes,
    )
    .execute(&mut **tx)
    .await?;
    if !stays {
        sqlx::query!(
            r#"
            WITH number AS (
                SELECT *
                FROM unnest($1::bigint[], $2::smallint[], $3::smallint[])
                     AS one(series, season, episode)
            ),
            state AS (
                DELETE FROM ferrex.user_episode_state seen
                USING number
                WHERE seen.tmdb_series_id = number.series
                  AND seen.season_number = number.season
                  AND seen.episode_number = number.episode
            )
            DELETE FROM ferrex.user_resume_episodes seen
            USING number
            WHERE seen.tmdb_series_id = number.series
              AND seen.season_number = number.season
              AND seen.episode_number = number.episode
            "#,
            &old.series,
            &old.seasons,
            &old.episodes,
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Makes the entries of the ledger be about the other title.
async fn move_events(tx: &mut Tx<'_>, moves: &[Move]) -> Result<Vec<Moved>> {
    let sides = Sides::of(moves)?;
    let moved = sqlx::query!(
        r#"
        WITH going AS (
            SELECT event.owner_id, event.event_id, event.media_id,
                   move.into_key, move.into_media, move.number,
                   event.kind = 'baseline' AND EXISTS (
                       SELECT
                       FROM ferrex.watch_events known
                       WHERE known.owner_id = event.owner_id
                         AND known.canonical_media_key = move.into_key
                         AND known.kind = 'baseline'
                         AND known.event_id <> event.event_id
                   ) AS repeated
            FROM unnest($1::text[], $2::jsonb[], $3::text[], $4::jsonb[])
                 WITH ORDINALITY
                 AS move(from_key, from_media, into_key, into_media, number)
            JOIN ferrex.watch_events event
              ON event.canonical_media_key = move.from_key
             AND event.media_id = move.from_media
            -- One command can have been about both of them.
            WHERE NOT EXISTS (
                SELECT
                FROM ferrex.watch_events known
                WHERE known.owner_id = event.owner_id
                  AND known.command_id = event.command_id
                  AND known.canonical_media_key = move.into_key
                  AND known.event_id <> event.event_id
            )
        )
        UPDATE ferrex.watch_events event
        SET canonical_media_key = going.into_key,
            media_id = going.into_media,
            kind = CASE WHEN going.repeated THEN 'legacy_watched'
                   ELSE event.kind END,
            count_contribution = CASE WHEN going.repeated THEN 0
                                 ELSE event.count_contribution END
        FROM going
        WHERE event.owner_id = going.owner_id
          AND event.event_id = going.event_id
        RETURNING event.owner_id, event.event_id,
                  going.media_id AS "media_id!", going.number AS "number!",
                  going.repeated AS "repeated!"
        "#,
        &sides.from_keys,
        &sides.from_media,
        &sides.into_keys,
        &sides.into_media,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(moved
        .into_iter()
        .map(|row| {
            let one = &moves[row.number as usize - 1];
            Moved {
                owner: row.owner_id,
                event: row.event_id,
                media: row.media_id,
                from: one.from.key,
                into: one.into.key,
                repeated: row.repeated,
            }
        })
        .collect())
}

/// Whoever has seen the one has also seen the other, once.
async fn add_events(tx: &mut Tx<'_>, moves: &[Move]) -> Result<Vec<Added>> {
    let sides = Sides::of(moves)?;
    let added = sqlx::query!(
        r#"
        WITH move AS (
            SELECT *
            FROM unnest($1::text[], $2::text[], $3::jsonb[])
                 AS one(from_key, into_key, into_media)
        )
        INSERT INTO ferrex.watch_events (
            owner_id, event_id, canonical_media_key, media_id, kind,
            count_contribution, status_contribution
        )
        SELECT seen.owner_id, uuidv7(), move.into_key, move.into_media,
               'baseline', 1, true
        FROM move
        JOIN ferrex.user_global_watch_state seen
          ON seen.canonical_media_key = move.from_key AND seen.is_watched
        WHERE NOT EXISTS (
            SELECT
            FROM ferrex.user_global_watch_state known
            WHERE known.owner_id = seen.owner_id
              AND known.canonical_media_key = move.into_key
              AND known.completion_count > 0
        )
        ON CONFLICT DO NOTHING
        RETURNING owner_id, event_id, canonical_media_key
        "#,
        &sides.from_keys,
        &sides.into_keys,
        &sides.into_media,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(added
        .into_iter()
        .filter_map(|row| {
            let mut keys = moves.iter().map(|one| one.into.key);
            let key =
                keys.find(|key| key.storage_key() == row.canonical_media_key)?;
            Some(Added {
                owner: row.owner_id,
                event: row.event_id,
                key,
            })
        })
        .collect())
}

/// Both sides of some moves, as the ledger has them.
#[derive(Default)]
struct Sides {
    from_keys: Vec<String>,
    from_media: Vec<Value>,
    into_keys: Vec<String>,
    into_media: Vec<Value>,
}

impl Sides {
    fn of(moves: &[Move]) -> Result<Self> {
        let mut sides = Self::default();
        for Move { from, into } in moves {
            sides.from_keys.push(from.key.storage_key());
            sides.from_media.push(serde_json::to_value(from.media)?);
            sides.into_keys.push(into.key.storage_key());
            sides.into_media.push(serde_json::to_value(into.media)?);
        }
        Ok(sides)
    }
}

/// Removes rows that nobody has changed since.
async fn remove(tx: &mut Tx<'_>, rows: &Rows) -> Result<()> {
    sqlx::query!(
        r#"
        WITH progress AS (
            DELETE FROM ferrex.user_watch_progress seen
            USING jsonb_array_elements($1) AS one(made)
            WHERE seen.user_id = (made->>'user_id')::uuid
              AND seen.media_uuid = (made->>'media_uuid')::uuid
              AND to_jsonb(seen) = made
        ),
        completed AS (
            DELETE FROM ferrex.user_completed_media seen
            USING jsonb_array_elements($2) AS one(made)
            WHERE seen.user_id = (made->>'user_id')::uuid
              AND seen.media_uuid = (made->>'media_uuid')::uuid
              AND to_jsonb(seen) = made
        ),
        resume AS (
            DELETE FROM ferrex.user_resume_movies seen
            USING jsonb_array_elements($3) AS one(made)
            WHERE seen.user_id = (made->>'user_id')::uuid
              AND seen.media_uuid = (made->>'media_uuid')::uuid
              AND to_jsonb(seen) = made
        ),
        episodes AS (
            DELETE FROM ferrex.user_episode_state seen
            USING jsonb_array_elements($4) AS one(made)
            WHERE seen.user_id = (made->>'user_id')::uuid
              AND seen.tmdb_series_id = (made->>'tmdb_series_id')::bigint
              AND to_jsonb(seen) = made
        )
        DELETE FROM ferrex.user_resume_episodes seen
        USING jsonb_array_elements($5) AS one(made)
        WHERE seen.user_id = (made->>'user_id')::uuid
          AND seen.tmdb_series_id = (made->>'tmdb_series_id')::bigint
          AND to_jsonb(seen) = made
        "#,
        rows.progress,
        rows.completed,
        rows.resume,
        rows.episodes,
        rows.resume_episodes,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Puts rows back where there are none, for everybody who still has an
/// account.
async fn put_back(tx: &mut Tx<'_>, rows: &Rows) -> Result<()> {
    sqlx::query!(
        r#"
        WITH progress AS (
            INSERT INTO ferrex.user_watch_progress
            SELECT seen.*
            FROM jsonb_populate_recordset(
                     NULL::ferrex.user_watch_progress, $1
                 ) seen
            JOIN ferrex.users account ON account.id = seen.user_id
            ON CONFLICT DO NOTHING
        ),
        completed AS (
            INSERT INTO ferrex.user_completed_media
            SELECT seen.*
            FROM jsonb_populate_recordset(
                     NULL::ferrex.user_completed_media, $2
                 ) seen
            JOIN ferrex.users account ON account.id = seen.user_id
            ON CONFLICT DO NOTHING
        ),
        resume AS (
            INSERT INTO ferrex.user_resume_movies
            SELECT seen.*
            FROM jsonb_populate_recordset(
                     NULL::ferrex.user_resume_movies, $3
                 ) seen
            JOIN ferrex.users account ON account.id = seen.user_id
            ON CONFLICT DO NOTHING
        ),
        episodes AS (
            INSERT INTO ferrex.user_episode_state
            SELECT seen.*
            FROM jsonb_populate_recordset(
                     NULL::ferrex.user_episode_state, $4
                 ) seen
            JOIN ferrex.users account ON account.id = seen.user_id
            ON CONFLICT DO NOTHING
        )
        INSERT INTO ferrex.user_resume_episodes
        SELECT seen.*
        FROM jsonb_populate_recordset(
                 NULL::ferrex.user_resume_episodes, $5
             ) seen
        JOIN ferrex.users account ON account.id = seen.user_id
        ON CONFLICT DO NOTHING
        "#,
        rows.progress,
        rows.completed,
        rows.resume,
        rows.episodes,
        rows.resume_episodes,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
