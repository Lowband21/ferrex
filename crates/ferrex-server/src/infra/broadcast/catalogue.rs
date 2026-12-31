//! One atomic database commit for DVR state, catalogue visibility, playback
//! identity and any change of library. Only after it commits may files expire.
use super::{
    Settings,
    disk::Disk,
    guide::normalized,
    schedule::{Job, Ledger},
    wire::{Destination, Published, Status},
};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Timelike};
use ferrex_core::database::repositories::known_titles::follow_filed_episode;
use ferrex_model::playback::facts::MediaFacts;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub(super) struct Snapshot {
    pub revision: i64,
    pub ledger: Ledger,
}

impl Snapshot {
    /// Closed segment links are the durable capture journal. Between the
    /// first part and each half minute of media, keep the counters current
    /// for readers without rewriting a potentially large schedule. Any
    /// other change, including a warning or state transition, still commits.
    pub fn observe(&mut self, latest: &Job) {
        let Some(last) = self.ledger.jobs.get_mut(&latest.detail.id) else {
            return;
        };
        if last.detail.status == Status::Recording
            && latest.detail.status == Status::Recording
            && last.detail.bytes > 0
            && latest.detail.bytes >= last.detail.bytes
            && last.detail.duration_ms / 30_000
                == latest.detail.duration_ms / 30_000
        {
            last.detail.bytes = latest.detail.bytes;
            last.detail.duration_ms = latest.detail.duration_ms;
        }
    }
}

pub(crate) fn home(origin: Uuid, episodic: bool) -> Uuid {
    Uuid::new_v5(
        &origin,
        if episodic {
            b"recorded-series"
        } else {
            b"recorded-films"
        },
    )
}

pub(super) async fn server_id(pool: &PgPool) -> Result<Uuid> {
    Ok(sqlx::query_scalar!(
        "SELECT server_id FROM content_access_server WHERE singleton=true"
    )
    .fetch_one(pool)
    .await?)
}

pub(super) async fn configure(
    pool: &PgPool,
    settings: Option<&Settings>,
) -> Result<Snapshot> {
    let mut roots = vec![];
    let mut active = Vec::new();
    for source in settings.into_iter().flat_map(|s| &s.sources) {
        if !source.recordings_only
            && let Some(id) = source.origin()
        {
            active.push(id);
        }
        for episodic in [false, true] {
            let family = if episodic { "Series" } else { "Films" };
            let library = home(source.id, episodic);
            roots.push(json!({"origin":source.id,"library":library,
                "name":format!("Recordings · {} · {family}",source.name),
                "episodic":episodic,"everyone":source.all_users,"audience":source.users}));
        }
    }
    let folder = match settings {
        Some(config) => Some(
            ferrex_core::infra::media::catalog_file::resolve_configured_root(
                &config.storage.directory,
            )
            .await?
            .join(super::config::FOLDER),
        ),
        None => None,
    };
    let roots = json!({"libraries":roots,"folder":folder});
    let mut tx = pool.begin().await?;
    sqlx::query_scalar!(
        r#"SELECT ferrex.broadcast_configure($1) AS "configured!""#,
        &roots
    )
    .fetch_one(&mut *tx)
    .await?;
    ferrex_core::database::repositories::origins::set_live(&mut tx, &active)
        .await?;
    let row = sqlx::query!(
        "SELECT revision, ledger FROM ferrex.broadcast_state WHERE singleton"
    )
    .fetch_optional(&mut *tx)
    .await?;
    let mut snapshot = match row {
        Some(row) => Snapshot {
            revision: row.revision,
            ledger: serde_json::from_value(row.ledger)?,
        },
        None => Snapshot::default(),
    };
    if snapshot
        .ledger
        .recovery_windows(settings, chrono::Utc::now().timestamp())
    {
        snapshot.revision =
            persist(&mut tx, snapshot.revision, &snapshot.ledger).await?;
    }
    tx.commit().await?;
    Ok(snapshot)
}

async fn persist(
    conn: &mut PgConnection,
    prior: i64,
    planned: &Ledger,
) -> Result<i64> {
    let ledger = serde_json::to_value(planned)?;
    let revision = sqlx::query_scalar!(
        "INSERT INTO ferrex.broadcast_state AS b (revision,ledger) VALUES (1,$1) ON CONFLICT (singleton) DO UPDATE SET revision=b.revision+1,ledger=excluded.ledger WHERE b.revision=$2 RETURNING revision",
        ledger,
        prior
    )
    .fetch_optional(conn)
    .await?
    .context("Another server changed the recording schedule")?;
    ensure!(revision == prior + 1, "The recorder state was replaced");
    Ok(revision)
}

pub(super) async fn destinations(
    pool: &PgPool,
    owner: Uuid,
) -> Result<Vec<Destination>> {
    let value = sqlx::query_scalar!(
        r#"SELECT ferrex.broadcast_destinations($1) AS "choices!""#,
        owner
    )
    .fetch_one(pool)
    .await?;
    Ok(serde_json::from_value(value)?)
}

/// A recording date identifies this edition. A complete XMLTV production
/// date can independently supply the catalogue's release or first-air date.
/// Keep year-only values in the provenance without inventing a month or day.
fn programme_date(raw: Option<&str>) -> Option<String> {
    use chrono::NaiveDate;
    let text = raw?.trim();
    let format = match text.len() {
        8 => "%Y%m%d",
        10 => "%Y-%m-%d",
        _ => return None,
    };
    let date = NaiveDate::parse_from_str(text, format).ok()?;
    (date.year() > 0).then(|| date.to_string())
}

/// Keep guide categories searchable in local collections. Their keys are
/// stable between broadcasts and filings and fit in an exact JSON integer.
/// Leave the low range used for upstream catalogue genre IDs alone.
fn categories(labels: &[String]) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    labels
        .iter()
        .filter_map(|label| {
            let name = normalized(label);
            if name.is_empty() || !seen.insert(name.clone()) {
                return None;
            }
            let key = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("ferrex:broadcast:category:{name}").as_bytes(),
            );
            let local = 1u64 << 50;
            let id = local | (key.as_u128() as u64 & (local - 1));
            Some(json!({"id":id,"name":label.trim()}))
        })
        .collect()
}

fn document(
    job: &Job,
    disk: &Disk,
    target: Uuid,
    facts: Option<&MediaFacts>,
) -> Result<Value> {
    let video = facts.and_then(MediaFacts::main_video);
    let audio = facts.and_then(MediaFacts::main_audio);
    let recording = &job.detail;
    let p = &recording.programme;
    let item = recording.id;
    let file = Uuid::new_v5(&item, b"file");
    let path = disk.final_path(item);
    let date = chrono::DateTime::from_timestamp(p.start, 0)
        .context("Invalid broadcast time")?;
    let title = normalized(&p.title);
    let original = home(job.source, job.series());
    let series = Uuid::new_v5(
        &target,
        format!("recorded:{}:{title}", job.source).as_bytes(),
    );
    // Unnumbered daily episodes have a stable chronological order. A second
    // edition in the same slot is handled by the catalogue collision check.
    let sn = p.season.unwrap_or_else(|| {
        if p.episode.is_some() {
            1
        } else {
            date.year().clamp(1, 32767) as u16
        }
    });
    let en = p
        .episode
        .unwrap_or_else(|| (date.ordinal0() * 24 + date.hour() + 1) as u16);
    let season = Uuid::new_v5(&series, &sn.to_be_bytes());
    let edition = Uuid::new_v5(&series, item.as_bytes());
    let edition_season = Uuid::new_v5(&edition, &sn.to_be_bytes());
    let provenance = json!({
        "recording": item,
        "origin": job.source,
        "station": recording.station,
        "start": p.start,
        "genre": p.genre,
        "categories": p.categories,
        "date": p.date,
    });
    let technical = json!({
        "duration": recording.duration_ms as f64 / 1000.0,
        "container": "matroska",
        "file_size": recording.bytes,
        "bitrate": facts.and_then(|f| f.bit_rate),
        "width": video.map(|v| v.width),
        "height": video.map(|v| v.height),
        "video_codec": video.map(|v| &v.codec),
        "audio_codec": audio.map(|a| &a.codec),
        "framerate": video.and_then(|v| v.frames_per_second()),
        "bit_depth": video.map(|v| v.bit_depth),
        "color_primaries": video.and_then(|v| v.color.primaries.as_ref()),
        "color_transfer": video.and_then(|v| v.color.transfer.as_ref()),
        "color_space": video.and_then(|v| v.color.matrix.as_ref()),
        "broadcast": provenance,
    });
    Ok(json!({
        "item": item,
        "file": file,
        "origin": job.source,
        "home": original,
        "owner": job.owner,
        "library": target,
        "station": recording.station,
        "title": p.title,
        "subtitle": p.subtitle,
        "description": p.description,
        "aired": p.start,
        "bytes": recording.bytes,
        "original_date": programme_date(p.date.as_deref()),
        "genres": categories(&p.categories),
        "duration_ms": recording.duration_ms,
        "path": path.to_str().context("Recording path is not UTF-8")?,
        "filename": format!("{item}.mkv"),
        "series": job.series().then_some(series),
        "season": job.series().then_some(season),
        "edition_series": edition,
        "edition_season": edition_season,
        "season_number": sn,
        "episode_number": en,
        "technical": technical,
    }))
}

async fn place(
    conn: &mut PgConnection,
    doc: &Value,
) -> Result<Option<Published>> {
    let answer = sqlx::query_scalar!(
        r#"SELECT ferrex.broadcast_publish($1) AS "published?""#,
        doc
    )
    .fetch_one(conn)
    .await?;
    Ok(answer.map(serde_json::from_value).transpose()?)
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Change<'a> {
    Finish(Uuid, Option<&'a MediaFacts>),
    Retain(Uuid, Uuid),
    Expire(Uuid),
}

pub(super) async fn commit(
    pool: &PgPool,
    disk: &Disk,
    current: &mut Snapshot,
    mut next: Ledger,
    change: Option<Change<'_>>,
) -> Result<()> {
    if current.ledger == next && change.is_none() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    match change {
        Some(Change::Finish(id, _) | Change::Retain(id, _)) => {
            let job =
                next.jobs.get_mut(&id).context("The capture disappeared")?;
            let original = home(job.source, job.series());
            let selected = match change {
                Some(Change::Retain(_, library)) => {
                    ensure!(
                        library != original
                            && job.finished()
                            && !job.detail.permanent
                            && job.detail.media.is_some(),
                        "Only a completed, managed recording may change library"
                    );
                    Some(library)
                }
                _ => job.options.destination,
            };
            let target = selected.unwrap_or(original);
            let facts = match change {
                Some(Change::Finish(_, facts)) => facts,
                _ => None,
            };
            let mut published =
                place(&mut tx, &document(job, disk, target, facts)?).await?;
            if published.is_none()
                && matches!(change, Some(Change::Finish(..)))
                && target != original
            {
                // A revoked grant or incompatible target cannot turn the only
                // copy into an automatic cleanup candidate.
                job.detail.protected = true;
                job.detail.problem = Some(
                    "Library access changed. Protected in Recordings. Choose a compatible destination.".into(),
                );
                published =
                    place(&mut tx, &document(job, disk, original, facts)?)
                        .await?;
            }
            let media =
                published.context("Library type or audience changed")?;
            if let Some(old) = job.detail.media
                && let Some(series) = old.series.zip(media.series)
                && let Some(season) = old.season.zip(media.season)
            {
                follow_filed_episode(&mut tx, series, season).await?;
            }
            job.detail.media = Some(media);
            job.detail.permanent = media.library != original;
        }
        Some(Change::Expire(id)) => {
            let old = current
                .ledger
                .jobs
                .get(&id)
                .context("Unknown expired recording")?;
            ensure!(
                old.detail.status == Status::Deleted
                    && !old.detail.permanent
                    && !next.jobs.contains_key(&id),
                "Recording must be detached first"
            );
            ensure!(
                disk.reclaimable(id).await,
                "The retained edition cannot expire"
            );
            if old.recover_media.is_some() {
                let allowed = sqlx::query_scalar!(
                    r#"SELECT ferrex.broadcast_expire($1) AS "allowed!""#,
                    id
                )
                .fetch_one(&mut *tx)
                .await?;
                ensure!(allowed, "Recording is no longer managed");
            }
        }
        None => {}
    }
    for (id, job) in &next.jobs {
        let Some(old) = current.ledger.jobs.get(id) else {
            continue;
        };
        let hide = job.detail.status == Status::Deleted;
        if hide != (old.detail.status == Status::Deleted)
            && (old.detail.media.is_some() || old.recover_media.is_some())
        {
            let changed = sqlx::query_scalar!(
                r#"SELECT ferrex.broadcast_trash($1,$2) AS "changed!""#,
                *id,
                hide
            )
            .fetch_one(&mut *tx)
            .await?;
            ensure!(changed, "Recording is no longer managed");
        }
    }
    let revision = persist(&mut tx, current.revision, &next).await?;
    let filed = match change {
        Some(Change::Finish(id, _) | Change::Retain(id, _))
            if next.jobs.get(&id).is_some_and(|j| j.detail.permanent) =>
        {
            disk.seal(id).await?;
            Some(id)
        }
        _ => None,
    };
    tx.commit().await?;
    *current = Snapshot {
        ledger: next,
        revision,
    };
    if let Some(id) = filed {
        disk.filed(id).await;
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
