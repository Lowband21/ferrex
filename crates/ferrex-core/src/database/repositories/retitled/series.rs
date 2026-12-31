//! Folders of series that turn out to have another title.
//!
//! A folder is moved as a whole. Where its files say the season and the number
//! of an episode, and the other series has it, the episode gets its details at
//! once. All other files leave the library for the moment, and the next scan
//! finds out what they are.
//!
//! To another library, a series goes file by file, as a scan stores them there.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Change, Tx, changed, film, lock_catalog, number, remove_files, set_media,
};
use crate::{
    database::{
        repositories::{
            match_verdicts::{Chosen, Was, chosen_on, look_again},
            watch_status::carried::{self, Move, Watchable},
        },
        repository_ports::{
            media_references::{FoundSeason, FoundSeries},
            tmdb_metadata::{
                persist_episode_metadata, persist_season_metadata,
                persist_series_metadata, upsert_series,
            },
        },
    },
    domain::{
        media::tv_parser::EpisodeAddress,
        scan::actors::provider::evidence::Subject,
    },
    error::Result,
    types::{
        details::{EpisodeDetails, SeasonDetails},
        ids::{EpisodeID, SeriesID},
        media::EpisodeReference,
    },
};

/// An episode, and one of the files that it is in.
struct Held {
    episode: Uuid,
    season_id: Uuid,
    season: i16,
    number: i16,
    file: Uuid,
    path: String,
    is_available: bool,
    /// The file is about to leave, because its folder has left the library.
    is_leaving: bool,
    /// The file goes by this episode, and not by another one that is in it.
    is_first: bool,
    /// How the file says which episode it is.
    source: Option<Value>,
    /// Somebody made it up, so that no catalog has it.
    is_local: bool,
}

impl Held {
    /// This episode, or the one with the same number of another series.
    fn watchable(&self, id: Uuid, series: u64) -> Watchable {
        let season = self.season.unsigned_abs();
        Watchable::episode(id, series, season, self.number.unsigned_abs())
    }
}

/// Gives the folder of a series the title that somebody chose for it.
pub(crate) async fn retitle(
    tx: &mut Tx<'_>,
    found: &FoundSeries<'_>,
) -> Result<SeriesID> {
    let library = found.series.library_id.to_uuid();
    let tmdb_id = found.series.tmdb_id;
    let below = format!("{}/", found.folder);
    lock_files(tx, library, &below).await?;
    lock_catalog(tx).await?;
    let chosen = chosen_on(tx, library, Subject::Series, found.folder).await?;
    let chosen = chosen.filter(|chosen| chosen.tmdb_id == Some(tmdb_id));
    let old = series_of(tx, library, found.folder).await?;
    let Some((chosen, old)) = chosen.zip(old) else {
        return Err(changed());
    };
    if old.tmdb_id == tmdb_id {
        return Ok(SeriesID(old.id));
    }
    let known = sqlx::query_scalar!(
        "SELECT id FROM ferrex.series
         WHERE library_id = $1 AND tmdb_id = $2 FOR UPDATE",
        library,
        number(tmdb_id)?,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let is_elsewhere = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT FROM ferrex.series WHERE tmdb_id = $1 AND id <> $2
        ) AS "elsewhere!"
        "#,
        number(old.tmdb_id)?,
        old.id,
    )
    .fetch_one(&mut **tx)
    .await?;
    carried::lock_accounts(tx).await?;

    let (held, others): (Vec<_>, Vec<_>) = held(tx, old.id)
        .await?
        .into_iter()
        .partition(|one| one.path.starts_with(&below));
    let stays = others.iter().any(|one| one.is_available);
    let mut retitling = Retitling {
        found,
        library,
        old,
        id: match known {
            Some(id) => id,
            None if !stays => old.id,
            None => id_for(tx, found, &chosen).await?,
        },
        episodes: found
            .seasons
            .iter()
            .flat_map(|season| &season.episodes)
            .map(|one| ((one.season_number, one.episode_number), one))
            .collect(),
        elsewhere: others
            .iter()
            .filter(|one| one.is_available)
            .map(|one| one.episode)
            .collect(),
        seasons: HashMap::new(),
        moves: Vec::new(),
    };
    if known.is_none() {
        retitling.store_series(tx).await?;
    }
    let (going, lost) = retitling.sort(&held);
    retitling.move_episodes(tx, &held, &going).await?;
    let Retitling { id, moves, .. } = retitling;
    let seasons = sqlx::query!(
        r#"
        SELECT season.id AS "old!", same.id AS "new!"
        FROM ferrex.season_references season
        JOIN ferrex.season_references same USING (season_number)
        WHERE season.series_id = $1 AND same.series_id = $2
          AND season.id <> same.id
        "#,
        old.id,
        id,
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut left = lost.clone();
    if id != old.id {
        left.extend(going);
    }
    leave(tx, old.id, &left).await?;
    remove_files(tx, &lost).await?;
    let change = Change {
        old,
        new: id,
        library,
        seasons: seasons.into_iter().map(|row| (row.old, row.new)).collect(),
        moves,
        stays,
        is_elsewhere,
    };
    change.carry(tx, Some(&chosen)).await?;
    if !stays && id != old.id {
        sqlx::query!("DELETE FROM ferrex.series WHERE id = $1", old.id)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query!(
        r#"
        UPDATE ferrex.series_scan_state
        SET series_id = $3, status = 'resolved', resolved_at = now(),
            failed_at = NULL, failure_reason = NULL, updated_at = now()
        WHERE library_id = $1 AND series_root_path = $2
        "#,
        library,
        found.folder,
        id,
    )
    .execute(&mut **tx)
    .await?;
    // The next scan completes the episodes.
    let mut paths: Vec<_> = held.into_iter().map(|one| one.path).collect();
    paths.push(found.folder.to_owned());
    look_again(tx, library, &paths).await?;
    Ok(SeriesID(id))
}

/// Takes folders of series out of the library, because nobody knows any more
/// what they are.
pub(crate) async fn take_away(
    tx: &mut Tx<'_>,
    library: Uuid,
    folders: &[String],
) -> Result<()> {
    for folder in folders {
        lock_files(tx, library, &format!("{folder}/")).await?;
    }
    lock_catalog(tx).await?;
    for folder in folders {
        take_one_away(tx, library, folder).await?;
    }
    Ok(())
}

async fn take_one_away(
    tx: &mut Tx<'_>,
    library: Uuid,
    folder: &str,
) -> Result<()> {
    let below = format!("{folder}/");
    if let Some(old) = series_of(tx, library, folder).await? {
        let held = held(tx, old.id).await?.into_iter();
        let (held, others): (Vec<_>, Vec<_>) =
            held.partition(|one| one.path.starts_with(&below));
        let files: Vec<_> = held.iter().map(|one| one.file).collect();
        leave(tx, old.id, &files).await?;
        remove_files(tx, &files).await?;
        if others.is_empty() {
            sqlx::query!("DELETE FROM ferrex.series WHERE id = $1", old.id)
                .execute(&mut **tx)
                .await?;
        }
    }
    sqlx::query!(
        r#"
        UPDATE ferrex.series_scan_state
        SET series_id = NULL, status = 'failed', resolved_at = NULL,
            failed_at = now(), failure_reason = 'media_match_not_found',
            updated_at = now()
        WHERE library_id = $1 AND series_root_path = $2
        "#,
        library,
        folder,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Takes files out of the library that are no episodes after all.
pub(crate) async fn take_files_away(
    tx: &mut Tx<'_>,
    library: Uuid,
    paths: &[String],
) -> Result<()> {
    let files = sqlx::query_scalar!(
        "SELECT id FROM ferrex.media_files
         WHERE library_id = $1 AND file_path = ANY($2)
         ORDER BY id FOR UPDATE",
        library,
        paths,
    )
    .fetch_all(&mut **tx)
    .await?;
    lock_catalog(tx).await?;
    let series = sqlx::query_scalar!(
        r#"
        SELECT DISTINCT episode.series_id
        FROM ferrex.episode_references episode
        LEFT JOIN ferrex.episode_file_memberships member
          ON member.episode_id = episode.id
        WHERE episode.file_id = ANY($1) OR member.file_id = ANY($1)
        "#,
        &files,
    )
    .fetch_all(&mut **tx)
    .await?;
    for series in series {
        leave(tx, series, &files).await?;
    }
    remove_files(tx, &files).await
}

/// Locks the files of a folder. The catalog comes after them, as for films.
async fn lock_files(tx: &mut Tx<'_>, library: Uuid, below: &str) -> Result<()> {
    sqlx::query!(
        "SELECT id FROM ferrex.media_files
         WHERE library_id = $1 AND media_type = 'episode'
           AND starts_with(file_path, $2)
         ORDER BY id FOR UPDATE",
        library,
        below,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(())
}

/// Takes files out of a series. Episodes and seasons without any go with them.
async fn leave(tx: &mut Tx<'_>, series: Uuid, files: &[Uuid]) -> Result<()> {
    // An episode with another file goes by that one.
    sqlx::query!(
        r#"
        UPDATE ferrex.episode_references episode
        SET file_id = other.file_id
        FROM (
            SELECT DISTINCT ON (member.episode_id)
                   member.episode_id, member.file_id
            FROM ferrex.episode_file_memberships member
            JOIN ferrex.media_files file ON file.id = member.file_id
            WHERE member.file_id <> ALL($2)
              AND member.episode_id IN (
                  SELECT id
                  FROM ferrex.episode_references
                  WHERE series_id = $1 AND file_id = ANY($2)
              )
            ORDER BY member.episode_id, file.is_available DESC,
                     file.origin_id IS NOT NULL, member.file_id
        ) other
        WHERE episode.series_id = $1 AND episode.file_id = ANY($2)
          AND other.episode_id = episode.id
        "#,
        series,
        files,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "DELETE FROM ferrex.episode_references
         WHERE series_id = $1 AND file_id = ANY($2)",
        series,
        files,
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        r#"
        DELETE FROM ferrex.season_references season
        WHERE season.series_id = $1
          AND NOT EXISTS (
              SELECT
              FROM ferrex.episode_references episode
              WHERE episode.season_id = season.id
          )
        "#,
        series,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The series that a folder has.
async fn series_of(
    tx: &mut Tx<'_>,
    library: Uuid,
    folder: &str,
) -> Result<Option<Was>> {
    let series = sqlx::query!(
        r#"
        SELECT series.id, series.tmdb_id AS "tmdb_id!"
        FROM ferrex.series_scan_state folder
        JOIN ferrex.series ON series.id = folder.series_id
        WHERE folder.library_id = $1 AND folder.series_root_path = $2
          AND series.tmdb_id IS NOT NULL
        FOR UPDATE OF series
        "#,
        library,
        folder,
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(series.map(|row| Was {
        id: row.id,
        tmdb_id: row.tmdb_id.unsigned_abs(),
    }))
}

/// Every episode of a series with every file that it is in.
async fn held(tx: &mut Tx<'_>, series: Uuid) -> Result<Vec<Held>> {
    Ok(sqlx::query_as!(
        Held,
        r#"
        SELECT episode.id AS episode, episode.season_id,
               episode.season_number AS season,
               episode.episode_number AS number, file.id AS file,
               file.file_path AS path, file.is_available,
               file.missing_since IS NOT NULL
                   AND ferrex.place_in(file.library_id, file.file_path)
                       = file.file_path AS "is_leaving!",
               file.media_id = episode.id AS "is_first!",
               copy.source AS "source?",
               (about.episode_id IS NOT NULL AND coalesce(about.tmdb_id,0)=0) AS "is_local!"
        FROM ferrex.episode_references episode
        CROSS JOIN LATERAL (
            SELECT member.file_id, member.source
            FROM ferrex.episode_file_memberships member
            WHERE member.episode_id = episode.id
            UNION ALL
            -- Older servers did not write down more than this.
            SELECT episode.file_id, NULL
            WHERE NOT EXISTS (
                SELECT
                FROM ferrex.episode_file_memberships member
                WHERE member.episode_id = episode.id
                  AND member.file_id = episode.file_id
            )
        ) copy
        JOIN ferrex.media_files file ON file.id = copy.file_id
        LEFT JOIN ferrex.episode_metadata about ON about.episode_id = episode.id
        WHERE episode.series_id = $1
        ORDER BY episode.season_number, episode.episode_number, file.id
        "#,
        series,
    )
    .fetch_all(&mut **tx)
    .await?)
}

/// The id for a series that the library does not have yet. One that comes back
/// gets the id that it had.
async fn id_for(
    tx: &mut Tx<'_>,
    found: &FoundSeries<'_>,
    chosen: &Chosen,
) -> Result<Uuid> {
    let new = found.series.id.to_uuid();
    let Some((_, was)) = chosen.back() else {
        return Ok(new);
    };
    let is_taken = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (SELECT FROM ferrex.series WHERE id = $1) AS "taken!"
        "#,
        was.id,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(if is_taken { new } else { was.id })
}

/// Whether a file says the season and the number of its episodes, so that they
/// are the same in every series.
fn is_numbered(held: &Held) -> bool {
    #[derive(Deserialize)]
    struct Source {
        address: EpisodeAddress,
        order: String,
        sidecar: Option<Sidecar>,
    }

    #[derive(Deserialize)]
    struct Sidecar {
        tmdb_id: Option<u64>,
        imdb_id: Option<String>,
        tvdb_id: Option<u64>,
        season_tmdb_id: Option<u64>,
    }

    let address = match &held.source {
        Some(source) => {
            let Ok(source) = Source::deserialize(source) else {
                return false;
            };
            let names_episode = source.sidecar.is_some_and(|one| {
                one.tmdb_id.is_some()
                    || one.imdb_id.is_some()
                    || one.tvdb_id.is_some()
                    || one.season_tmdb_id.is_some()
            });
            if names_episode || source.order != "tmdb-aired" {
                return false;
            }
            Some(source.address)
        }
        None => EpisodeAddress::from_path(Path::new(&held.path)),
    };
    let (season, number) = (held.season, held.number);
    matches!(
        address,
        Some(EpisodeAddress::Numbered { season: said, first, last })
            if i32::from(said) == i32::from(season)
                && (i32::from(first)..=i32::from(last))
                    .contains(&i32::from(number))
    )
}

struct Retitling<'a> {
    found: &'a FoundSeries<'a>,
    library: Uuid,
    old: Was,
    /// The series that has the title now.
    id: Uuid,
    episodes: HashMap<(u16, u16), &'a EpisodeDetails>,
    /// Episodes of the old series that are in other folders, too.
    elsewhere: HashSet<Uuid>,
    /// The seasons of the new one, as far as they were needed.
    seasons: HashMap<i16, Uuid>,
    moves: Vec<Move>,
}

impl<'a> Retitling<'a> {
    fn is_same(&self) -> bool {
        self.id == self.old.id
    }

    async fn store_series(&self, tx: &mut Tx<'_>) -> Result<()> {
        let series = self.found.series;
        if self.is_same() {
            sqlx::query!(
                "UPDATE ferrex.series SET tmdb_id = $2 WHERE id = $1",
                self.id,
                number(series.tmdb_id)?,
            )
            .execute(&mut **tx)
            .await?;
        }
        upsert_series(tx, series, self.id).await?;
        persist_series_metadata(tx, self.id, series.tmdb_id, &series.details)
            .await
    }

    fn details(&self, held: &Held) -> Option<&'a EpisodeDetails> {
        let season = u16::try_from(held.season).ok()?;
        let number = u16::try_from(held.number).ok()?;
        self.episodes.get(&(season, number)).copied()
    }

    /// Files whose episodes the other series has as well, and all others.
    fn sort(&self, held: &[Held]) -> (Vec<Uuid>, Vec<Uuid>) {
        let lost = held.iter().filter(|one| {
            let is_there =
                one.is_local || is_numbered(one) && self.details(one).is_some();
            !is_there
        });
        let lost: BTreeSet<_> = lost.map(|one| one.file).collect();
        let all: BTreeSet<_> = held.iter().map(|one| one.file).collect();
        all.into_iter().partition(|file| !lost.contains(file))
    }

    async fn move_episodes(
        &mut self,
        tx: &mut Tx<'_>,
        held: &[Held],
        going: &[Uuid],
    ) -> Result<()> {
        let mut episodes: BTreeMap<_, Vec<&Held>> = BTreeMap::new();
        for one in held.iter().filter(|one| going.contains(&one.file)) {
            episodes
                .entry((one.season, one.number))
                .or_default()
                .push(one);
        }
        for files in episodes.into_values() {
            let one = files[0];
            let season = self.season(tx, one).await?;
            let into = self.move_episode(tx, season, &files).await?;
            if let Some(details) = self.details(one).filter(|_| {
                // It has them already if it was there before.
                !one.is_local && into.is_new
            }) {
                let tmdb_id = self.found.series.tmdb_id;
                persist_episode_metadata(tx, into.id, tmdb_id, details).await?;
            }
            self.moves.push(Move {
                from: one.watchable(one.episode, self.old.tmdb_id),
                into: one.watchable(into.id, self.found.series.tmdb_id),
            });
        }
        Ok(())
    }

    /// The season that an episode belongs to in the other series.
    async fn season(&mut self, tx: &mut Tx<'_>, one: &Held) -> Result<Uuid> {
        if let Some(id) = self.seasons.get(&one.season) {
            return Ok(*id);
        }
        let tmdb_id = self.found.series.tmdb_id;
        let known = sqlx::query_scalar!(
            "SELECT id FROM ferrex.season_references
             WHERE series_id = $1 AND season_number = $2",
            self.id,
            one.season,
        )
        .fetch_optional(&mut **tx)
        .await?;
        let is_new = known.is_none();
        let id = match known {
            Some(id) => id,
            None => {
                sqlx::query_scalar!(
                    r#"
                    INSERT INTO ferrex.season_references (
                        id, season_number, series_id, library_id,
                        tmdb_series_id, created_at
                    )
                    VALUES (uuidv7(), $1, $2, $3, $4, now())
                    RETURNING id
                    "#,
                    one.season,
                    self.id,
                    self.library,
                    number(tmdb_id)?,
                )
                .fetch_one(&mut **tx)
                .await?
            }
        };
        if self.is_same() {
            sqlx::query!(
                "UPDATE ferrex.season_references
                 SET tmdb_series_id = $2, theme_color = NULL WHERE id = $1",
                id,
                number(tmdb_id)?,
            )
            .execute(&mut **tx)
            .await?;
        }
        let mut seasons = self.found.seasons.iter();
        let details = seasons.find(|found| {
            i32::from(found.details.season_number) == i32::from(one.season)
        });
        // Only a season with nothing but local episodes has none.
        let local = SeasonDetails {
            name: "Specials".into(),
            ..SeasonDetails::default()
        };
        match details {
            Some(FoundSeason { details, .. }) if is_new || self.is_same() => {
                persist_season_metadata(tx, id, tmdb_id, details).await?;
            }
            None if is_new => {
                persist_season_metadata(tx, id, tmdb_id, &local).await?;
            }
            _ => {}
        }
        self.seasons.insert(one.season, id);
        Ok(id)
    }

    /// Moves an episode with those of its files that are in the folder.
    async fn move_episode(
        &self,
        tx: &mut Tx<'_>,
        season: Uuid,
        files: &[&Held],
    ) -> Result<Moved> {
        let one = files[0];
        let tmdb_id = number(self.found.series.tmdb_id)?;
        let known = if self.is_same() {
            None
        } else {
            sqlx::query_scalar!(
                "SELECT id FROM ferrex.episode_references
                 WHERE series_id = $1 AND season_number = $2
                   AND episode_number = $3",
                self.id,
                one.season,
                one.number,
            )
            .fetch_optional(&mut **tx)
            .await?
        };
        let all: Vec<_> = files.iter().map(|held| held.file).collect();
        if known.is_none() && !self.elsewhere.contains(&one.episode) {
            // The file it goes by can be one that leaves the library.
            sqlx::query!(
                r#"
                WITH local AS (
                    UPDATE ferrex.local_episode_keys
                    SET series_id = $2
                    WHERE episode_id = $1 AND series_id <> $2
                )
                UPDATE ferrex.episode_references
                SET series_id = $2, season_id = $3, tmdb_series_id = $4,
                    file_id = CASE WHEN file_id = ANY($5) THEN file_id
                              ELSE $6 END,
                    updated_at = now()
                WHERE id = $1
                "#,
                one.episode,
                self.id,
                season,
                tmdb_id,
                &all,
                one.file,
            )
            .execute(&mut **tx)
            .await?;
            return Ok(Moved {
                id: one.episode,
                is_new: true,
            });
        }
        let id = match known {
            Some(id) => id,
            None => {
                sqlx::query_scalar!(
                    r#"
                    INSERT INTO ferrex.episode_references (
                        id, season_id, series_id, tmdb_series_id,
                        episode_number, season_number, file_id
                    )
                    VALUES (uuidv7(), $1, $2, $3, $4, $5, $6)
                    RETURNING id
                    "#,
                    season,
                    self.id,
                    tmdb_id,
                    one.number,
                    one.season,
                    one.file,
                )
                .fetch_one(&mut **tx)
                .await?
            }
        };
        sqlx::query!(
            r#"
            WITH gone AS (
                DELETE FROM ferrex.episode_file_memberships
                WHERE episode_id = $1 AND file_id = ANY($3)
                RETURNING file_id, position, source
            )
            INSERT INTO ferrex.episode_file_memberships
                (file_id, episode_id, position, source)
            SELECT file.id, $2, COALESCE(gone.position, 0), gone.source
            FROM unnest($3::uuid[]) AS file(id)
            LEFT JOIN gone ON gone.file_id = file.id
            ON CONFLICT (file_id, episode_id) DO NOTHING
            "#,
            one.episode,
            id,
            &all,
        )
        .execute(&mut **tx)
        .await?;
        let first = files.iter().filter(|held| held.is_first);
        let first: Vec<_> = first.map(|held| held.file).collect();
        set_media(tx, &first, id, self.library).await?;
        Ok(Moved {
            id,
            is_new: known.is_none(),
        })
    }
}

struct Moved {
    id: Uuid,
    /// The other series did not have it.
    is_new: bool,
}

/// An episode file that was in another library or under another series until
/// now.
pub(crate) struct Arrival {
    file: Uuid,
    /// The series there, and the episodes of it that are in this file.
    old: Was,
    /// When that series was new.
    added: DateTime<Utc>,
    episodes: Vec<Held>,
    /// Episodes of that series that are in other files, too.
    stay: HashSet<Uuid>,
    /// Another library can have that series as well.
    is_elsewhere: bool,
    /// It is an entry of an origin.
    is_remote: bool,
}

/// Takes an episode file out of another library that has none of its folders
/// any more, and a file of an origin out of a series that it is not from.
/// `series` is where it goes. This comes before it is stored, and
/// [`Arrival::finish`] comes after that.
pub(crate) async fn take_over(
    tx: &mut Tx<'_>,
    library: Uuid,
    series: Option<Uuid>,
    path: &str,
) -> Result<Option<Arrival>> {
    let file = sqlx::query!(
        r#"
        SELECT file.id, file.library_id, file.origin_id,
               episode.series_id AS "series?"
        FROM ferrex.media_files file
        LEFT JOIN ferrex.episode_references episode
          ON episode.id = file.media_id
        WHERE file.file_path = $2
          AND CASE WHEN file.library_id = $1
              THEN file.origin_id IS NOT NULL AND episode.series_id <> $3
              ELSE ferrex.place_in(file.library_id, $2) = $2 END
        "#,
        library,
        path,
        series,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(file) = file else { return Ok(None) };
    let Some(series) = file.series else {
        // It was a film there, and nothing about that is true for an episode.
        film::take_away(tx, file.library_id, &[path.to_owned()]).await?;
        remove_files(tx, &[file.id]).await?;
        return Ok(None);
    };
    sqlx::query!(
        "SELECT id FROM ferrex.media_files
         WHERE id IN (
             SELECT other.file_id
             FROM ferrex.episode_file_memberships own
             JOIN ferrex.episode_file_memberships other USING (episode_id)
             WHERE own.file_id = $1
         )
         ORDER BY id FOR UPDATE",
        file.id,
    )
    .fetch_all(&mut **tx)
    .await?;
    lock_catalog(tx).await?;
    let known = sqlx::query!(
        r#"
        SELECT COALESCE(tmdb_id, 0) AS "tmdb_id!", discovered_at
        FROM ferrex.series
        WHERE id = $1
        FOR UPDATE
        "#,
        series,
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(changed)?;
    if known.tmdb_id == 0 {
        // A local title has no provider aliases to carry between libraries.
        return Err(changed());
    }
    let old = Was {
        id: series,
        tmdb_id: known.tmdb_id.unsigned_abs(),
    };
    let is_elsewhere = sqlx::query_scalar!(
        r#"
        SELECT $1::uuid <> $2::uuid OR EXISTS (
            SELECT FROM ferrex.series WHERE tmdb_id = $3 AND id <> $4
        ) AS "elsewhere!"
        "#,
        file.library_id,
        library,
        known.tmdb_id,
        series,
    )
    .fetch_one(&mut **tx)
    .await?;
    carried::lock_accounts(tx).await?;
    let (episodes, others): (Vec<_>, Vec<_>) = held(tx, series)
        .await?
        .into_iter()
        .partition(|one| one.file == file.id);
    if episodes.is_empty() {
        return Err(changed());
    }
    leave(tx, series, &[file.id]).await?;
    sqlx::query!(
        "DELETE FROM ferrex.episode_file_memberships WHERE file_id = $1",
        file.id,
    )
    .execute(&mut **tx)
    .await?;
    if others.is_empty() {
        sqlx::query!(
            r#"
            WITH series AS (DELETE FROM ferrex.series WHERE id = $1),
            decisions AS (
                DELETE FROM ferrex.match_decisions
                WHERE media_id = $1 AND library_id = $2
            )
            DELETE FROM ferrex.series_scan_state WHERE series_id = $1
            "#,
            series,
            file.library_id,
        )
        .execute(&mut **tx)
        .await?;
    }
    // Inside one library only an entry that was wrong gets here. Every other
    // file, even one that is gone, is still of the old series.
    let was_wrong = file.library_id == library;
    let stay = others
        .iter()
        .filter(|one| was_wrong || one.is_available && !one.is_leaving);
    Ok(Some(Arrival {
        file: file.id,
        old,
        added: known.discovered_at,
        episodes,
        stay: stay.map(|one| one.episode).collect(),
        is_elsewhere,
        is_remote: file.origin_id.is_some(),
    }))
}

impl Arrival {
    /// Takes everything about the episodes along to those that were stored.
    /// With the last ones goes what is about the series itself.
    pub(crate) async fn finish(
        self,
        tx: &mut Tx<'_>,
        stored: &[EpisodeReference],
        ids: &[EpisodeID],
    ) -> Result<()> {
        let library = stored[0].library_id.to_uuid();
        let tmdb_id = stored[0].tmdb_series_id;
        set_media(tx, &[self.file], ids[0].to_uuid(), library).await?;
        let (mut seasons, mut moves) = (Vec::new(), Vec::new());
        for (episode, id) in stored.iter().zip(ids) {
            let into = Watchable::episode(
                id.to_uuid(),
                tmdb_id,
                episode.season_number.value(),
                episode.episode_number.value(),
            );
            let mut all = self.episodes.iter();
            let same =
                all.find(|one| one.watchable(into.id(), tmdb_id) == into);
            if let Some(one) = same {
                let from = one.watchable(one.episode, self.old.tmdb_id);
                moves.push(Move { from, into });
                seasons.push((one.season_id, episode.season_id.to_uuid()));
            }
        }
        if self.is_remote && tmdb_id != self.old.tmdb_id {
            // Somebody was wrong about this entry. Where there is another file
            // of what it was taken for, nobody can say which of them people
            // have seen, so that stays with the old one.
            moves.retain(|one: &Move| {
                !self.is_elsewhere && !self.stay.contains(&one.from.id())
            });
        }
        // What people watched is known by the number at TMDB as well. If that
        // is another one now, it can still count in a third library.
        let (copied, moved): (Vec<_>, Vec<_>) =
            moves.iter().copied().partition(|one| {
                (tmdb_id != self.old.tmdb_id && self.is_elsewhere)
                    || self.stay.contains(&one.from.id())
            });
        let change = Change {
            old: self.old,
            new: stored[0].series_id.to_uuid(),
            library,
            seasons,
            moves,
            stays: !self.stay.is_empty(),
            is_elsewhere: false,
        };
        change.change_collections(tx).await?;
        change.change_history(tx).await?;
        // It is not new, it only was somewhere else.
        sqlx::query!(
            "UPDATE ferrex.series SET discovered_at = $2
             WHERE id = $1 AND discovered_at > $2",
            change.new,
            self.added,
        )
        .execute(&mut **tx)
        .await?;
        for (moves, stays) in [(moved, false), (copied, true)] {
            if !moves.is_empty() {
                carried::carry(tx, &moves, stays).await?;
            }
        }
        Ok(())
    }
}
