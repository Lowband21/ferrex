//! Files and folders that somebody should look at, and those that somebody has
//! decided about. A reader only learns of libraries that they may see.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::match_verdicts::{Place, others_of};
use crate::{
    domain::scan::{
        actors::provider::evidence::Subject,
        orchestration::problem::ProblemCode,
    },
    error::Result,
    types::LibraryId,
};

/// Why something waits.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Section {
    /// It has no title.
    Unmatched,
    /// It has a title that may be wrong.
    Doubtful,
    /// Nobody can use the file or the folder.
    Unreadable,
    /// Something is missing besides the title.
    Details,
}

impl Section {
    const ALL: [Self; 4] = [
        Self::Unmatched,
        Self::Doubtful,
        Self::Unreadable,
        Self::Details,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::Unmatched => "unmatched",
            Self::Doubtful => "doubtful",
            Self::Unreadable => "unreadable",
            Self::Details => "details",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }
}

/// A file or a folder that waits for somebody.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Waiting {
    pub id: Uuid,
    pub library_id: LibraryId,
    pub path: String,
    pub section: Section,
    /// What is wrong, unless only its title is in doubt.
    pub problem: Option<ProblemCode>,
    pub since: DateTime<Utc>,
    pub local_review: bool,
}

/// How much waits.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub waiting: Vec<(Section, u64)>,
    /// The libraries with something in them that waits.
    pub libraries: u64,
    pub decided: u64,
}

/// Which files and folders to list.
#[derive(Clone, Copy, Debug)]
pub struct Reader {
    /// Whoever asks.
    pub account: Uuid,
    /// One library alone.
    pub library: Option<Uuid>,
}

/// Goes on after something that is known already.
pub type After = Option<(DateTime<Utc>, Uuid)>;

/// Files without a title, or with a doubtful one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Unseen {
    pub all: u64,
    /// Those that nobody has looked at yet.
    pub new: u64,
}

/// What it would change to give something another title.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Effect {
    pub files: u64,
    /// The title that they have now, and the year.
    pub replaces: Option<(String, Option<i32>)>,
    /// The title in the library that they join.
    pub joins: Option<(String, Option<i32>)>,
    /// Accounts that have watched some of it.
    pub people: u64,
}

/// What is in the folder of a series.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Holds {
    pub seasons: u64,
    pub episodes: u64,
}

#[derive(Clone, Debug)]
pub struct Reviews {
    pool: PgPool,
}

impl Reviews {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Only count published-library inputs currently visible in Review.
    /// Never expose release names or unavailable private libraries here.
    pub async fn music_matches(
        &self,
        reader: Reader,
    ) -> Result<Vec<(Uuid, String, u64, u64)>> {
        let rows=sqlx::query!(r#"SELECT l.id,l.name,
                 count(*) FILTER (WHERE m.chosen IS NULL AND NOT m.skipped) AS "waiting!",
                 count(*) FILTER (WHERE m.chosen IS NOT NULL OR m.skipped) AS "decided!"
             FROM ferrex.catalog_music_review m JOIN ferrex.libraries l ON l.id=m.library_id
             WHERE ($2::uuid IS NULL OR l.id=$2) AND ferrex.content_account_can_read_library($1,l.id)
             GROUP BY l.id,l.name ORDER BY lower(l.name),l.id"#,reader.account,reader.library
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                (
                    r.id,
                    r.name,
                    r.waiting.unsigned_abs(),
                    r.decided.unsigned_abs(),
                )
            })
            .collect())
    }

    pub async fn recording_moves(
        &self,
        reader: Reader,
    ) -> Result<Vec<(Uuid, String, u64)>> {
        let rows=sqlx::query!(r#"SELECT l.id,l.name,count(*) AS "waiting!"
             FROM ferrex.catalog_audio_move_requests m JOIN ferrex.libraries l ON l.id=m.library_id
             WHERE l.enabled AND l.library_type='music' AND l.private_owner_id IS NULL
               AND ($2::uuid IS NULL OR l.id=$2) AND ferrex.content_account_can_read_library($1,l.id)
             GROUP BY l.id,l.name ORDER BY lower(l.name),l.id"#,reader.account,reader.library
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.id, r.name, r.waiting.unsigned_abs()))
            .collect())
    }

    pub async fn anime_waiting(
        &self,
        reader: Reader,
    ) -> Result<Vec<ReleaseCount>> {
        let rows=sqlx::query!(
            r#"WITH waiting AS (
                SELECT library_id,false AS repair FROM ferrex.catalog_review_queue WHERE pending
                UNION ALL
                SELECT library_id,true FROM ferrex.catalog_anime_repairs WHERE missing_since IS NULL
            )
            SELECT l.id,l.name,count(*) FILTER(WHERE NOT w.repair) AS "pending!",
                   count(*) FILTER(WHERE w.repair) AS "repairs!"
            FROM waiting w JOIN ferrex.libraries l ON l.id=w.library_id
            WHERE l.enabled AND l.library_type='mixed_video' AND l.private_owner_id IS NULL
              AND ($2::uuid IS NULL OR l.id=$2)
              AND ferrex.content_account_can_read_library($1,l.id)
            GROUP BY l.id,l.name ORDER BY lower(l.name),l.id"#,reader.account,reader.library
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| ReleaseCount {
                library: r.id,
                name: r.name,
                pending: r.pending.unsigned_abs(),
                repairs: r.repairs.unsigned_abs(),
            })
            .collect())
    }

    pub async fn count(&self, reader: Reader) -> Result<Counts> {
        let rows = sqlx::query!(
            r#"
            SELECT open.section AS "section!", count(*) AS "count!",
                   array_agg(DISTINCT open.library_id) AS "libraries!"
            FROM ferrex.review_open open
            JOIN ferrex.libraries library ON library.id = open.library_id
            WHERE ferrex.content_account_can_read_library($1, library.id)
              AND ($2::uuid IS NULL OR library.id = $2)
            GROUP BY 1
            "#,
            reader.account,
            reader.library,
        )
        .fetch_all(&self.pool)
        .await?;
        let decided = sqlx::query_scalar!(
            r#"
            SELECT count(*) AS "count!"
            FROM ferrex.match_verdicts said
            JOIN ferrex.libraries library ON library.id = said.library_id
            WHERE ferrex.content_account_can_read_library($1, library.id)
              AND ($2::uuid IS NULL OR library.id = $2)
            "#,
            reader.account,
            reader.library,
        )
        .fetch_one(&self.pool)
        .await?;
        let mut libraries: Vec<_> =
            rows.iter().flat_map(|row| &row.libraries).collect();
        libraries.sort_unstable();
        libraries.dedup();
        let waiting = Section::ALL.into_iter().map(|section| {
            let mut rows = rows.iter();
            let row = rows.find(|row| row.section == section.word());
            (section, row.map_or(0, |row| row.count.unsigned_abs()))
        });
        Ok(Counts {
            waiting: waiting.collect(),
            libraries: libraries.len() as u64,
            decided: decided.unsigned_abs(),
        })
    }

    /// Those that wait in one section, the latest first.
    pub async fn waiting(
        &self,
        reader: Reader,
        section: Section,
        after: After,
        limit: i64,
    ) -> Result<Vec<Waiting>> {
        let (since, id) = after.unzip();
        let rows = sqlx::query_as!(
            WaitingRow,
            r#"
            SELECT open.id AS "id!", open.library_id AS "library_id!",
                   open.path AS "path!", open.section AS "section!",
                   open.code, open.since AS "since!",
                   (library.enabled AND library.anime_profile AND library.private_owner_id IS NULL
                       AND library.library_type IN ('movies','tvshows')
                       AND current_setting('ferrex.catalog_anime',true) IS NOT DISTINCT FROM 'on') AS "local_review!"
            FROM ferrex.review_open open
            JOIN ferrex.libraries library ON library.id = open.library_id
            WHERE open.section = $3
              AND ferrex.content_account_can_read_library($1, library.id)
              AND ($2::uuid IS NULL OR library.id = $2)
              AND (
                  $4::timestamptz IS NULL
                  OR (open.since, open.id) < ($4, $5::uuid)
              )
            ORDER BY open.since DESC, open.id DESC
            LIMIT $6
            "#,
            reader.account,
            reader.library,
            section.word(),
            since,
            id,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().filter_map(WaitingRow::read).collect())
    }

    /// The same about one of them, if it still waits.
    pub async fn waits(&self, id: Uuid) -> Result<Option<Waiting>> {
        let row = sqlx::query_as!(
            WaitingRow,
            r#"
            SELECT open.id AS "id!", open.library_id AS "library_id!", open.path AS "path!",
                   open.section AS "section!", open.code, open.since AS "since!",
                   (library.enabled AND library.anime_profile AND library.private_owner_id IS NULL
                       AND library.library_type IN ('movies','tvshows')
                       AND current_setting('ferrex.catalog_anime',true) IS NOT DISTINCT FROM 'on') AS "local_review!"
            FROM ferrex.review_open open
            JOIN ferrex.libraries library ON library.id = open.library_id
            WHERE open.id = $1
            "#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(WaitingRow::read))
    }

    /// What somebody decided about, the latest first.
    pub async fn decided(
        &self,
        reader: Reader,
        after: After,
        limit: i64,
    ) -> Result<Vec<(Uuid, DateTime<Utc>)>> {
        let (at, id) = after.unzip();
        let rows = sqlx::query!(
            r#"
            SELECT said.id AS "id!", said.decided_at
            FROM ferrex.match_verdicts said
            JOIN ferrex.libraries library ON library.id = said.library_id
            WHERE ferrex.content_account_can_read_library($1, library.id)
              AND ($2::uuid IS NULL OR library.id = $2)
              AND (
                  $3::timestamptz IS NULL
                  OR (said.decided_at, said.id) < ($3, $4::uuid)
              )
            ORDER BY said.decided_at DESC, said.id DESC
            LIMIT $5
            "#,
            reader.account,
            reader.library,
            at,
            id,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.id, row.decided_at))
            .collect())
    }

    /// What these accounts are called.
    pub async fn names(
        &self,
        accounts: &[Uuid],
    ) -> Result<Vec<(Uuid, String)>> {
        let rows = sqlx::query!(
            "SELECT id, display_name FROM ferrex.users WHERE id = ANY($1)",
            accounts,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| (row.id, row.display_name))
            .collect())
    }

    /// The posters of films and series in the library.
    pub async fn posters(&self, titles: &[Uuid]) -> Result<Vec<(Uuid, Uuid)>> {
        let rows = sqlx::query!(
            r#"
            SELECT movie_id AS "id!", primary_poster_image_id AS "poster!"
            FROM ferrex.movie_metadata
            WHERE movie_id = ANY($1) AND primary_poster_image_id IS NOT NULL
            UNION ALL
            SELECT series_id, primary_poster_image_id
            FROM ferrex.series_metadata
            WHERE series_id = ANY($1) AND primary_poster_image_id IS NOT NULL
            "#,
            titles,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| (row.id, row.poster)).collect())
    }

    /// Whether somebody may see the library that something is in.
    pub async fn may_see(&self, account: Uuid, place: &Place) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            r#"
            SELECT ferrex.content_account_can_read_library($1, $2) AS "may!"
            "#,
            account,
            place.library_id.to_uuid(),
        )
        .fetch_one(&self.pool)
        .await?)
    }

    /// Enabled roots for a comparison. A scan or a role can have changed
    /// since the case was opened.
    pub async fn anime_paths(
        &self,
        account: Uuid,
        library: Uuid,
    ) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar!(
            r#"SELECT paths FROM ferrex.libraries WHERE id=$2 AND enabled AND anime_profile
                AND ferrex.content_account_can_read_library($1,id)"#,account,library
        ).fetch_optional(&self.pool).await?.unwrap_or_default())
    }

    /// The name of its library, and the folders in between.
    pub async fn whereabouts(&self, place: &Place) -> Result<Vec<String>> {
        let row = sqlx::query!(
            r#"
            -- With a slash at its end, the folder of the library itself is
            -- inside of it as well.
            SELECT name,
                   rtrim(ferrex.place_in(id, rtrim($2, '/') || '/'), '/')
                       AS "place!"
            FROM ferrex.libraries
            WHERE id = $1
            "#,
            place.library_id.to_uuid(),
            place.path,
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(Vec::new());
        };
        let mut names = vec![row.name];
        let folders = row.place.rsplit_once('/').map(|(folders, _)| folders);
        let folders = folders.into_iter().flat_map(|all| all.split('/'));
        names.extend(folders.filter(|one| !one.is_empty()).map(String::from));
        Ok(names)
    }

    /// What is in the folder of a series. Without a title, the episodes in it
    /// wait to be looked up.
    pub async fn holds(&self, place: &Place) -> Result<Holds> {
        let row = sqlx::query!(
            r#"
            SELECT count(DISTINCT episode.season_number) AS "seasons!",
                   count(DISTINCT episode.id) AS "episodes!",
                   (
                       SELECT count(*)
                       FROM ferrex.media_problems problem
                       WHERE problem.library_id = $1
                         AND problem.code = 'series_unresolved'
                         AND problem.resolved_at IS NULL
                         AND starts_with(problem.path, $2 || '/')
                   ) AS "unknown!"
            FROM ferrex.series_scan_state folder
            JOIN ferrex.episode_references episode
              ON episode.series_id = folder.series_id
            JOIN ferrex.media_files file
              ON file.id = episode.file_id
             AND starts_with(file.file_path, $2 || '/')
            WHERE folder.library_id = $1 AND folder.series_root_path = $2
            "#,
            place.library_id.to_uuid(),
            place.path,
        )
        .fetch_one(&self.pool)
        .await?;
        let (seasons, episodes) = match row.episodes {
            0 => (0, row.unknown),
            known => (row.seasons, known),
        };
        Ok(Holds {
            seasons: seasons.unsigned_abs(),
            episodes: episodes.unsigned_abs(),
        })
    }

    /// The other files that a decision about a title counts for, by their
    /// paths in the library: versions and copies of a film, or everything in
    /// the folders of a series. Without a title, that waits to be looked up.
    pub async fn along(&self, place: &Place) -> Result<Vec<String>> {
        let Some(subject) = place.subject else {
            return Ok(Vec::new());
        };
        let library = place.library_id.to_uuid();
        let mut connection = self.pool.acquire().await?;
        let others =
            others_of(&mut connection, library, subject, &place.path).await?;
        let mut paths: Vec<_> =
            others.into_iter().map(|other| other.path).collect();
        let is_folder = subject == Subject::Series;
        if is_folder {
            paths.push(place.path.clone());
        }
        Ok(sqlx::query_scalar!(
            r#"
            WITH files AS (
                SELECT one.path
                FROM unnest($2::text[]) AS one(path)
                WHERE NOT $3::boolean
                UNION
                SELECT file.file_path
                FROM unnest($2::text[]) AS one(path)
                JOIN ferrex.media_files file
                  ON starts_with(file.file_path, one.path || '/')
                WHERE file.library_id = $1 AND file.is_available
                  AND NOT EXISTS (
                      SELECT FROM ferrex.trailers kept
                      WHERE kept.file_id = file.id
                  )
                UNION
                SELECT problem.path
                FROM unnest($2::text[]) AS one(path)
                JOIN ferrex.media_problems problem
                  ON starts_with(problem.path, one.path || '/')
                WHERE problem.library_id = $1
                  AND problem.code = 'series_unresolved'
                  AND problem.resolved_at IS NULL
            )
            SELECT ferrex.place_in($1, files.path) AS "place!"
            FROM files
            ORDER BY 1
            "#,
            library,
            &paths,
            is_folder,
        )
        .fetch_all(&mut *connection)
        .await?)
    }

    /// The film or series in a library that has this number at TMDB, with its
    /// year.
    pub async fn title_of(
        &self,
        place: &Place,
        subject: Subject,
        tmdb_id: u64,
    ) -> Result<Option<(String, Option<i32>)>> {
        let library = place.library_id.to_uuid();
        let tmdb_id = i64::try_from(tmdb_id).unwrap_or_default();
        Ok(match subject {
            Subject::Film => sqlx::query!(
                r#"
                SELECT film.title AS "title!",
                       extract(year FROM about.release_date)::integer AS year
                FROM ferrex.movie_references film
                LEFT JOIN ferrex.movie_metadata about
                  ON about.movie_id = film.id
                WHERE film.library_id = $1 AND film.tmdb_id = $2
                "#,
                library,
                tmdb_id,
            )
            .fetch_optional(&self.pool)
            .await?
            .map(|row| (row.title, row.year)),
            Subject::Series => sqlx::query!(
                r#"
                SELECT series.title AS "title!",
                       extract(year FROM about.first_air_date)::integer AS year
                FROM ferrex.series
                LEFT JOIN ferrex.series_metadata about
                  ON about.series_id = series.id
                WHERE series.library_id = $1 AND series.tmdb_id = $2
                "#,
                library,
                tmdb_id,
            )
            .fetch_optional(&self.pool)
            .await?
            .map(|row| (row.title, row.year)),
        })
    }

    /// What it would change to give something this title. `now` is the one it
    /// has.
    pub async fn effect(
        &self,
        place: &Place,
        subject: Subject,
        now: Option<u64>,
        tmdb_id: u64,
    ) -> Result<Effect> {
        let replaces = match now.filter(|now| *now != tmdb_id) {
            Some(now) => self.title_of(place, subject, now).await?,
            None => None,
        };
        let joins = if now == Some(tmdb_id) {
            None
        } else {
            self.title_of(place, subject, tmdb_id).await?
        };
        let library = place.library_id.to_uuid();
        let others = {
            let mut connection = self.pool.acquire().await?;
            others_of(&mut connection, library, subject, &place.path).await?
        };
        let (files, people) = match subject {
            Subject::Film => {
                let people = sqlx::query_scalar!(
                    r#"
                    WITH film AS (
                        SELECT media_id AS id
                        FROM ferrex.media_files
                        WHERE library_id = $1 AND file_path = $2
                    )
                    SELECT count(DISTINCT seen.user_id) AS "people!"
                    FROM film
                    JOIN (
                        SELECT user_id, media_uuid AS id
                        FROM ferrex.user_watch_progress
                        UNION ALL
                        SELECT user_id, media_uuid
                        FROM ferrex.user_completed_media
                        UNION ALL
                        SELECT user_id, title_id
                        FROM ferrex.playback_history
                    ) seen ON seen.id = film.id
                    "#,
                    library,
                    place.path,
                )
                .fetch_one(&self.pool)
                .await?;
                (1 + others.len() as u64, people)
            }
            Subject::Series => {
                let mut episodes = self.holds(place).await?.episodes;
                for other in &others {
                    episodes += self.holds(other).await?.episodes;
                }
                let people = sqlx::query_scalar!(
                    r#"
                    WITH series AS (
                        SELECT known.id, known.tmdb_id
                        FROM ferrex.series_scan_state folder
                        JOIN ferrex.series known
                          ON known.id = folder.series_id
                        WHERE folder.library_id = $1
                          AND folder.series_root_path = $2
                    )
                    SELECT count(DISTINCT user_id) AS "people!"
                    FROM (
                        SELECT state.user_id
                        FROM series
                        JOIN ferrex.user_episode_state state
                          ON state.tmdb_series_id = series.tmdb_id
                        UNION ALL
                        SELECT seen.user_id
                        FROM series
                        JOIN ferrex.playback_history seen
                          ON seen.title_id = series.id
                    ) seen
                    "#,
                    library,
                    place.path,
                )
                .fetch_one(&self.pool)
                .await?;
                (episodes, people)
            }
        };
        Ok(Effect {
            files: files.max(1),
            replaces,
            joins,
            people: people.unsigned_abs(),
        })
    }

    /// Files without a title or with a doubtful one, in libraries that are not
    /// somebody's own.
    pub async fn unseen(&self) -> Result<Unseen> {
        let row = sqlx::query!(
            r#"
            SELECT count(*) AS "all!",
                   count(*) FILTER (
                       WHERE open.since > COALESCE(
                           (SELECT at FROM ferrex.review_looked), '-infinity'
                       )
                   ) AS "new!"
            FROM ferrex.review_open open
            JOIN ferrex.libraries library ON library.id = open.library_id
            WHERE open.section IN ('unmatched','doubtful')
              AND library.private_owner_id IS NULL
            "#
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(Unseen {
            all: row.all.unsigned_abs(),
            new: row.new.unsigned_abs(),
        })
    }

    /// Somebody has seen what was there at this time. That only counts if
    /// they may see everything that [`Self::unseen`] counts. Says whether it
    /// did.
    pub async fn looked(
        &self,
        reader: Reader,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        if reader.library.is_some() {
            return Ok(false);
        }
        let noted = sqlx::query!(
            r#"
            INSERT INTO ferrex.review_looked AS known (at)
            SELECT $2::timestamptz
            WHERE NOT EXISTS (
                SELECT FROM ferrex.libraries
                WHERE private_owner_id IS NULL
                  AND NOT ferrex.content_account_can_read_library($1, id)
            )
            ON CONFLICT (singleton) DO UPDATE
            SET at = GREATEST(known.at, EXCLUDED.at)
            "#,
            reader.account,
            at,
        )
        .execute(&self.pool)
        .await?;
        Ok(noted.rows_affected() > 0)
    }

    /// How many wait in each library that are not among its problems.
    pub async fn beside_problems(
        &self,
        account: Uuid,
    ) -> Result<Vec<(Uuid, u64)>> {
        let rows = sqlx::query!(
            r#"
            SELECT library.id, count(*) AS "count!"
            FROM ferrex.review_open open
            JOIN ferrex.libraries library ON library.id = open.library_id
            WHERE ferrex.content_account_can_read_library($1, library.id)
              AND open.section <> 'unreadable'
              AND NOT EXISTS (
                  SELECT
                  FROM ferrex.media_problems problem
                  WHERE problem.library_id = open.library_id
                    AND problem.path = open.path
                    AND problem.resolved_at IS NULL
                    AND problem.kind <> 'artwork'
              )
            GROUP BY library.id
            "#,
            account,
        )
        .fetch_all(&self.pool)
        .await?;
        let counted = rows.into_iter();
        Ok(counted
            .map(|row| (row.id, row.count.unsigned_abs()))
            .collect())
    }
}

struct WaitingRow {
    id: Uuid,
    library_id: Uuid,
    path: String,
    section: String,
    code: Option<String>,
    since: DateTime<Utc>,
    local_review: bool,
}

impl WaitingRow {
    fn read(self) -> Option<Waiting> {
        Some(Waiting {
            id: self.id,
            library_id: LibraryId(self.library_id),
            path: self.path,
            section: Section::parse(&self.section)?,
            problem: self.code.as_deref().and_then(ProblemCode::parse),
            since: self.since,
            local_review: self.local_review,
        })
    }
}

#[derive(Debug)]
pub struct ReleaseCount {
    pub library: Uuid,
    pub name: String,
    pub pending: u64,
    pub repairs: u64,
}
