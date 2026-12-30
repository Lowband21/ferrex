//! Optional descriptive metadata for an already reviewed local title.
//! This never sets a provider watch id or changes a file or episode assignment.
use super::{MatchVerdicts, MediaError, PgConnection, Result, Subject, Uuid};
use crate::domain::scan::actors::provider::evidence::About;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Captured from one exact provider response. No network calls during scans.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub tmdb: u64,
    pub names: Vec<String>,
    original: Option<String>,
    overview: Option<String>,
    release: Option<NaiveDate>,
    minutes: Option<i32>,
    poster: Option<String>,
    backdrop: Option<String>,
}

fn text(raw: &str, max: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > max
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn image(raw: Option<&str>) -> Option<String> {
    let name = raw?.strip_prefix('/')?;
    (!name.is_empty()
        && name.len() <= 192
        && !name.contains("..")
        && name.bytes().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')
        }))
    .then(|| format!("/{name}"))
}

impl Attachment {
    pub fn new(
        id: u64,
        about: About,
        plot: Option<String>,
        release: Option<NaiveDate>,
    ) -> Option<Self> {
        let title = about.title;
        if id == 0 || id != title.tmdb_id || id > i32::MAX as u64 {
            return None;
        }
        let original = text(&title.original_name, 512);
        let mut names = vec![text(&title.name, 512)?];
        for name in original.iter().chain(about.other_names.iter()) {
            if names.len() == 32 {
                break;
            }
            if let Some(name) = text(name, 512)
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        let overview = plot.and_then(|raw| {
            let joined = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut end = joined.len().min(4096);
            while !joined.is_char_boundary(end) {
                end -= 1;
            }
            text(&joined[..end], 4096)
        });
        Some(Self {
            tmdb: id,
            names,
            original,
            overview,
            release,
            minutes: about
                .minutes
                .filter(|n| (1..=1440).contains(n))
                .map(|n| n as i32),
            poster: image(title.poster_path.as_deref()),
            backdrop: image(title.backdrop_path.as_deref()),
        })
    }

    fn decode(value: Value) -> Result<Self> {
        let data: Self = serde_json::from_value(value)?;
        if !(1..=i32::MAX as u64).contains(&data.tmdb)
            || !(1..=32).contains(&data.names.len())
            || data
                .names
                .iter()
                .chain(data.original.iter())
                .any(|n| text(n, 512).as_ref() != Some(n))
            || data
                .overview
                .as_ref()
                .is_some_and(|n| text(n, 4096).as_ref() != Some(n))
            || data.minutes.is_some_and(|n| !(1..=1440).contains(&n))
            || data.poster != image(data.poster.as_deref())
            || data.backdrop != image(data.backdrop.as_deref())
        {
            return Err(MediaError::InvalidMedia(
                "Invalid local title attachment".into(),
            ));
        }
        Ok(data)
    }
}

#[derive(Clone, Debug)]
pub struct ApprovedTitle {
    pub stamp: i64,
    pub subject: Subject,
    pub item: Uuid,
    pub linked: Option<Attachment>,
    pub joined: bool,
}

impl MatchVerdicts {
    pub async fn approved_title(
        &self,
        id: Uuid,
    ) -> Result<Option<ApprovedTitle>> {
        let row=sqlx::query!(r#"SELECT stamp AS "stamp!",subject AS "subject!",item_id AS "item!",link AS "link?",
                EXISTS(SELECT FROM ferrex.reviewed_watch_links x WHERE x.library_id=p.library_id AND x.subject_id=p.item_id) AS "joined!"
                FROM ferrex.profile_local_titles p WHERE p.id=$1"#,id)
            .fetch_optional(&self.pool).await?;
        row.map(|r| {
            Ok(ApprovedTitle {
                stamp: r.stamp,
                subject: if r.subject == "film" {
                    Subject::Film
                } else {
                    Subject::Series
                },
                item: r.item,
                joined: r.joined,
                linked: r.link.map(Attachment::decode).transpose()?,
            })
        })
        .transpose()
    }

    /// Bind to one approval. Replacing a link requires removing the old one
    /// first, and a changed or withdrawn proposal cannot be enriched.
    pub async fn attach(
        &self,
        id: Uuid,
        stamp: i64,
        by: Uuid,
        link: Option<&Attachment>,
    ) -> Result<bool> {
        let value = link.map(serde_json::to_value).transpose()?;
        let mut tx = self.pool.begin().await?;
        let row=sqlx::query!(r#"
            UPDATE ferrex.match_verdicts v SET
              before=CASE WHEN $4::jsonb IS NULL THEN v.before - 'link'
                          ELSE jsonb_set(v.before,'{link}',$4) END,
              decided_at=clock_timestamp(),decided_by=$3
              FROM ferrex.profile_local_titles p
             WHERE v.id=$1 AND p.id=v.id AND p.library_id=v.library_id AND v.verdict='local'
               AND ferrex.content_account_can_read_library($3,v.library_id)
               AND p.stamp=$2 AND (extract(epoch FROM v.decided_at)*1000000)::bigint=$2
               AND (v.before ? 'link')=($4::jsonb IS NULL)
               AND NOT EXISTS(SELECT FROM ferrex.reviewed_watch_links x
                    WHERE x.library_id=p.library_id AND x.subject_id=p.item_id)
            RETURNING p.item_id AS "item!",p.subject AS "subject!",v.library_id"#,id,stamp,by,value)
                .fetch_optional(&mut *tx).await?;
        let Some(row) = row else { return Ok(false) };
        let changed = write(
            &mut tx,
            row.library_id,
            row.item,
            row.subject == "film",
            link,
        )
        .await?;
        if !changed {
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }
}

/// Reapply only after the writer has locked the approval. A concurrent
/// detach then either wins before the scan or clears this exact write.
pub(crate) async fn reapply(
    db: &mut PgConnection,
    library: Uuid,
    item: Uuid,
    film: bool,
) -> Result<()> {
    let link=sqlx::query_scalar!(r#"SELECT before->'link' AS "link!" FROM ferrex.match_verdicts
        WHERE library_id=$1 AND verdict='local' AND before #>> '{decision,said,local_item}'=$2::uuid::text
          AND before ? 'link' AND before #>> '{decision,subject}'=$3"#,
        library,item,if film{"film"}else{"series"}).fetch_optional(&mut *db).await?;
    if let Some(value) = link {
        let link = Attachment::decode(value)?;
        if !write(db, library, item, film, Some(&link)).await? {
            return Err(MediaError::Conflict("Local title changed".into()));
        }
    }
    Ok(())
}

async fn write(
    db: &mut PgConnection,
    library: Uuid,
    item: Uuid,
    film: bool,
    link: Option<&Attachment>,
) -> Result<bool> {
    let original = link.and_then(|a| {
        a.original
            .as_deref()
            .or_else(|| a.names.first().map(String::as_str))
    });
    let overview = link.and_then(|a| a.overview.as_deref());
    let date = link.and_then(|a| a.release);
    let poster = link.and_then(|a| a.poster.as_deref());
    let backdrop = link.and_then(|a| a.backdrop.as_deref());
    let result = if film {
        sqlx::query!("UPDATE ferrex.movie_metadata m SET original_title=$3,overview=$4,release_date=$5,
                poster_path=$6,backdrop_path=$7,runtime=$8
             FROM ferrex.movie_references r WHERE r.library_id=$1 AND r.id=$2 AND r.tmdb_id IS NULL
                AND r.local_watch_id IS NOT NULL AND m.movie_id=r.id AND m.tmdb_id IS NULL",
                library,item,original,overview,date,poster,backdrop,link.and_then(|a|a.minutes))
        .execute(db).await?
    } else {
        sqlx::query!("UPDATE ferrex.series_metadata m SET original_name=$3,overview=$4,first_air_date=$5,
                poster_path=$6,backdrop_path=$7
             FROM ferrex.series s WHERE s.library_id=$1 AND s.id=$2 AND s.tmdb_id IS NULL
                AND s.local_watch_id IS NOT NULL AND m.series_id=s.id AND m.tmdb_id IS NULL",
                library,item,original,overview,date,poster,backdrop)
        .execute(db).await?
    };
    Ok(result.rows_affected() == 1)
}
