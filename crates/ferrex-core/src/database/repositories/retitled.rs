//! What becomes of the library when files turn out to have another title.
//!
//! A film or a series that gets another title keeps its id, so that everything
//! that hangs on it stays. If the library has the right one already, the files
//! join it, and it takes over what people watched. All of it is part of the
//! transaction that stores the title, whether a scan or a person wants it.
//!
//! The same happens when a folder goes to another library, and a scan stores
//! its files there. Until then, they stay where they were.

pub(crate) mod film;
pub(crate) mod series;

use std::collections::BTreeMap;

use chrono::Utc;
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{
    match_verdicts::{Chosen, Taken, Was},
    watch_status::carried::{self, Move},
};
use crate::{
    database::repository_ports::media_references::TITLE_CHANGED,
    error::{MediaError, Result},
};

type Tx<'a> = Transaction<'a, Postgres>;

/// A film or a series whose files have another title now, or are in another
/// library.
struct Change {
    old: Was,
    new: Uuid,
    /// The library that has the new one.
    library: Uuid,
    /// Seasons of both that have the same number.
    seasons: Vec<(Uuid, Uuid)>,
    moves: Vec<Move>,
    /// Some files are still about the old one.
    stays: bool,
    /// Another library has the old one as well, and what people watched counts
    /// for all of them.
    is_elsewhere: bool,
}

impl Change {
    /// Hands over what people watched and collected. If the title comes back,
    /// it first gets everything that it had.
    async fn carry(
        &self,
        tx: &mut Tx<'_>,
        chosen: Option<&Chosen>,
    ) -> Result<()> {
        let back = chosen.and_then(Chosen::back);
        let back = back.and_then(|(before, _)| before.taken.as_ref());
        if let Some(taken) = back {
            self.give_back(tx, taken).await?;
        }
        let (renamed, removed) = self.change_collections(tx).await?;
        let stays = self.stays || self.is_elsewhere;
        if back.is_some() && stays {
            return Ok(());
        }
        // What somebody has watched meanwhile goes along, too.
        let watched = carried::carry(tx, &self.moves, stays).await?;
        let history = self.change_history(tx).await?;
        if let (Some(chosen), None) = (chosen, back) {
            let taken = Taken {
                at: Utc::now(),
                watched,
                renamed,
                removed,
                history,
            };
            chosen.remember(tx, self.old, &taken).await?;
        }
        Ok(())
    }

    /// Lets the history be about the new title, unless the old one stays.
    /// Returns the entries.
    async fn change_history(&self, tx: &mut Tx<'_>) -> Result<Vec<Uuid>> {
        if self.stays || self.old.id == self.new {
            return Ok(Vec::new());
        }
        Ok(sqlx::query_scalar!(
            "UPDATE ferrex.playback_history SET title_id = $2, library_id = $3
             WHERE title_id = $1 RETURNING id",
            self.old.id,
            self.new,
            self.library,
        )
        .fetch_all(&mut **tx)
        .await?)
    }

    /// The title, its seasons and its episodes, each with what has taken its
    /// place.
    fn pairs(&self) -> BTreeMap<Uuid, Uuid> {
        let moves = self.moves.iter();
        let moves = moves.map(|one| (one.from.id(), one.into.id()));
        let mut pairs: BTreeMap<_, _> =
            self.seasons.iter().copied().chain(moves).collect();
        pairs.insert(self.old.id, self.new);
        pairs.retain(|old, new| old != new);
        pairs
    }

    /// Lets collections have what has taken the place of something that is
    /// gone. Returns the entries that are about something else now, and those
    /// that went.
    async fn change_collections(
        &self,
        tx: &mut Tx<'_>,
    ) -> Result<(Vec<Uuid>, Vec<Value>)> {
        let mut pairs = self.pairs();
        if self.stays {
            only_gone(tx, &mut pairs).await?;
        }
        let (mut renamed, mut removed) = (Vec::new(), Vec::new());
        for (id, gone) in change_entries(tx, &pairs, None).await? {
            match gone {
                Some(entry) => removed.push(entry),
                None => renamed.push(id),
            }
        }
        Ok((renamed, removed))
    }

    async fn give_back(&self, tx: &mut Tx<'_>, taken: &Taken) -> Result<()> {
        carried::take_back(tx, &taken.watched).await?;
        let pairs = self.pairs();
        change_entries(tx, &pairs, Some(&taken.renamed)).await?;
        let mut removed = taken.removed.clone();
        for entry in &mut removed {
            // A season or an episode that comes back can have a new id.
            let now = entry.get("now").and_then(Value::as_str);
            let now: Option<Uuid> = now.and_then(|now| now.parse().ok());
            if let Some(id) = now.and_then(|now| pairs.get(&now)) {
                let kind = entry["media_type"].as_str().unwrap_or_default();
                entry["item_key"] = format!("{kind}:{id}").into();
                entry["media_id"] = id.to_string().into();
            }
        }
        // A collection can have become a live one since.
        let put_back = sqlx::query_scalar!(
            r#"
            INSERT INTO ferrex.collection_manual_memberships
            SELECT member.*
            FROM jsonb_populate_recordset(
                     NULL::ferrex.collection_manual_memberships, $1
                 ) member
            JOIN ferrex.collection_definitions collection
              ON collection.id = member.collection_id
            WHERE NOT EXISTS (
                SELECT
                FROM ferrex.live_collection_heads live
                WHERE live.collection_id = member.collection_id
            )
            ON CONFLICT DO NOTHING
            RETURNING collection_id
            "#,
            Value::from(removed),
        )
        .fetch_all(&mut **tx)
        .await?;
        tell_collections(tx, &put_back).await?;
        sqlx::query!(
            "UPDATE ferrex.playback_history SET title_id = $2
             WHERE id = ANY($1)",
            &taken.history,
            self.new,
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

/// Filing a recorded episode leaves its item id alone. A collection of
/// whole seasons or shows follows only once the last sibling moved too.
pub async fn follow_filed_episode(
    tx: &mut Transaction<'_, Postgres>,
    series: (Uuid, Uuid),
    season: (Uuid, Uuid),
) -> Result<()> {
    let mut pairs = BTreeMap::from([series, season]);
    only_gone(tx, &mut pairs).await?;
    if !pairs.is_empty() {
        change_entries(tx, &pairs, None).await?;
    }
    Ok(())
}

async fn only_gone(
    tx: &mut Tx<'_>,
    pairs: &mut BTreeMap<Uuid, Uuid>,
) -> Result<()> {
    let old: Vec<_> = pairs.keys().copied().collect();
    let there = sqlx::query_scalar!(
        r#"
                SELECT id AS "id!" FROM ferrex.movie_references
                WHERE id = ANY($1)
                UNION ALL
                SELECT id FROM ferrex.series WHERE id = ANY($1)
                UNION ALL
                SELECT id FROM ferrex.season_references WHERE id = ANY($1)
                UNION ALL
                SELECT id FROM ferrex.episode_references WHERE id = ANY($1)
                "#,
        &old,
    )
    .fetch_all(&mut **tx)
    .await?;
    pairs.retain(|old, _| !there.contains(old));
    Ok(())
}

/// Lets entries of collections, or only some of them, be about what has taken
/// the place of what they were about. An entry goes if its collection has that
/// already. Returns every one of them, and what it was if it went.
///
/// Live collections are left alone: what is in them follows from what their
/// owner pinned and from their last search, and only live_collections.rs may
/// write that.
async fn change_entries(
    tx: &mut Tx<'_>,
    pairs: &BTreeMap<Uuid, Uuid>,
    only: Option<&[Uuid]>,
) -> Result<Vec<(Uuid, Option<Value>)>> {
    let (old, new): (Vec<_>, Vec<_>) =
        pairs.iter().map(|(old, new)| (*old, *new)).unzip();
    let changed = sqlx::query!(
        r#"
        WITH changed AS (
            SELECT member.id, member.collection_id, pair.new,
                   to_jsonb(member) || jsonb_build_object('now', pair.new)
                       AS entry,
                   EXISTS (
                       SELECT
                       FROM ferrex.collection_manual_memberships known
                       WHERE known.collection_id = member.collection_id
                         AND known.media_type = member.media_type
                         AND known.media_id = pair.new
                   ) AS is_there
            FROM unnest($1::uuid[], $2::uuid[]) AS pair(old, new)
            JOIN ferrex.collection_manual_memberships member
              ON member.media_id = pair.old
            WHERE ($3::uuid[] IS NULL OR member.id = ANY($3))
              AND NOT EXISTS (
                  SELECT
                  FROM ferrex.live_collection_heads live
                  WHERE live.collection_id = member.collection_id
              )
        ),
        renamed AS (
            UPDATE ferrex.collection_manual_memberships member
            SET media_id = changed.new,
                item_key = concat(member.media_type::text, ':', changed.new),
                updated_at = now()
            FROM changed
            WHERE member.id = changed.id AND NOT changed.is_there
        ),
        removed AS (
            DELETE FROM ferrex.collection_manual_memberships member
            USING changed
            WHERE member.id = changed.id AND changed.is_there
        )
        SELECT id AS "id!", collection_id AS "collection_id!",
               CASE WHEN is_there THEN entry END AS entry
        FROM changed
        "#,
        &old,
        &new,
        only,
    )
    .fetch_all(&mut **tx)
    .await?;
    let collections: Vec<_> =
        changed.iter().map(|row| row.collection_id).collect();
    tell_collections(tx, &collections).await?;
    Ok(changed.into_iter().map(|row| (row.id, row.entry)).collect())
}

/// Everybody who has seen these collections has to look at them again.
async fn tell_collections(tx: &mut Tx<'_>, changed: &[Uuid]) -> Result<()> {
    sqlx::query!(
        r#"
        UPDATE ferrex.collection_definitions
        SET revision = revision + 1,
            etag = concat('collection:', id::text, ':v', revision + 1),
            updated_at = now()
        WHERE id = ANY($1)
        "#,
        changed,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Gives files to a film or an episode of this library. What was read from
/// their subtitles names both, so that all of it has to change at once.
async fn set_media(
    tx: &mut Tx<'_>,
    files: &[Uuid],
    media: Uuid,
    library: Uuid,
) -> Result<()> {
    sqlx::query!(
        r#"
        WITH files AS (
            UPDATE ferrex.media_files
            SET media_id = $2, library_id = $3, updated_at = now()
            WHERE id = ANY($1)
        ),
        status AS (
            UPDATE ferrex.transcript_processing_status
            SET media_id = $2, library_id = $3
            WHERE media_file_id = ANY($1)
        ),
        sources AS (
            UPDATE ferrex.transcript_sources
            SET media_id = $2, library_id = $3
            WHERE media_file_id = ANY($1)
        )
        UPDATE ferrex.transcript_segments
        SET media_id = $2, library_id = $3
        WHERE media_file_id = ANY($1)
        "#,
        files,
        media,
        library,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Forgets files, so that the next scan finds them as if they were new.
pub(super) async fn remove_files(
    tx: &mut Tx<'_>,
    files: &[Uuid],
) -> Result<()> {
    sqlx::query!("DELETE FROM ferrex.media_files WHERE id = ANY($1)", files)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Every change to a title takes this row, so that whoever has it comes first.
async fn lock_catalog(tx: &mut Tx<'_>) -> Result<()> {
    sqlx::query!("SELECT sequence FROM ferrex.catalog_index_state FOR UPDATE")
        .fetch_all(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) fn changed() -> MediaError {
    MediaError::Internal(TITLE_CHANGED.into())
}

fn number(tmdb_id: u64) -> Result<i64> {
    i64::try_from(tmdb_id).map_err(|_| {
        MediaError::InvalidMedia(format!("{tmdb_id} is no number of TMDB"))
    })
}
