//! Scanner work is derived from completed generations. Network I/O never
//! owns a database connection. Cache hits and fresh comparisons use the
//! same commit fence, including current membership and Review edits.
use super::*;
use crate::domain::server_changes::{Change, Target};
use music_review::{
    Action, Album, Decision, Diagnostic, Page, Request, ReviewStage, Stage,
    Status,
};
use serde_json::{Value, json};
use uuid::Uuid;

pub const MAX_TRACKS: usize = 300;

#[derive(Debug)]
pub struct Member {
    pub item: Uuid,
    pub title: String,
    pub tags: MusicTags,
    pub embedded: MusicTags,
    pub exact: bool,
    pub ready: bool,
    pub edited: bool,
    pub titled: bool,
}

#[derive(Debug)]
pub struct Work {
    pub library: Uuid,
    pub album: Uuid,
    pub members: Vec<Member>,
    pub failures: i32,
    pub cached: bool,
    pub reviewed: bool,
    generation: i64,
    album_revision: i64,
    revision: i64,
    evidence: Vec<u8>,
    fence: Vec<u8>,
    previous: Option<Uuid>,
    /// An unfinished automatic comparison on exactly this set of local
    /// tracks. Review actions and any change of evidence invalidate it.
    partial: Option<(Album, Value)>,
}

impl Work {
    pub fn partial(&self) -> Option<(&Album, &Value)> {
        self.partial
            .as_ref()
            .map(|(album, choices)| (album, choices))
    }
}

#[derive(Debug)]
pub struct Comparison {
    pub album: Album,
    /// Release ID -> local item ID -> allow-listed metadata additions.
    pub choices: Value,
    pub retry_seconds: Option<i32>,
}

impl PostgresCatalogRepository {
    pub(crate) async fn queue_music(
        &self,
        library: LibraryId,
        generation: i64,
    ) -> Result<()> {
        self.require_family(LibraryFamily::Music)?;
        sqlx::query!("UPDATE ferrex.catalog_scans s SET music_generation=$2,music_after=NULL
            FROM ferrex.libraries l WHERE l.id=$1 AND l.enabled AND l.music_lookup
             AND l.library_type='music' AND l.private_owner_id IS NULL
             AND s.library_id=l.id AND s.generation=$2 AND s.completed_at IS NOT NULL",
            library.0,generation).execute(&self.pool).await?;
        Ok(())
    }

    /// Revalidated after waiting for the shared permit. Do not keep a
    /// connection open while the remote request is in progress.
    pub async fn music_reference_allowed(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<()> {
        self.require_family(LibraryFamily::Music)?;
        let mut tx = self.authorized(corpus, LibraryId(id)).await?;
        sqlx::query!("SELECT id FROM ferrex.libraries WHERE id=$1 AND enabled
            AND library_type='music' AND private_owner_id IS NULL AND music_lookup", id)
            .fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn album_status(
        tx: &mut PgConnection,
        library: Uuid,
        id: Uuid,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar!(r#"SELECT CASE
            WHEN m.chosen IS NOT NULL THEN 'Edition matched'
            WHEN m.skipped THEN 'Local tags kept'
            WHEN NOT l.music_lookup THEN NULL
            WHEN s.music_generation IS DISTINCT FROM s.generation OR s.completed_at IS NULL THEN 'Waiting for a completed scan'
            WHEN m.retry_at IS NOT NULL THEN 'Waiting to retry'
            WHEN m.album_id IS NOT NULL THEN 'Needs edition review'
            WHEN EXISTS (SELECT FROM ferrex.catalog_music_work w WHERE w.library_id=$1 AND w.album_id=$2) THEN 'Queued for matching'
            END AS "state?"
            FROM ferrex.libraries l
            LEFT JOIN ferrex.catalog_scans s ON s.library_id=l.id
            LEFT JOIN ferrex.catalog_music_current m ON m.library_id=l.id AND m.album_id=$2
            WHERE l.id=$1 AND l.enabled AND l.private_owner_id IS NULL AND l.library_type='music'"#,library,id)
            .fetch_optional(tx).await?.flatten())
    }

    pub async fn next_music_lookup(&self) -> Result<Option<Work>> {
        self.music_job(false).await
    }

    /// The walk must advance in UUID order. Only retries *behind* its
    /// cursor can be reordered without skipping unvisited albums.
    pub async fn music_job(&self, prefer_retry: bool) -> Result<Option<Work>> {
        self.require_family(LibraryFamily::Music)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let Some(row)=sqlx::query!(r#"WITH job AS MATERIALIZED (
            SELECT w.* FROM ferrex.catalog_music_work w
            JOIN ferrex.catalog_scans s USING (library_id)
            ORDER BY ((w.album_id<=s.music_after) IS TRUE)=$1 DESC,
                     CASE WHEN w.album_id<=s.music_after THEN w.retry_at END,
                     w.library_id,w.album_id LIMIT 1
        )
        SELECT w.library_id AS "library!",w.album_id AS "album!",w.generation AS "generation!",
               w.album_revision AS "album_revision!", w.revision AS "revision!",
               ferrex.catalog_music_evidence(w.library_id,w.album_id,false) AS "evidence!",
               ferrex.catalog_music_evidence(w.library_id,w.album_id,true) AS "fence!",
               m.evidence AS "previous?",m.chosen AS "chosen?",m.failures AS "failures?",m.reviewed AS "reviewed?",
               CASE WHEN m.retry_at<=now() AND m.choices ? '_search_v1'
                    THEN m.comparison END AS "partial?",
               CASE WHEN m.retry_at<=now() AND m.choices ? '_search_v1'
                    THEN m.choices END AS "choices?",
               -- Older workers saved TLS failures without a retry. A new
               -- opted-in scan may revisit these interruptions, but never
               -- override a decision or advance a scheduled retry.
               ((w.retry_at IS NULL OR w.retry_at>now()) AND
                (m.retry_at IS NOT NULL OR m.chosen IS NOT NULL OR m.skipped OR m.reviewed OR
                 m.comparison#>>'{diagnostic,status}' IS DISTINCT FROM 'tls')) AS "reusable!"
          FROM job w LEFT JOIN ferrex.catalog_music_matches m
            ON m.library_id=w.library_id AND m.album_id=w.album_id"#,prefer_retry)
            .fetch_optional(&mut *tx).await? else { return Ok(None) };
        let unchanged = row.previous.as_ref() == Some(&row.evidence);
        let cached = unchanged && row.reusable;
        let mut members = Vec::new();
        if !cached {
            let tracks=sqlx::query!(r#"SELECT child_id AS "item!",title AS "title!",tags AS "tags?",
                embedded AS "embedded?",exact_release AS "exact?",titled AS "titled!",
                (ready AND source_revision IS NOT NULL) IS TRUE AS "ready!",
                (title_pinned OR (correction-'prefer_cover')<>'{}'::jsonb) IS TRUE AS "edited!"
              FROM ferrex.catalog_music_members
             WHERE library_id=$1 AND album_id=$2 ORDER BY child_id LIMIT $3"#,
               row.library,row.album,MAX_TRACKS as i64+1).fetch_all(&mut *tx).await?;
            for track in tracks {
                members.push(Member {
                    item: track.item,
                    title: track.title,
                    ready: track.ready
                        && track.tags.is_some()
                        && track.embedded.is_some()
                        && track.exact.as_deref() != Some("false"),
                    titled: track.titled,
                    edited: track.edited,
                    exact: track.exact.as_deref() == Some("true"),
                    tags: track
                        .tags
                        .map(serde_json::from_value)
                        .transpose()?
                        .unwrap_or_default(),
                    embedded: track
                        .embedded
                        .map(serde_json::from_value)
                        .transpose()?
                        .unwrap_or_default(),
                });
            }
            members.sort_by_key(|m| {
                (m.tags.disc.unwrap_or(1), m.tags.track, m.item)
            });
        }
        tx.commit().await?;
        let partial = row
            .partial
            .zip(row.choices)
            .filter(|_| unchanged && !cached)
            .and_then(|(value, choices)| {
                let album = serde_json::from_value::<Album>(value).ok()?;
                (album.album == row.album
                    && album.diagnostic.is_some()
                    && album.chosen.is_none()
                    && !album.skipped)
                    .then_some((album, choices))
            });
        Ok(Some(Work {
            partial,
            library: row.library,
            album: row.album,
            generation: row.generation,
            album_revision: row.album_revision,
            revision: row.revision,
            evidence: row.evidence,
            fence: row.fence,
            previous: row.chosen,
            members,
            cached,
            reviewed: row.reviewed.unwrap_or(false),
            failures: if unchanged {
                row.failures.unwrap_or(0)
            } else {
                0
            },
        }))
    }

    async fn current_music_on(
        tx: &mut PgConnection,
        work: &Work,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS(
            SELECT FROM ferrex.catalog_music_work w
             WHERE library_id=$1 AND album_id=$2 AND generation=$3 AND album_revision=$4
               AND revision=$5 AND ferrex.catalog_music_evidence($1,$2,true)=$6
        ) AS "current!""#,work.library,work.album,work.generation,
            work.album_revision,work.revision,&work.fence).fetch_one(tx).await?)
    }

    /// Called *after* acquiring the process-wide provider permit.
    pub async fn music_lookup_allowed(&self, work: &Work) -> Result<bool> {
        self.require_family(LibraryFamily::Music)?;
        let mut conn = self.pool.acquire().await?;
        Self::current_music_on(&mut conn, work).await
    }

    /// A cache hit only advances the generation. It also advances the
    /// Review revision so a stale page cannot act on a later walk.
    pub async fn save_music_lookup(
        &self,
        work: &Work,
        result: Option<Comparison>,
    ) -> Result<()> {
        self.require_family(LibraryFamily::Music)?;
        let mut tx = self.pool.begin().await?;
        let lib = work.library;
        let id = work.album;
        let locked=sqlx::query!("SELECT i.id FROM ferrex.catalog_items i
            JOIN ferrex.libraries l ON l.id=i.library_id
            JOIN ferrex.catalog_scans s ON s.library_id=l.id
            WHERE l.id=$1 AND i.id=$2 AND l.enabled AND l.music_lookup AND s.generation=$3
              AND i.revision=$4 FOR SHARE OF l FOR UPDATE OF s,i",
            lib,id,work.generation,work.album_revision).fetch_optional(&mut *tx).await?;
        if locked.is_none() || !Self::current_music_on(&mut tx, work).await? {
            return Err(conflict());
        }
        if work.cached {
            sqlx::query!("UPDATE ferrex.catalog_music_matches SET
                generation=$3,album_revision=$4,revision=revision+1 WHERE library_id=$1 AND album_id=$2",
                lib,id,work.generation,work.album_revision).execute(&mut *tx).await?;
        } else {
            let result = result.ok_or_else(invalid)?;
            let chosen = result.album.chosen;
            let failures = if result.retry_seconds.is_some() {
                work.failures.saturating_add(1)
            } else {
                0
            };
            sqlx::query!("INSERT INTO ferrex.catalog_music_matches AS m
                (library_id,album_id,generation,album_revision,evidence,comparison,choices,chosen,retry_at,failures)
                VALUES ($1,$2,$3,$4,$5,$6,$7,$8,clock_timestamp()+$9::integer*interval '1 second',$10)
                ON CONFLICT(library_id,album_id) DO UPDATE SET
                    generation=excluded.generation,album_revision=excluded.album_revision,revision=m.revision+1,
                    evidence=excluded.evidence,comparison=excluded.comparison,choices=excluded.choices,
                    chosen=excluded.chosen,skipped=false,retry_at=excluded.retry_at,failures=excluded.failures",
                lib,id,work.generation,work.album_revision,&work.evidence,serde_json::to_value(result.album)?,
                result.choices,chosen,result.retry_seconds,failures).execute(&mut *tx).await?;
            if chosen.is_some() || work.previous.is_some() {
                Self::publish_music(&mut tx, lib, id).await?;
            }
        }
        sqlx::query!("UPDATE ferrex.catalog_scans SET music_after=greatest(music_after,$2)
            WHERE library_id=$1 AND generation=$3",lib,id,work.generation).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn publish_music(
        tx: &mut PgConnection,
        lib: Uuid,
        id: Uuid,
    ) -> Result<()> {
        sqlx::query!(
            "SELECT ferrex.catalog_publish_music_match($1,$2)",
            lib,
            id
        )
        .execute(tx)
        .await?;
        Ok(())
    }

    async fn decide_music(
        tx: &mut PgConnection,
        library: Uuid,
        decision: &Decision,
    ) -> Result<()> {
        let id = decision.album;
        let row=sqlx::query!(r#"SELECT m.chosen AS "chosen?",m.skipped AS "skipped!",
                m.comparison AS "comparison!", l.music_lookup
             FROM ferrex.catalog_music_review m
             JOIN ferrex.catalog_items i ON i.library_id=m.library_id AND i.id=m.album_id
             JOIN ferrex.libraries l ON l.id=m.library_id
             JOIN ferrex.catalog_scans s ON s.library_id=m.library_id
            WHERE m.library_id=$1 AND m.album_id=$2 AND m.revision=$3
            FOR SHARE OF l,s FOR UPDATE OF i"#,library,id,decision.revision)
            .fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        let decided = row.skipped || row.chosen.is_some();
        let mut comparison: Album = serde_json::from_value(row.comparison)?;
        let (chosen, skipped) = match decision.action {
            Action::Choose(release)
                if !decided
                    && row.music_lookup
                    && comparison
                        .candidates
                        .iter()
                        .any(|c| c.id == release && c.selectable) =>
            {
                comparison.reason = "Release chosen in Review.".into();
                (Some(release), false)
            }
            Action::Retry
                if !decided
                    && row.music_lookup
                    && comparison
                        .diagnostic
                        .as_ref()
                        .is_some_and(Diagnostic::can_retry) =>
            {
                comparison.reason = "Another comparison is queued.".into();
                (None, false)
            }
            Action::Skip if !decided => (None, true),
            Action::Undo if decided => {
                comparison.reason =
                    "Decision undone. Choose a release or skip this album."
                        .into();
                (None, false)
            }
            _ => return Err(conflict()),
        };
        let retry = decision.action == Action::Retry;
        comparison.diagnostic = None;
        let changed = sqlx::query!(
            "UPDATE ferrex.catalog_music_matches SET revision=revision+1,
            chosen=$4,skipped=$5,comparison=$6,
            retry_at=CASE WHEN $7 AND retry_at IS NULL THEN now() END,
            reviewed=reviewed OR NOT $7
            WHERE library_id=$1 AND album_id=$2 AND revision=$3 AND (NOT $7 OR retry_at IS NULL)",
            library,
            id,
            decision.revision,
            chosen,
            skipped,
            serde_json::to_value(comparison)?, retry
        )
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
        if row.chosen != chosen {
            Self::publish_music(tx, library, id).await?;
        }
        Ok(())
    }

    pub async fn review_music(
        &self,
        corpus: &AuthorizedCorpus,
        request: &Request,
    ) -> Result<Page> {
        self.require_family(LibraryFamily::Music)?;
        // Validate before a combined decision and page read. The filter only
        // applies to cached comparisons and is never used for a provider call.
        if request.query.as_ref().is_some_and(|q| {
            q.len() > 256
                || q.trim().is_empty()
                || q.chars().any(char::is_control)
        }) {
            return Err(invalid());
        }
        let query = request.query.as_deref().map(str::trim);
        let filters = request.filters.unwrap_or_default();
        if request.decided && filters.stage.is_some() {
            return Err(invalid());
        }
        let waiting = filters.stage.map(|stage| stage == ReviewStage::Waiting);
        let library = LibraryId(request.library);
        let mut tx = self.authorized(corpus, library).await?;
        let config=sqlx::query!("SELECT name, music_lookup FROM ferrex.libraries
             WHERE id=$1 AND enabled AND private_owner_id IS NULL AND library_type='music'",
             library.0).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let name = config.name;
        if let Some(decision) = &request.decision {
            Self::decide_music(&mut tx, library.0, decision).await?;
            self.author.with_account(Some(corpus.account_id())).record(&mut *tx,Change::new(
                "library.review",Target::library(library,&name),format!("Reviewed a Music release in {name}")
            ).after(json!({"album":decision.album,"action":decision.action}))).await?;
        }
        let rows=sqlx::query!(r#"SELECT comparison AS "comparison!",revision AS "revision!",
              chosen AS "chosen?",skipped AS "skipped!",retry_at AS "retry_at?",
              (SELECT f.retry_at FROM ferrex.catalog_music_fronts f
                 WHERE f.library_id=m.library_id AND f.item_id=m.album_id AND f.picture IS NULL
                   AND f.release_id=ferrex.catalog_tagged_release(m.library_id,m.album_id)
                   AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork a WHERE a.library_id=m.library_id
                                   AND a.item_id=m.album_id AND a.slot='cover')) AS "cover_retry?"
            FROM ferrex.catalog_music_review m WHERE library_id=$1 AND ($2::uuid IS NULL OR album_id>$2)
              AND (chosen IS NOT NULL OR skipped)=$3
              AND (NOT $5 OR NOT EXISTS (
                    SELECT FROM ferrex.catalog_artwork a
                     WHERE a.library_id=m.library_id AND a.item_id=m.album_id AND a.slot='cover'))
              AND ($6::bool IS NULL OR ($7 AND (m.retry_at IS NOT NULL)=$6))
              AND ($6 IS DISTINCT FROM false OR EXISTS (
                    SELECT FROM jsonb_array_elements(m.comparison->'candidates') c
                     WHERE c->'selectable'='true'::jsonb AND m.choices ? (c->>'id')))
              AND ($4::text IS NULL
                   OR strpos(lower(comparison->>'title'),lower($4))>0
                   OR strpos(lower(comparison->>'artist'),lower($4))>0)
            ORDER BY album_id LIMIT 6"#,
            library.0,request.after,request.decided,query,filters.missing_cover,waiting,config.music_lookup).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        let mut page = Page {
            lookup_disabled: !config.music_lookup,
            filters: Some(filters),
            items: vec![],
            next: None,
        };
        let mut bytes = 0;
        for row in rows {
            if !page.items.is_empty()
                && (page.items.len() == 5 || bytes >= 256 * 1024)
            {
                page.next = page.items.last().map(|a| a.album);
                break;
            }
            let mut album: Album = serde_json::from_value(row.comparison)?;
            album.revision = row.revision;
            album.chosen = row.chosen;
            album.skipped = row.skipped;
            if let Some(when) = row.retry_at {
                let diagnostic = album.diagnostic.get_or_insert_with(|| {
                    Diagnostic::new(Stage::Release, Status::Cooldown)
                });
                diagnostic.retry_at = Some(when);
            }
            album.cover = row.cover_retry.map(|when| Diagnostic {
                retry_at: Some(when),
                ..Diagnostic::new(Stage::Cover, Status::CoverMiss)
            });
            bytes += serde_json::to_vec(&album)?.len();
            page.items.push(album);
        }
        Ok(page)
    }
}
