//! What people decided about titles that Ferrex had wrong or was unsure of.

pub mod attachments;

use std::{
    cmp::Reverse, collections::BTreeMap, ffi::OsStr, path::Path,
    slice::from_ref,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{
    match_decisions::decision_from,
    retitled::{film, series},
    watch_status::carried::Carried,
};
use crate::{
    domain::scan::{
        actors::provider::{
            decision::Decision, evidence::Subject, identity_evidence::name_says,
        },
        orchestration::problem::{FileStamp, Ignored, IgnoredFile},
    },
    error::{MediaError, Result},
    types::LibraryId,
};

#[derive(Clone, Debug)]
pub struct MatchVerdicts {
    pool: PgPool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// It is this title.
    Choose,
    /// The title that it had is right.
    Confirm,
    /// Publish the reviewed path and title without making an external claim.
    Local,
    /// Nobody needs to hear of it again.
    Ignore,
    /// It is a trailer, and none of the films.
    Trailer,
}

/// A title at TMDB, and what people call it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChosenTitle {
    pub tmdb_id: u64,
    pub name: String,
    pub year: Option<u16>,
}

/// What somebody decided about a file or a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptVerdict {
    pub id: Uuid,
    pub library_id: LibraryId,
    pub path: String,
    pub verdict: Verdict,
    pub title: Option<(Subject, ChosenTitle)>,
    /// The title at TMDB that it had then, also if somebody only ignored it.
    pub was: Option<u64>,
    pub before: Option<Before>,
    pub by: Option<Uuid>,
    pub at: DateTime<Utc>,
}

impl KeptVerdict {
    /// What it is about.
    pub fn place(&self) -> Place {
        let subject = match self.verdict {
            // Only a file among films can be one, also if no film fitted it.
            Verdict::Trailer => Some(Subject::Film),
            Verdict::Local => {
                self.decision_before(&self.path).map(|one| one.subject)
            }
            _ => self.title.as_ref().map(|(subject, _)| *subject),
        };
        Place {
            id: self.id,
            library_id: self.library_id,
            path: self.path.clone(),
            subject,
        }
    }

    /// Whether somebody has begun to take it back.
    pub fn goes_back(&self) -> bool {
        self.before.as_ref().is_some_and(|before| before.goes_back)
    }

    /// What was known about something that this counts for.
    fn known(&self, path: &str) -> Option<&Before> {
        let before = self.before.as_ref()?;
        let other = before.others.get(path);
        other.or_else(|| (path == self.path).then_some(before))
    }

    /// The number of the title that something had before.
    pub fn title_before(&self, path: &str) -> Option<u64> {
        let before = self.before.as_ref();
        before.map_or(self.was, |before| before.title_of(path, self.was))
    }

    /// What Ferrex had made of something before somebody decided.
    pub fn decision_before(&self, path: &str) -> Option<Decision> {
        decision_from(self.known(path)?.decision.clone()?).ok()
    }
}

/// Something that has a title, or should have one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Place {
    /// Its name in addresses, which stays the same.
    pub id: Uuid,
    pub library_id: LibraryId,
    pub path: String,
    /// Nothing for what has no title of its own, such as an episode.
    pub subject: Option<Subject>,
}

/// What it takes to go back. If somebody ignores a file or calls it a trailer,
/// whatever was said about it before is kept beside this as `said`, and only
/// the database reads that.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Before {
    /// The film or the series that it was in the library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Was>,
    /// The decision about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision: Option<Value>,
    /// Problems that somebody ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    problems: Vec<Uuid>,
    /// What another title took over from this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) taken: Option<Taken>,
    /// The same about everything else that the decision counts for, by path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    others: BTreeMap<String, Before>,
    /// Somebody takes the decision back, so that everything gets the title
    /// that it had. This is only true until that is done.
    #[serde(default, skip_serializing)]
    goes_back: bool,
}

/// A film or a series as it was.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Was {
    pub id: Uuid,
    pub tmdb_id: u64,
}

impl Before {
    /// The number of the title that something had. What the library did not
    /// have then would have got the same as the one that was decided about.
    fn title_of(&self, path: &str, was: Option<u64>) -> Option<u64> {
        match self.others.get(path) {
            Some(other) => other.title.map(|title| title.tmdb_id),
            None => was,
        }
    }

    /// Whether nobody knew the file, as if it was new. That is how a trailer
    /// is before somebody says which film it is.
    fn says_nothing(&self) -> bool {
        self.title.is_none() && self.decision.is_none()
    }

    /// Whether somebody had chosen the title already, so that nobody had to
    /// decide about it.
    fn is_settled(&self) -> bool {
        let decision = self.decision.as_ref();
        decision.is_some_and(|decision| decision["how"] == "correction")
    }
}

/// What a title took over from the one that it replaced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Taken {
    pub at: DateTime<Utc>,
    pub watched: Carried,
    /// Entries in collections that are about something else now, and those that
    /// went because it was there already. These say in `now` what it is.
    #[serde(default)]
    pub renamed: Vec<Uuid>,
    #[serde(default)]
    pub removed: Vec<Value>,
    /// Entries in the history.
    #[serde(default)]
    pub history: Vec<Uuid>,
}

/// A title that somebody chose, for whoever is about to store one.
pub(crate) struct Chosen {
    /// The decision.
    id: Uuid,
    library: Uuid,
    place: String,
    /// What gets the title, unless it is what somebody decided about.
    other: Option<String>,
    /// Nothing for what goes back to having no title.
    pub(super) tmdb_id: Option<u64>,
    /// What this one was, and not what somebody decided about.
    before: Before,
    goes_back: bool,
}

impl MatchVerdicts {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<KeptVerdict>> {
        sqlx::query_as!(
            VerdictRow,
            r#"
            SELECT id AS "id!", library_id, path, verdict, subject, tmdb_id,
                   title, year, was, before, decided_by, decided_at
            FROM ferrex.match_verdicts
            WHERE id = $1
            "#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?
        .map(KeptVerdict::try_from)
        .transpose()
    }

    /// What somebody decided about these.
    pub async fn of(&self, ids: &[Uuid]) -> Result<Vec<KeptVerdict>> {
        sqlx::query_as!(
            VerdictRow,
            r#"
            SELECT id AS "id!", library_id, path, verdict, subject, tmdb_id,
                   title, year, was, before, decided_by, decided_at
            FROM ferrex.match_verdicts
            WHERE id = ANY($1)
            "#,
            ids,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(KeptVerdict::try_from)
        .collect()
    }

    /// Notes that a file or a folder has this title. A film or series that it
    /// has already changes only when it is stored the next time. If it had no
    /// title before somebody chose the first one, the way back stays the same.
    /// Nobody has to decide about other versions of the film then, or about
    /// the same thing on another disk. Another decision about one of these
    /// versions is about that one only.
    pub async fn choose(
        &self,
        library_id: LibraryId,
        subject: Subject,
        path: &str,
        verdict: Verdict,
        title: &ChosenTitle,
        by: impl Into<Option<Uuid>>,
    ) -> Result<()> {
        let by: Option<Uuid> = by.into();
        let library = library_id.to_uuid();
        let mut tx = self.pool.begin().await?;
        let says = shared_name(&mut tx, library, subject, path).await?;
        let others = others_of(&mut tx, library, subject, path).await?;
        let others = paths_of(&others);
        let all = [others.as_slice(), &[path.to_owned()]].concat();
        hold_files(&mut tx, library, &all).await?;
        let mut before = known_of(&mut tx, library, subject, path).await?;
        for path in &others {
            let known = known_of(&mut tx, library, subject, path).await?;
            before.others.insert(path.clone(), known);
        }
        let was = before.title.map(|was| number(was.tmdb_id)).transpose()?;
        let (settled, again) = if verdict == Verdict::Confirm {
            (&all, &others)
        } else {
            (&others, &all)
        };
        sqlx::query!(
            r#"
            UPDATE ferrex.match_decisions
            SET how = 'correction', grade = 'sure', reasons = '{}',
                waits_since = NULL
            WHERE chosen IS NOT NULL AND id IN (
                SELECT ferrex.place_id($1, version.path)
                FROM unnest($2::text[]) AS version(path)
            )
            "#,
            library,
            settled,
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            r#"
            INSERT INTO ferrex.match_verdicts AS known (
                library_id, place, path, verdict, tmdb_id, title, year, says,
                was, before, decided_by, subject
            )
            VALUES (
                $1, ferrex.place_in($1, $2), $2, $3, $4, $5, $6, $7, $8, $9,
                $10, $11
            )
            ON CONFLICT (library_id, place) DO UPDATE
            SET path = EXCLUDED.path, verdict = EXCLUDED.verdict,
                subject = EXCLUDED.subject, tmdb_id = EXCLUDED.tmdb_id,
                title = EXCLUDED.title,
                year = EXCLUDED.year, says = EXCLUDED.says,
                file_size = NULL, file_modified = NULL,
                was = CASE WHEN known.verdict = 'choose' THEN known.was
                      ELSE EXCLUDED.was END,
                before = CASE WHEN known.verdict = 'choose'
                         THEN known.before - 'goes_back'
                         ELSE EXCLUDED.before END,
                decided_by = EXCLUDED.decided_by, decided_at = now()
            "#,
            library,
            path,
            verdict.word(),
            number(title.tmdb_id)?,
            title.name,
            title.year.map(i32::from),
            says,
            was,
            serde_json::to_value(&before)?,
            by,
            subject_word(subject),
        )
        .execute(&mut *tx)
        .await?;
        look_again(&mut tx, library, again).await?;
        tx.commit().await?;
        Ok(())
    }

    /// What somebody decided about this, or about the same file or folder on
    /// another disk of the library.
    pub async fn about(&self, place: &Place) -> Result<Option<KeptVerdict>> {
        sqlx::query_as!(
            VerdictRow,
            r#"
            SELECT id AS "id!", library_id, path, verdict, subject, tmdb_id,
                   title, year, was, before, decided_by, decided_at
            FROM ferrex.match_verdicts
            WHERE id = $1
               OR library_id = $2 AND place = ferrex.place_in($2, $3)
            ORDER BY id = $1 DESC
            LIMIT 1
            "#,
            place.id,
            place.library_id.to_uuid(),
            place.path,
        )
        .fetch_optional(&self.pool)
        .await?
        .map(KeptVerdict::try_from)
        .transpose()
    }

    /// A name for this that is the same for everything that one decision
    /// would count for: the file or folder on other disks of the library, and
    /// versions of a film beside it. Others can have the same name.
    pub async fn scope(&self, place: &Place) -> Result<String> {
        let library = place.library_id.to_uuid();
        let here = sqlx::query_scalar!(
            r#"SELECT ferrex.place_in($1, $2) AS "place!""#,
            library,
            place.path,
        )
        .fetch_one(&self.pool)
        .await?;
        let (folder, name) =
            here.rsplit_once('/').unwrap_or(("", here.as_str()));
        // Not everything says whether it is a film.
        let says = says(Subject::Film, name);
        let name = says.as_deref().unwrap_or(name);
        Ok(format!("{library}/{folder}/{name}"))
    }

    /// Everything that a decision counts for, in the order in which it gets
    /// back the title that it had. What changed last goes first, so that
    /// everything is as it was after each of these changes.
    pub async fn counts_for(&self, said: &KeptVerdict) -> Result<Vec<Place>> {
        let Some((subject, _)) = said.title else {
            return Ok(Vec::new());
        };
        let mut connection = self.pool.acquire().await?;
        let library = said.library_id.to_uuid();
        let others =
            others_of(&mut connection, library, subject, &said.path).await?;
        let mut all = vec![said.place()];
        for other in others {
            let path = &other.path;
            let chosen =
                chosen_on(&mut connection, library, subject, path).await?;
            // Another decision can have been made about a version since.
            if chosen.is_some_and(|chosen| chosen.id == said.id) {
                all.push(other);
            }
        }
        all.sort_by_key(|place| {
            let known = said.known(&place.path);
            let taken = known.and_then(|known| known.taken.as_ref());
            Reverse(taken.map(|taken| taken.at))
        });
        Ok(all)
    }

    /// The title that somebody chose for this, or for another version of the
    /// same film.
    pub async fn chosen(&self, place: &Place) -> Result<Option<u64>> {
        let Some(subject) = place.subject else {
            return Ok(None);
        };
        let mut connection = self.pool.acquire().await?;
        let library = place.library_id.to_uuid();
        let chosen =
            chosen_on(&mut connection, library, subject, &place.path).await?;
        Ok(chosen.and_then(|chosen| chosen.tmdb_id))
    }

    /// Whether something still has another title than the one that somebody
    /// chose for it, or that it gets back. A trailer never has one.
    pub async fn is_behind(&self, place: &Place) -> Result<bool> {
        let Some(chosen) = self.chosen(place).await? else {
            return Ok(false);
        };
        if let Some(now) = self.title_now(place).await? {
            return Ok(now.tmdb_id != chosen);
        }
        let is_trailer = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT
                FROM ferrex.media_files file
                JOIN ferrex.trailers kept ON kept.file_id = file.id
                WHERE file.library_id = $1 AND file.file_path = $2
            ) AS "is_trailer!"
            "#,
            place.library_id.to_uuid(),
            place.path,
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(!is_trailer)
    }

    /// Notes that nobody wants to hear of a file or a folder, unless the file
    /// changes. Its title stays as it is, and is noted for later scans.
    pub async fn ignore(
        &self,
        library_id: LibraryId,
        path: &str,
        stamp: Option<FileStamp>,
        by: impl Into<Option<Uuid>>,
    ) -> Result<()> {
        let by: Option<Uuid> = by.into();
        let library = library_id.to_uuid();
        let mut tx = self.pool.begin().await?;
        let problems = sqlx::query_scalar!(
            r#"
            WITH open AS (
                SELECT id
                FROM ferrex.media_problems
                WHERE library_id = $1 AND resolved_at IS NULL
                  AND path IN (
                      SELECT ferrex.paths_at($1, ferrex.place_in($1, $2))
                  )
                ORDER BY path, code
                FOR UPDATE
            )
            UPDATE ferrex.media_problems problem
            SET resolved_at = now()
            FROM open
            WHERE problem.id = open.id
            RETURNING problem.id
            "#,
            library,
            path,
        )
        .fetch_all(&mut *tx)
        .await?;
        let before = Before {
            problems: problems.clone(),
            ..Before::default()
        };
        sqlx::query!(
            r#"
            INSERT INTO ferrex.match_verdicts AS known (
                library_id, place, path, verdict, file_size, file_modified,
                before, decided_by
            )
            VALUES (
                $1, ferrex.place_in($1, $2), $2, 'ignore', $3, $4, $5, $7
            )
            ON CONFLICT (library_id, place) DO UPDATE
            SET path = EXCLUDED.path, verdict = 'ignore',
                file_size = EXCLUDED.file_size,
                file_modified = EXCLUDED.file_modified,
                before = COALESCE(known.before, '{}') || jsonb_build_object(
                    'problems', COALESCE(known.before->'problems', '[]')
                                || to_jsonb($6::uuid[]),
                    -- What somebody said about the title counts again later.
                    'said', CASE WHEN known.verdict = 'ignore'
                            THEN known.before->'said'
                            ELSE jsonb_build_object(
                                'verdict', known.verdict,
                                'by', known.decided_by,
                                'at', known.decided_at
                            ) END
                ),
                decided_by = EXCLUDED.decided_by, decided_at = now()
            "#,
            library,
            path,
            stamp.and_then(|stamp| i64::try_from(stamp.size).ok()),
            stamp.map(|stamp| stamp.modified),
            serde_json::to_value(&before)?,
            &problems,
            by,
        )
        .execute(&mut *tx)
        .await?;
        note_titles(&mut tx, Some((library, path))).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Notes that a film file is a trailer, whatever its name says. It belongs
    /// to the film that somebody had chosen for it, or else to the one that it
    /// was taken for. If the library does not know that, it is `film`.
    pub async fn call_trailer(
        &self,
        library_id: LibraryId,
        path: &str,
        film: Option<&ChosenTitle>,
        by: Option<Uuid>,
    ) -> Result<()> {
        let library = library_id.to_uuid();
        let path = path.to_owned();
        let mut tx = self.pool.begin().await?;
        hold_files(&mut tx, library, from_ref(&path)).await?;
        let before = known_of(&mut tx, library, Subject::Film, &path).await?;
        sqlx::query!(
            r#"
            INSERT INTO ferrex.match_verdicts AS known (
                library_id, place, path, verdict, subject, tmdb_id, title,
                year, was, before, decided_by
            )
            SELECT $1, ferrex.place_in($1, $2), $2, 'trailer',
                   CASE WHEN COALESCE(film.tmdb_id, $6) IS NOT NULL
                        THEN 'film' END,
                   COALESCE(film.tmdb_id, $6), COALESCE(film.title, $7),
                   CASE WHEN film.id IS NULL THEN $8
                        ELSE extract(year FROM about.release_date)::integer
                        END,
                   film.tmdb_id, $4, $5
            FROM (SELECT $3::uuid AS id) was
            LEFT JOIN ferrex.movie_references film ON film.id = was.id
            LEFT JOIN ferrex.movie_metadata about ON about.movie_id = film.id
            ON CONFLICT (library_id, place) DO UPDATE
            SET path = EXCLUDED.path, verdict = 'trailer',
                file_size = NULL, file_modified = NULL,
                before = COALESCE(known.before, '{}') || jsonb_build_object(
                    -- What somebody said about the title counts again later.
                    'said', CASE WHEN known.verdict IN ('choose','confirm')
                            THEN jsonb_build_object(
                                'verdict', known.verdict,
                                'by', known.decided_by,
                                'at', known.decided_at
                            )
                            ELSE known.before->'said' END
                ),
                decided_by = EXCLUDED.decided_by, decided_at = now()
            "#,
            library,
            path,
            before.title.map(|was| was.id),
            serde_json::to_value(&before)?,
            by,
            film.map(|film| number(film.tmdb_id)).transpose()?,
            film.map(|film| film.name.as_str()),
            film.and_then(|film| film.year).map(i32::from),
        )
        .execute(&mut *tx)
        .await?;
        look_again(&mut tx, library, from_ref(&path)).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Notes the titles of everything that somebody has ignored. The first
    /// servers on which people could do that did not note any.
    pub async fn note_titles(&self) -> Result<()> {
        let mut connection = self.pool.acquire().await?;
        note_titles(&mut connection, None).await
    }

    /// Notes that these get back the title that they had before a decision.
    /// Like a new one, that happens when they are stored the next time. What
    /// had none leaves the library at once, so that the title is free to
    /// become the old one again.
    pub async fn go_back(
        &self,
        said: &KeptVerdict,
        places: &[Place],
    ) -> Result<()> {
        let library = said.library_id.to_uuid();
        let mut tx = self.pool.begin().await?;
        let all = paths_of(places);
        hold_files(&mut tx, library, &all).await?;
        let mut lost = all.clone();
        lost.retain(|path| said.title_before(path).is_none());
        if let Some((subject, _)) = &said.title
            && !lost.is_empty()
        {
            match subject {
                Subject::Film => {
                    film::take_away(&mut tx, library, &lost).await?;
                }
                Subject::Series => {
                    series::take_away(&mut tx, library, &lost).await?;
                }
            }
        }
        sqlx::query!(
            r#"
            UPDATE ferrex.match_verdicts
            SET before = COALESCE(before, '{}') || '{"goes_back": true}'
            WHERE id = $1
            "#,
            said.id,
        )
        .execute(&mut *tx)
        .await?;
        look_again(&mut tx, library, &all).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Notes that a decision still counts, because it could not be taken back.
    pub async fn stay(&self, id: Uuid) -> Result<()> {
        sqlx::query!(
            "UPDATE ferrex.match_verdicts SET before = before - 'goes_back'
             WHERE id = $1",
            id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Decisions that somebody was taking back when the server stopped.
    pub async fn half_undone(&self) -> Result<Vec<KeptVerdict>> {
        sqlx::query_as!(
            VerdictRow,
            r#"
            SELECT id AS "id!", library_id, path, verdict, subject, tmdb_id,
                   title, year, was, before, decided_by, decided_at
            FROM ferrex.match_verdicts
            WHERE before ? 'goes_back'
            "#
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(KeptVerdict::try_from)
        .collect()
    }

    /// The film or the series that something is in the library.
    pub async fn title_now(&self, place: &Place) -> Result<Option<Was>> {
        let Some(subject) = place.subject else {
            return Ok(None);
        };
        let mut connection = self.pool.acquire().await?;
        let library = place.library_id.to_uuid();
        title_of(&mut connection, library, subject, &place.path).await
    }

    /// Nobody has to ask any more what this is.
    pub async fn solve(&self, place: &Place) -> Result<()> {
        sqlx::query!(
            r#"
            WITH open AS (
                SELECT id
                FROM ferrex.media_problems
                WHERE library_id = $1 AND path = $2 AND resolved_at IS NULL
                  AND kind IN ('unmatched','ambiguous')
                ORDER BY code
                FOR UPDATE
            )
            UPDATE ferrex.media_problems problem
            SET resolved_at = now()
            FROM open
            WHERE problem.id = open.id
            "#,
            place.library_id.to_uuid(),
            place.path,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Films and series that have another title in the library than the one
    /// that somebody chose. That happens when the server stops in between, or
    /// when its database comes back from an older backup.
    pub async fn behind(&self) -> Result<Vec<Place>> {
        let rows = sqlx::query!(
            r#"
            WITH chosen AS (
                SELECT said.library_id, said.subject, said.tmdb_id, one.path
                FROM ferrex.match_verdicts said
                CROSS JOIN ferrex.paths_at(said.library_id, said.place)
                     AS one(path)
                WHERE said.tmdb_id IS NOT NULL AND said.verdict <> 'trailer'
                  AND NOT COALESCE(said.before ? 'goes_back', false)
                  -- Somebody may be doing it right now.
                  AND said.decided_at < now() - interval '1 minute'
            )
            SELECT DISTINCT
                   ferrex.place_id(chosen.library_id, chosen.path) AS "id!",
                   chosen.library_id AS "library_id!", chosen.path AS "path!",
                   chosen.subject AS "subject!"
            FROM chosen
            LEFT JOIN ferrex.media_files file
              ON file.file_path = chosen.path AND file.is_available
             AND chosen.subject = 'film'
            LEFT JOIN ferrex.movie_references film ON film.id = file.media_id
            LEFT JOIN ferrex.series_scan_state folder
              ON folder.library_id = chosen.library_id
             AND folder.series_root_path = chosen.path
             AND chosen.subject = 'series'
            LEFT JOIN ferrex.series ON series.id = folder.series_id
            WHERE COALESCE(film.tmdb_id, series.tmdb_id) <> chosen.tmdb_id
            ORDER BY 3
            "#
        )
        .fetch_all(&self.pool)
        .await?;
        let rows = rows.into_iter().map(|row| Place {
            id: row.id,
            library_id: LibraryId(row.library_id),
            subject: subject_of(&row.subject),
            path: row.path,
        });
        Ok(rows.collect())
    }

    /// Makes the next scan look at something again, although it is as it was.
    pub async fn look_again(&self, place: &Place) -> Result<()> {
        let mut connection = self.pool.acquire().await?;
        let library = place.library_id.to_uuid();
        look_again(&mut connection, library, from_ref(&place.path)).await
    }

    /// The file or folder that has this name in addresses, as long as somebody
    /// has to decide about it, or has decided.
    pub async fn place(&self, id: Uuid) -> Result<Option<Place>> {
        let row = sqlx::query!(
            r#"
            SELECT known.library_id AS "library_id!", known.path AS "path!",
                   known.subject
            FROM (
                SELECT library_id, path, subject, 1 AS place
                FROM ferrex.match_decisions
                WHERE id = $1
                UNION ALL
                -- A trailer that no film fitted can still become one.
                SELECT library_id, path,
                       CASE WHEN verdict = 'trailer' THEN 'film'
                            WHEN verdict = 'local' THEN before #>> '{decision,subject}'
                            ELSE subject END, 2
                FROM ferrex.match_verdicts
                WHERE id = $1
                UNION ALL
                -- A folder of films has no title, and an episode has the one
                -- of its series.
                SELECT problem.library_id, problem.path,
                       CASE WHEN problem.kind = 'folder' THEN NULL
                            WHEN library.library_type = 'movies' THEN 'film'
                            WHEN strpos(ferrex.place_in(
                                problem.library_id, problem.path
                            ), '/') = 0 THEN 'series'
                       END, 3
                FROM ferrex.media_problems problem
                JOIN ferrex.libraries library
                  ON library.id = problem.library_id
                WHERE ferrex.place_id(problem.library_id, problem.path) = $1
                  AND problem.resolved_at IS NULL
            ) known
            ORDER BY known.subject IS NULL, known.place
            LIMIT 1
            "#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| Place {
            id,
            library_id: LibraryId(row.library_id),
            path: row.path,
            subject: row.subject.as_deref().and_then(subject_of),
        }))
    }

    /// Forgets the last thing that somebody decided, and brings back what was
    /// known before about everything that it counted for. Returns those that a
    /// scan has to look at, because nobody knows how they were, or because a
    /// decision about another version of the film counts for them now.
    pub async fn forget(
        &self,
        said: &KeptVerdict,
        places: &[Place],
    ) -> Result<Vec<Place>> {
        if said.verdict == Verdict::Trailer {
            return self.forget_trailer(said).await;
        }
        let library = said.library_id.to_uuid();
        let mut tx = self.pool.begin().await?;
        let mut noticed = 0;
        if said.verdict == Verdict::Ignore {
            let before = said.before.as_ref();
            let problems = before.map(|before| before.problems.as_slice());
            noticed = self
                .notice_again(&mut tx, problems.unwrap_or_default())
                .await?;
            if counts_again(&mut tx, &[said.id]).await? > 0 {
                tx.commit().await?;
                return Ok(Vec::new());
            }
        }
        hold_files(&mut tx, library, &paths_of(places)).await?;
        let mut unknown = places.to_vec();
        unknown.retain(|place| {
            said.known(&place.path).is_none_or(Before::says_nothing)
        });
        // Once its library has started over, nobody knows any more what was
        // wrong with an ignored file.
        if said.title.is_none() && said.was.is_none() && noticed == 0 {
            unknown.push(said.place());
        }
        sqlx::query!(
            "DELETE FROM ferrex.match_verdicts WHERE id = $1",
            said.id,
        )
        .execute(&mut *tx)
        .await?;
        if let Some((subject, _)) = said.title {
            let others = said.before.iter().flat_map(|before| &before.others);
            for (path, known) in others {
                if places.iter().any(|place| place.path == *path) {
                    continue;
                }
                // Somebody has decided about this version by itself since.
                let own = chosen_on(&mut tx, library, subject, path).await?;
                if let Some(own) = own {
                    own.inherit(&mut tx, known).await?;
                }
            }
            for place in places {
                let path = &place.path;
                let next = chosen_on(&mut tx, library, subject, path).await?;
                let known = said.known(path).filter(|known| {
                    // What nobody has chosen any more is not settled either.
                    next.is_some() || !known.is_settled()
                });
                put_decision_back(&mut tx, library, path, known).await?;
                let title = said.title_before(path);
                if next.is_some_and(|next| next.tmdb_id != title)
                    && !unknown.contains(place)
                {
                    unknown.push(place.clone());
                }
            }
        }
        look_again(&mut tx, library, &paths_of(&unknown)).await?;
        tx.commit().await?;
        Ok(unknown)
    }

    /// The file leaves the library, and a scan finds it as if it was new. What
    /// somebody had said about its title before counts again.
    async fn forget_trailer(&self, said: &KeptVerdict) -> Result<Vec<Place>> {
        let library = said.library_id.to_uuid();
        let mut tx = self.pool.begin().await?;
        let paths = sqlx::query_scalar!(
            r#"
            SELECT path AS "path!"
            FROM ferrex.paths_at($1, ferrex.place_in($1, $2)) AS one(path)
            "#,
            library,
            said.path,
        )
        .fetch_all(&mut *tx)
        .await?;
        hold_files(&mut tx, library, &paths).await?;
        sqlx::query!(
            "DELETE FROM ferrex.media_files file
             USING ferrex.trailers kept
             WHERE kept.file_id = file.id AND file.library_id = $1
               AND file.file_path = ANY($2)",
            library,
            &paths,
        )
        .execute(&mut *tx)
        .await?;
        counts_again(&mut tx, &[said.id]).await?;
        sqlx::query!(
            "DELETE FROM ferrex.match_verdicts
             WHERE id = $1 AND verdict = 'trailer'",
            said.id,
        )
        .execute(&mut *tx)
        .await?;
        look_again(&mut tx, library, &paths).await?;
        tx.commit().await?;
        Ok(vec![said.place()])
    }

    async fn notice_again(
        &self,
        connection: &mut PgConnection,
        problems: &[Uuid],
    ) -> Result<u64> {
        let noticed = sqlx::query!(
            r#"
            WITH ignored AS (
                SELECT id
                FROM ferrex.media_problems
                WHERE id = ANY($1) AND resolved_at IS NOT NULL
                ORDER BY path, code
                FOR UPDATE
            )
            UPDATE ferrex.media_problems problem
            SET resolved_at = NULL
            FROM ignored
            WHERE problem.id = ignored.id
            "#,
            problems,
        )
        .execute(connection)
        .await?;
        Ok(noticed.rows_affected())
    }
}

/// The title that somebody chose for a film file or the folder of a series,
/// or the one that it gets back. It also counts for another file of the same
/// film beside it.
pub(super) async fn chosen_on(
    connection: &mut PgConnection,
    library: Uuid,
    subject: Subject,
    path: &str,
) -> Result<Option<Chosen>> {
    let chosen = sqlx::query!(
        r#"
        SELECT said.id AS "id!", said.place, said.path, said.tmdb_id, said.was,
               said.before
        FROM (SELECT ferrex.place_in($1, $2) AS place) here
        JOIN ferrex.match_verdicts said ON said.library_id = $1
        WHERE said.tmdb_id IS NOT NULL
          -- What was chosen before still counts for the others.
          AND (said.verdict <> 'trailer' OR said.place <> here.place)
          AND (
              said.place = here.place
              OR said.says = $3
                 AND regexp_replace(said.place, '[^/]*$', '')
                     = regexp_replace(here.place, '[^/]*$', '')
          )
        ORDER BY said.place = here.place DESC, said.decided_at DESC
        LIMIT 1
        "#,
        library,
        path,
        says(subject, path),
    )
    .fetch_optional(connection)
    .await?;
    let Some(row) = chosen else { return Ok(None) };
    let before = row.before.map(serde_json::from_value::<Before>);
    let mut before = before.transpose()?.unwrap_or_default();
    let goes_back = before.goes_back;
    let tmdb_id = if goes_back {
        before.title_of(path, row.was.map(i64::unsigned_abs))
    } else {
        row.tmdb_id.map(i64::unsigned_abs)
    };
    let known = before.others.remove(path);
    let is_other = known.is_some() || row.path != path;
    if is_other {
        before = known.unwrap_or_default();
    }
    Ok(Some(Chosen {
        id: row.id,
        library,
        place: row.place,
        other: is_other.then(|| path.to_owned()),
        tmdb_id,
        before,
        goes_back,
    }))
}

impl Chosen {
    /// Notes what the title took over, so that it can be given back. What the
    /// library did not have when somebody decided is known from then on.
    pub(super) async fn remember(
        &self,
        connection: &mut PgConnection,
        was: Was,
        taken: &Taken,
    ) -> Result<()> {
        // From another library, it can come with the title that was chosen, and
        // then it had another one before that.
        if self.goes_back || Some(was.tmdb_id) == self.tmdb_id {
            return Ok(());
        }
        sqlx::query!(
            r#"
            UPDATE ferrex.match_verdicts
            SET before = CASE
                WHEN $3::text IS NULL THEN
                    COALESCE(before, jsonb_build_object('title', $4::jsonb))
                    || jsonb_build_object('taken', $5::jsonb)
                ELSE jsonb_set(
                    '{"others": {}}'::jsonb || COALESCE(before, '{}'),
                    ARRAY['others', $3::text],
                    COALESCE(
                        before->'others'->$3::text,
                        jsonb_build_object('title', $4::jsonb)
                    ) || jsonb_build_object('taken', $5::jsonb)
                ) END
            WHERE library_id = $1 AND place = $2
            "#,
            self.library,
            self.place,
            self.other.as_deref(),
            serde_json::to_value(was)?,
            serde_json::to_value(taken)?,
        )
        .execute(connection)
        .await?;
        Ok(())
    }

    /// The decision before this one is gone. Whoever takes back this one as
    /// well gets what was there before both.
    async fn inherit(
        &self,
        connection: &mut PgConnection,
        known: &Before,
    ) -> Result<()> {
        let known = Before {
            title: known.title,
            decision: known.decision.clone(),
            ..Before::default()
        };
        let was = known.title.map(|was| number(was.tmdb_id)).transpose()?;
        sqlx::query!(
            r#"
            UPDATE ferrex.match_verdicts
            SET was = CASE WHEN $2::text IS NULL THEN $3::bigint ELSE was END,
                before = CASE
                WHEN $2::text IS NULL THEN
                    (
                        COALESCE(before, '{}')
                        - ARRAY['title', 'decision', 'taken']
                    ) || $4::jsonb
                ELSE jsonb_set(
                    '{"others": {}}'::jsonb || COALESCE(before, '{}'),
                    ARRAY['others', $2::text], $4::jsonb
                ) END
            WHERE id = $1
            "#,
            self.id,
            self.other.as_deref(),
            was,
            serde_json::to_value(&known)?,
        )
        .execute(connection)
        .await?;
        Ok(())
    }

    /// The film or series that it was, if it becomes that again.
    pub(super) fn back(&self) -> Option<(&Before, Was)> {
        let was = self.before.title;
        let was = was.filter(|was| Some(was.tmdb_id) == self.tmdb_id)?;
        Some((&self.before, was))
    }
}

/// Notes the title that something ignored has in the library, or does so for
/// everything. Whoever ignores a file with a title does not want it to go, so
/// a scan has to know later that there was one.
async fn note_titles(
    connection: &mut PgConnection,
    only: Option<(Uuid, &str)>,
) -> Result<()> {
    let (library, path) = only.unzip();
    sqlx::query!(
        r#"
        WITH known AS (
            SELECT id, library_id, place
            FROM ferrex.match_verdicts
            WHERE verdict = 'ignore' AND tmdb_id IS NULL AND was IS NULL
              AND ($2::text IS NULL OR id = ferrex.place_id($1, $2))
            ORDER BY id
            FOR UPDATE
        )
        UPDATE ferrex.match_verdicts said
        SET was = (
            SELECT COALESCE(
                film.tmdb_id, episode.tmdb_series_id, series.tmdb_id
            )
            FROM ferrex.paths_at(known.library_id, known.place) AS one(path)
            LEFT JOIN ferrex.media_files file
              ON file.library_id = known.library_id
             AND file.file_path = one.path
            LEFT JOIN ferrex.movie_references film ON film.id = file.media_id
            LEFT JOIN ferrex.episode_references episode
              ON episode.id = file.media_id
            LEFT JOIN ferrex.series_scan_state folder
              ON folder.library_id = known.library_id
             AND folder.series_root_path = one.path
            LEFT JOIN ferrex.series ON series.id = folder.series_id
            ORDER BY 1
            LIMIT 1
        )
        FROM known
        WHERE said.id = known.id
        "#,
        library,
        path,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The title that a film file or the folder of a series had before: when
/// somebody ignored it, in the library that it comes from, or at the same place
/// in a folder that this library no longer has. If several files there have
/// different ones, nobody knows which was meant.
pub(super) async fn title_before(
    pool: &PgPool,
    library: Uuid,
    path: &str,
) -> Result<Option<u64>> {
    let was = sqlx::query_scalar!(
        r#"
        -- Otherwise the place is worked out again for each file below.
        WITH here AS MATERIALIZED (
            SELECT ferrex.place_in(id, $2) AS place, ARRAY(
                SELECT rtrim(folder, '/') || '/' FROM unnest(paths) AS folder
            ) AS folders
            FROM ferrex.libraries
            WHERE id = $1
        )
        SELECT min(was.tmdb_id) AS "tmdb_id!"
        FROM here
        CROSS JOIN LATERAL (
            SELECT 1 AS rank, said.was AS tmdb_id
            FROM ferrex.match_verdicts said
            WHERE said.library_id = $1 AND said.place = here.place
              AND said.verdict = 'ignore'
            UNION ALL
            SELECT 2, film.tmdb_id
            FROM ferrex.media_files file
            JOIN ferrex.movie_references film ON film.id = file.media_id
            WHERE file.library_id <> $1 AND file.file_path = $2
            UNION ALL
            SELECT 3, film.tmdb_id
            FROM (
                -- Each new film asks this about all files of the library. The
                -- OFFSET lets PostgreSQL answer it from an index, without the
                -- rest of what is known about them.
                SELECT file_path
                FROM ferrex.media_files
                WHERE library_id = $1 AND is_available
                  AND NOT file_path ^@ ANY(here.folders)
                OFFSET 0
            ) elsewhere
            JOIN ferrex.media_files file USING (file_path)
            JOIN ferrex.movie_references film ON film.id = file.media_id
            WHERE right(file_path, length(here.place) + 1) = '/' || here.place
            UNION ALL
            SELECT CASE WHEN folder.library_id = $1 THEN 3 ELSE 2 END,
                   series.tmdb_id
            FROM ferrex.series_scan_state folder
            JOIN ferrex.series ON series.id = folder.series_id
            WHERE folder.library_id <> $1 AND folder.series_root_path = $2
               OR folder.library_id = $1
                  AND NOT folder.series_root_path ^@ ANY(here.folders)
                  AND right(folder.series_root_path, length(here.place) + 1)
                      = '/' || here.place
        ) was
        GROUP BY was.rank
        HAVING min(was.tmdb_id) = max(was.tmdb_id)
        ORDER BY was.rank
        LIMIT 1
        "#,
        library,
        path,
    )
    .fetch_optional(pool)
    .await?;
    Ok(was.map(i64::unsigned_abs))
}

/// What somebody ignored directly in a folder, and the folder itself.
pub(super) async fn ignored(
    pool: &PgPool,
    library: Uuid,
    folder: &str,
) -> Result<Ignored> {
    let rows = sqlx::query!(
        r#"
        SELECT $2 || CASE WHEN said.place = here.place THEN ''
                          ELSE regexp_replace(said.place, '^(.*/)?', '/')
                     END AS "path!",
               said.file_size, said.file_modified, said.path AS known,
               said.before IS NULL AS "is_a_guess!",
               COALESCE(said.tmdb_id, said.was) IS NOT NULL AS "has_title!"
        FROM (
            -- The folder of a library is not inside of it.
            SELECT CASE WHEN EXISTS (
                SELECT
                FROM ferrex.libraries known, unnest(known.paths) AS folder
                WHERE known.id = $1 AND rtrim(folder, '/') = $2
            ) THEN '' ELSE ferrex.place_in($1, $2) END AS place
        ) here
        JOIN ferrex.match_verdicts said
          ON said.library_id = $1 AND said.verdict = 'ignore'
        WHERE said.place = here.place
           OR regexp_replace(said.place, '/?[^/]*$', '') = here.place
        "#,
        library,
        folder,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let stamp = row.file_size.zip(row.file_modified);
            // The same file on another disk never looked like this one. After
            // a new start nobody knows which of them it was.
            let stamp = stamp
                .filter(|_| row.is_a_guess || row.known == row.path)
                .map(|(size, modified)| FileStamp {
                    size: size.unsigned_abs(),
                    modified,
                });
            let has_title = row.has_title;
            (row.path, IgnoredFile { stamp, has_title })
        })
        .collect())
}

/// What somebody said about a file.
pub(super) struct SaidOfFile {
    pub path: String,
    pub is_trailer: bool,
    /// The number of the film at TMDB, if there is one.
    pub film: Option<u64>,
}

/// What somebody said about the files directly in a folder. To ignore a file
/// does not change what it is.
pub(super) async fn directly_in(
    pool: &PgPool,
    library: Uuid,
    folder: &str,
) -> Result<Vec<SaidOfFile>> {
    let rows = sqlx::query!(
        r#"
        SELECT $2 || '/' || regexp_replace(said.place, '^.*/', '') AS "path!",
               said.tmdb_id,
               COALESCE(
                   CASE said.verdict WHEN 'ignore'
                   THEN said.before->'said'->>'verdict' ELSE said.verdict END
                       = 'trailer',
                   false
               ) AS "is_trailer!"
        FROM (
            -- The folder of a library is not inside of it.
            SELECT CASE WHEN EXISTS (
                SELECT
                FROM ferrex.libraries known, unnest(known.paths) AS folder
                WHERE known.id = $1 AND rtrim(folder, '/') = $2
            ) THEN '' ELSE ferrex.place_in($1, $2) END AS place
        ) here
        JOIN ferrex.match_verdicts said ON said.library_id = $1
        WHERE regexp_replace(said.place, '/?[^/]*$', '') = here.place
          AND said.subject IS DISTINCT FROM 'series'
        "#,
        library,
        folder,
    )
    .fetch_all(pool)
    .await?;
    let rows = rows.into_iter().map(|row| SaidOfFile {
        path: row.path,
        is_trailer: row.is_trailer,
        film: row.tmdb_id.map(i64::unsigned_abs),
    });
    Ok(rows.collect())
}

/// These files have changed since somebody ignored them.
pub(super) async fn notice_again(
    pool: &PgPool,
    library: Uuid,
    paths: &[String],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let ignored = sqlx::query_scalar!(
        r#"
        SELECT id AS "id!"
        FROM ferrex.match_verdicts
        WHERE library_id = $1 AND verdict = 'ignore' AND place IN (
            SELECT ferrex.place_in($1, path) FROM unnest($2::text[]) AS path
        )
        ORDER BY id
        FOR UPDATE
        "#,
        library,
        paths,
    )
    .fetch_all(&mut *tx)
    .await?;
    counts_again(&mut tx, &ignored).await?;
    sqlx::query!(
        "DELETE FROM ferrex.match_verdicts
         WHERE id = ANY($1) AND verdict = 'ignore'",
        &ignored,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Nobody ignores these any more, or calls them trailers. If somebody had said
/// something else before, that counts again as it was. Whoever that was can be
/// gone, and after a lost database nobody knows it. Says how many there were.
async fn counts_again(
    connection: &mut PgConnection,
    ids: &[Uuid],
) -> Result<u64> {
    let counts = sqlx::query!(
        r#"
        UPDATE ferrex.match_verdicts known
        SET verdict = COALESCE(known.before->'said'->>'verdict', 'choose'),
            decided_by = (
                SELECT person.id
                FROM ferrex.users person
                WHERE person.id = (known.before->'said'->>'by')::uuid
            ),
            decided_at = COALESCE(
                (known.before->'said'->>'at')::timestamptz, known.decided_at
            ),
            file_size = NULL, file_modified = NULL,
            -- After a lost database there was no way back before either.
            before = NULLIF(known.before - ARRAY['problems','said'], '{}')
        WHERE known.id = ANY($1)
          AND CASE WHEN jsonb_typeof(known.before->'said') = 'object'
              THEN known.verdict IN ('ignore','trailer')
              -- After a lost database, somebody must have chosen the title of
              -- an ignored file. That of a trailer can be from the library.
              ELSE known.verdict = 'ignore' AND known.tmdb_id IS NOT NULL END
        "#,
        ids,
    )
    .execute(connection)
    .await?;
    Ok(counts.rows_affected())
}

/// Lets nobody else store these files, or others of the same films, until the
/// transaction ends. Everybody who changes titles takes files first, by their
/// ids, then the catalog, titles and accounts, then what people decided, and
/// in the end what scans know about folders. Otherwise two of them can wait for
/// each other.
async fn hold_files(
    connection: &mut PgConnection,
    library: Uuid,
    paths: &[String],
) -> Result<()> {
    sqlx::query!(
        "SELECT id FROM ferrex.media_files
         WHERE media_id IN (
             SELECT media_id FROM ferrex.media_files
             WHERE library_id = $1 AND file_path = ANY($2)
         )
         ORDER BY id FOR NO KEY UPDATE",
        library,
        paths,
    )
    .fetch_all(connection)
    .await?;
    Ok(())
}

/// Makes the next scan look at files again, although they are as they were.
/// This is the last thing in a transaction, see [`hold_files`].
pub(super) async fn look_again(
    connection: &mut PgConnection,
    library: Uuid,
    paths: &[String],
) -> Result<()> {
    sqlx::query!(
        r#"
        WITH files AS (
            SELECT id
            FROM ferrex.media_files
            WHERE library_id = $1 AND file_path = ANY($2)
            ORDER BY id
            FOR NO KEY UPDATE
        )
        UPDATE ferrex.media_files file
        SET fingerprint_mtime_ms = NULL, fingerprint_weak_hash = NULL
        FROM files
        WHERE file.id = files.id
        "#,
        library,
        paths,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        WITH folders AS (
            SELECT cursor.path_hash
            FROM ferrex.scan_cursors cursor
            WHERE cursor.library_id = $1
              AND EXISTS (
                  SELECT
                  FROM unnest($2::text[]) AS path
                  WHERE cursor.folder_path_norm = path
                     OR cursor.folder_path_norm
                        = regexp_replace(path, '/[^/]*$', '')
                     OR starts_with(cursor.folder_path_norm, path || '/')
              )
            ORDER BY cursor.path_hash
            FOR UPDATE
        )
        UPDATE ferrex.scan_cursors cursor
        SET listing_hash = ''
        FROM folders
        WHERE cursor.library_id = $1 AND cursor.path_hash = folders.path_hash
        "#,
        library,
        paths,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// What people decided about files and folders that belong to this library now
/// comes along with them, before a scan stores them here. The way back stays
/// behind, because it is about titles of the other library.
pub(super) async fn come_along(
    connection: &mut PgConnection,
    library: Uuid,
) -> Result<()> {
    sqlx::query!(
        r#"
        WITH comes AS (
            SELECT DISTINCT ON (here.place) said.id, here.place, one.path
            FROM ferrex.libraries this
            JOIN ferrex.libraries other
              ON other.library_type = this.library_type AND other.id <> this.id
            JOIN ferrex.match_verdicts said ON said.library_id = other.id
            CROSS JOIN LATERAL (
                SELECT said.path
                UNION
                -- It also counts for the same place on another disk, and that
                -- is the one that comes.
                SELECT one.path
                FROM ferrex.paths_at(this.id, said.place) AS one(path)
                WHERE EXISTS (
                    SELECT
                    FROM ferrex.media_files file
                    WHERE file.library_id = other.id
                      AND file.file_path = one.path
                ) OR EXISTS (
                    SELECT
                    FROM ferrex.series_scan_state folder
                    WHERE folder.library_id = other.id
                      AND folder.series_root_path = one.path
                )
            ) one
            CROSS JOIN ferrex.place_in(this.id, one.path) AS here(place)
            WHERE this.id = $1 AND here.place <> one.path AND said.verdict <> 'local'
              AND ferrex.place_in(other.id, one.path) = one.path
              AND NOT EXISTS (SELECT FROM ferrex.match_verdicts same_file
                               WHERE same_file.library_id=$1 AND same_file.path=one.path)
            ORDER BY here.place, one.path = said.path DESC,
                     said.decided_at DESC
        ),
        came AS (
            INSERT INTO ferrex.match_verdicts (
                library_id, place, path, verdict, subject, tmdb_id, title,
                year, says, file_size, file_modified, was, before, decided_by,
                decided_at
            )
            SELECT $1, comes.place, comes.path, verdict, subject, tmdb_id,
                   title, year, says,
                   -- Nobody knows how the file on the other disk looked.
                   CASE WHEN said.path = comes.path THEN file_size END,
                   CASE WHEN said.path = comes.path THEN file_modified END,
                   was,
                   before - ARRAY[
                       'title','decision','problems','taken','others',
                       'goes_back'
                   ],
                   decided_by, decided_at
            FROM comes
            JOIN ferrex.match_verdicts said USING (id)
            ON CONFLICT DO NOTHING
            RETURNING place
        )
        DELETE FROM ferrex.match_verdicts said
        USING comes JOIN came USING (place)
        WHERE said.id = comes.id AND said.path = comes.path
          -- The other library can still have the same on another disk.
          AND NOT EXISTS (
              SELECT
              FROM ferrex.paths_at(said.library_id, said.place) AS one(path)
              LEFT JOIN ferrex.media_files file
                ON file.library_id = said.library_id
               AND file.file_path = one.path AND file.is_available
              LEFT JOIN ferrex.series_scan_state folder
                ON folder.library_id = said.library_id
               AND folder.series_root_path = one.path
              WHERE COALESCE(file.library_id, folder.library_id) IS NOT NULL
          )
        "#,
        library,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// What somebody said about a film still counts when its file gets another
/// name.
pub(super) async fn moved(
    pool: &PgPool,
    library: Uuid,
    old: &str,
    new: &str,
) -> Result<()> {
    sqlx::query!(
        r#"
        UPDATE ferrex.match_verdicts said
        SET place = ferrex.place_in($1, $3), path = $3,
            says = CASE WHEN said.says IS NULL THEN NULL ELSE $4 END
        WHERE said.id = (
              SELECT known.id
              FROM ferrex.match_verdicts known
              WHERE known.library_id = $1 AND known.verdict <> 'local'
                -- The library can have other folders since then.
                AND (known.place = ferrex.place_in($1, $2) OR known.path = $2)
              ORDER BY known.place = ferrex.place_in($1, $2) DESC
              LIMIT 1
          )
          AND NOT EXISTS (
              SELECT
              FROM ferrex.match_verdicts known
              WHERE known.library_id = $1 AND known.place <> said.place
                AND (known.place = ferrex.place_in($1, $3) OR known.path = $3)
          )
        "#,
        library,
        old,
        new,
        name_says(Path::new(new)),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Notes where something is that somebody has decided about. It may have been
/// known only by its place in the library, or be on another disk now.
pub(super) async fn found(
    connection: &mut PgConnection,
    library: Uuid,
    path: &str,
) -> Result<()> {
    sqlx::query!(
        r#"
        UPDATE ferrex.match_verdicts said
        SET path = $2
        WHERE said.library_id = $1 AND said.place = ferrex.place_in($1, $2)
          AND said.verdict <> 'local' AND said.path <> $2
          AND NOT EXISTS (SELECT FROM ferrex.match_verdicts same_file
                          WHERE same_file.library_id=$1 AND same_file.path=$2)
          AND NOT COALESCE(said.before ? 'goes_back', false)
          -- It can also be on both disks.
          AND (
              said.place <> ferrex.place_in($1, said.path)
              OR NOT EXISTS (
                  SELECT
                  FROM ferrex.match_decisions known
                  LEFT JOIN ferrex.media_files file ON file.id = known.file_id
                  WHERE known.id = said.id
                    AND (
                        file.id IS NULL
                        OR file.is_available AND file.file_path = known.path
                    )
              )
          )
        "#,
        library,
        path,
    )
    .execute(connection)
    .await?;
    Ok(())
}

fn paths_of(places: &[Place]) -> Vec<String> {
    places.iter().map(|place| place.path.clone()).collect()
}

/// What the name of a film's file says. The folder of a series is one of a
/// kind.
fn says(subject: Subject, path: &str) -> Option<String> {
    let says = (subject == Subject::Film).then(|| name_says(Path::new(path)));
    says.filter(|says| !says.is_empty())
}

/// What the name of a film's file says, if a decision about it counts for
/// every file beside it that says the same. Once somebody has decided about
/// one of them, that goes on to count for the rest.
async fn shared_name(
    connection: &mut PgConnection,
    library: Uuid,
    subject: Subject,
    path: &str,
) -> Result<Option<String>> {
    let Some(says) = says(subject, path) else {
        return Ok(None);
    };
    let is_taken = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT
            FROM (SELECT ferrex.place_in($1, $2) AS place) here
            JOIN ferrex.match_verdicts said ON said.library_id = $1
            WHERE said.tmdb_id IS NOT NULL AND said.says = $3
              AND said.place <> here.place
              AND regexp_replace(said.place, '[^/]*$', '')
                  = regexp_replace(here.place, '[^/]*$', '')
        ) AS "taken!"
        "#,
        library,
        path,
        says,
    )
    .fetch_one(connection)
    .await?;
    Ok((!is_taken).then_some(says))
}

/// Whether these are files of the same film, such as two versions of it.
pub(super) fn same_film(one: &str, other: &str) -> bool {
    let folder = |path| Path::new(path).parent();
    one == other
        || folder(one) == folder(other)
            && says(Subject::Film, one)
                .is_some_and(|says_| Some(says_) == says(Subject::Film, other))
}

/// What else a decision about this would count for: the same file or folder on
/// other disks of the library, and other versions of a film beside them, as
/// long as nobody has decided about any of these versions before. What
/// was never looked at is left out, and so is a version that somebody has
/// decided about by itself.
pub(super) async fn others_of(
    connection: &mut PgConnection,
    library: Uuid,
    subject: Subject,
    path: &str,
) -> Result<Vec<Place>> {
    let place = |(id, path)| Place {
        id,
        library_id: LibraryId(library),
        path,
        subject: Some(subject),
    };
    if subject == Subject::Series {
        let folders = sqlx::query!(
            r#"
            SELECT ferrex.place_id($1, one.path) AS "id!", one.path AS "path!"
            FROM ferrex.paths_at($1, COALESCE(
                (
                    SELECT said.place
                    FROM ferrex.match_verdicts said
                    WHERE said.library_id = $1 AND said.path = $2
                ),
                ferrex.place_in($1, $2)
            )) AS one(path)
            WHERE one.path <> $2
              AND (
                  EXISTS (
                      SELECT
                      FROM ferrex.series_scan_state folder
                      WHERE folder.library_id = $1
                        AND folder.series_root_path = one.path
                  )
                  OR EXISTS (
                      SELECT
                      FROM ferrex.match_decisions known
                      WHERE known.id = ferrex.place_id($1, one.path)
                  )
              )
            ORDER BY 2
            "#,
            library,
            path,
        )
        .fetch_all(connection)
        .await?;
        let folders = folders.into_iter().map(|row| (row.id, row.path));
        return Ok(folders.map(place).collect());
    }
    let files = sqlx::query!(
        r#"
        WITH here AS (
            SELECT COALESCE(
                (
                    SELECT said.place
                    FROM ferrex.match_verdicts said
                    WHERE said.library_id = $1 AND said.path = $2
                ),
                ferrex.place_in($1, $2)
            ) AS place
        ),
        beside AS (
            SELECT DISTINCT regexp_replace(one.path, '[^/]*$', '') AS folder
            FROM here
            CROSS JOIN ferrex.paths_at($1, here.place) AS one(path)
        )
        SELECT ferrex.place_id($1, known.path) AS "id!", known.path AS "path!"
        FROM here
        CROSS JOIN beside
        CROSS JOIN LATERAL (
            SELECT file.file_path
            FROM ferrex.media_files file
            WHERE file.library_id = $1 AND file.is_available
              AND starts_with(file.file_path, beside.folder)
              AND NOT EXISTS (
                  SELECT FROM ferrex.trailers kept WHERE kept.file_id = file.id
              )
            UNION
            -- The library does not have those that nothing fitted.
            SELECT decision.path
            FROM ferrex.match_decisions decision
            WHERE decision.library_id = $1 AND decision.subject = 'film'
              AND decision.file_id IS NULL
              AND starts_with(decision.path, beside.folder)
        ) known(path)
        WHERE known.path <> $2
          AND regexp_replace(known.path, '[^/]*$', '') = beside.folder
          AND NOT EXISTS (
              SELECT
              FROM ferrex.match_verdicts own
              WHERE own.library_id = $1 AND own.tmdb_id IS NOT NULL
                AND own.place = ferrex.place_in($1, known.path)
                AND own.place <> here.place
          )
        ORDER BY 2
        "#,
        library,
        path,
    )
    .fetch_all(&mut *connection)
    .await?;
    let name = |path: &str| Path::new(path).file_name().map(OsStr::to_owned);
    let here = name(path);
    let shared = shared_name(connection, library, subject, path).await?;
    let same = |other: &str| {
        name(other) == here
            || shared.is_some() && says(subject, other) == shared
    };
    let files = files.into_iter().map(|row| (row.id, row.path));
    Ok(files.filter(|(_, path)| same(path)).map(place).collect())
}

/// What something is in the library, and what was decided about it.
async fn known_of(
    connection: &mut PgConnection,
    library: Uuid,
    subject: Subject,
    path: &str,
) -> Result<Before> {
    Ok(Before {
        title: title_of(&mut *connection, library, subject, path).await?,
        decision: decision_of(connection, library, path).await?,
        ..Before::default()
    })
}

/// The film or the series that a file or a folder has in the library.
async fn title_of(
    connection: &mut PgConnection,
    library: Uuid,
    subject: Subject,
    path: &str,
) -> Result<Option<Was>> {
    let was = match subject {
        Subject::Film => sqlx::query!(
            r#"
            SELECT film.id, film.tmdb_id
            FROM ferrex.media_files file
            JOIN ferrex.movie_references film ON film.id = file.media_id
            WHERE file.library_id = $1 AND file.file_path = $2
            "#,
            library,
            path,
        )
        .fetch_optional(connection)
        .await?
        .and_then(|row| Some((row.id, row.tmdb_id?))),
        Subject::Series => sqlx::query!(
            r#"
            SELECT series.id, series.tmdb_id
            FROM ferrex.series_scan_state folder
            JOIN ferrex.series ON series.id = folder.series_id
            WHERE folder.library_id = $1 AND folder.series_root_path = $2
            "#,
            library,
            path,
        )
        .fetch_optional(connection)
        .await?
        .and_then(|row| Some((row.id, row.tmdb_id?))),
    };
    Ok(was.map(|(id, tmdb_id)| Was {
        id,
        tmdb_id: tmdb_id.unsigned_abs(),
    }))
}

async fn decision_of(
    connection: &mut PgConnection,
    library: Uuid,
    path: &str,
) -> Result<Option<Value>> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT to_jsonb(decision) AS "decision!"
        FROM ferrex.match_decisions decision
        WHERE id = ferrex.place_id($1, $2)
        "#,
        library,
        path,
    )
    .fetch_optional(connection)
    .await?)
}

/// Without the old decision, the server or a scan decides anew. The file can
/// have another name by now.
async fn put_decision_back(
    connection: &mut PgConnection,
    library: Uuid,
    path: &str,
    before: Option<&Before>,
) -> Result<()> {
    let decision = before.and_then(|before| before.decision.as_ref());
    let Some(decision) = decision else {
        sqlx::query!(
            "DELETE FROM ferrex.match_decisions
             WHERE id = ferrex.place_id($1, $2)",
            library,
            path,
        )
        .execute(connection)
        .await?;
        return Ok(());
    };
    sqlx::query!(
        r#"
        INSERT INTO ferrex.match_decisions (
            library_id, subject, path, file_id, media_id, said, candidates,
            chosen, how, grade, reasons, decided_at, waits_since, measured,
            compared
        )
        SELECT library_id, subject, $2::text, (
                   SELECT file.id
                   FROM ferrex.media_files file
                   WHERE file.library_id = old.library_id
                     AND file.file_path = $2 AND old.subject = 'film'
               ),
               media_id, said, candidates, chosen, how, grade, reasons,
               decided_at, waits_since, measured, compared
        FROM jsonb_populate_record(NULL::ferrex.match_decisions, $1) old
        -- Nobody has to decide what film a trailer is.
        WHERE NOT EXISTS (
            SELECT
            FROM ferrex.trailers kept
            JOIN ferrex.media_files file ON file.id = kept.file_id
            WHERE file.file_path = $2
        )
        ON CONFLICT (id) DO UPDATE
        SET file_id = EXCLUDED.file_id, media_id = EXCLUDED.media_id,
            said = EXCLUDED.said, candidates = EXCLUDED.candidates,
            chosen = EXCLUDED.chosen, how = EXCLUDED.how,
            grade = EXCLUDED.grade, reasons = EXCLUDED.reasons,
            decided_at = EXCLUDED.decided_at,
            waits_since = EXCLUDED.waits_since,
            measured = EXCLUDED.measured, compared = EXCLUDED.compared
        "#,
        decision,
        path,
    )
    .execute(connection)
    .await?;
    Ok(())
}

impl Verdict {
    fn word(self) -> &'static str {
        match self {
            Self::Choose => "choose",
            Self::Confirm => "confirm",
            Self::Ignore => "ignore",
            Self::Trailer => "trailer",
            Self::Local => "local",
        }
    }
}

struct VerdictRow {
    id: Uuid,
    library_id: Uuid,
    path: String,
    verdict: String,
    subject: Option<String>,
    tmdb_id: Option<i64>,
    title: Option<String>,
    year: Option<i32>,
    was: Option<i64>,
    before: Option<Value>,
    decided_by: Option<Uuid>,
    decided_at: DateTime<Utc>,
}

impl TryFrom<VerdictRow> for KeptVerdict {
    type Error = MediaError;

    fn try_from(row: VerdictRow) -> Result<Self> {
        let all = [
            Verdict::Choose,
            Verdict::Confirm,
            Verdict::Ignore,
            Verdict::Trailer,
            Verdict::Local,
        ];
        let verdict = all.into_iter().find(|one| one.word() == row.verdict);
        Ok(Self {
            id: row.id,
            library_id: LibraryId(row.library_id),
            path: row.path,
            verdict: verdict.ok_or_else(|| {
                MediaError::Internal(format!(
                    "unknown verdict '{}'",
                    row.verdict
                ))
            })?,
            title: row.subject.zip(row.tmdb_id).and_then(|(word, tmdb_id)| {
                let title = ChosenTitle {
                    tmdb_id: tmdb_id.unsigned_abs(),
                    name: row.title.unwrap_or_default(),
                    year: row.year.and_then(|year| u16::try_from(year).ok()),
                };
                Some((subject_of(&word)?, title))
            }),
            was: row.was.map(i64::unsigned_abs),
            before: row.before.map(serde_json::from_value).transpose()?,
            by: row.decided_by,
            at: row.decided_at,
        })
    }
}

fn subject_of(word: &str) -> Option<Subject> {
    let all = [Subject::Film, Subject::Series];
    all.into_iter().find(|one| subject_word(*one) == word)
}

fn subject_word(subject: Subject) -> &'static str {
    match subject {
        Subject::Film => "film",
        Subject::Series => "series",
    }
}

fn number(tmdb_id: u64) -> Result<i64> {
    i64::try_from(tmdb_id).map_err(|_| {
        MediaError::InvalidMedia(format!("{tmdb_id} is no number of TMDB"))
    })
}

impl MatchVerdicts {
    /// Only the exact version shown to this reviewer may be approved. The
    /// original decision remains available for audit and folder recovery.
    pub async fn approve_local(
        &self,
        id: Uuid,
        version: i64,
        by: Uuid,
    ) -> Result<bool> {
        let affected=sqlx::query!(r#"
            WITH proposed AS (
                SELECT d.* FROM ferrex.match_decisions d
                JOIN ferrex.libraries l ON l.id=d.library_id
                WHERE d.id=$1 AND d.how='local' AND d.grade='unmatched' AND d.chosen IS NULL
                  AND d.media_id IS NULL AND d.said ? 'local_item' AND d.said #>> '{title,value}' <> ''
                  AND (extract(epoch FROM d.decided_at)*1000000)::bigint=$2
                  AND current_setting('ferrex.catalog_anime',true)='on'
                  AND l.enabled AND l.anime_profile AND l.private_owner_id IS NULL
                  AND ((d.subject='film' AND l.library_type='movies') OR (d.subject='series' AND l.library_type='tvshows'))
                  AND ferrex.content_account_can_read_library($3,l.id)
                  AND EXISTS(SELECT FROM ferrex.review_open o WHERE o.id=d.id AND o.section='unmatched')
                FOR UPDATE OF d
            )
            INSERT INTO ferrex.match_verdicts AS old
                (library_id,place,path,verdict,title,before,decided_by)
            SELECT d.library_id,d.path,d.path,'local',
                   d.said #>> '{title,value}',jsonb_build_object('decision',to_jsonb(d)),$3
              FROM proposed d
            ON CONFLICT(library_id,place) DO UPDATE SET
                title=excluded.title,before=excluded.before,decided_by=excluded.decided_by,decided_at=now()
              WHERE old.verdict='local' AND old.path=excluded.path
                AND old.before #> '{decision,said}' IS DISTINCT FROM excluded.before #> '{decision,said}'
            "#,id,version,by)
            .execute(&self.pool).await?.rows_affected();
        Ok(affected == 1)
    }
}
