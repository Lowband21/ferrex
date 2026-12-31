//! Durable inventory. A generation owns both publication and negative
//! evidence from a complete walk. No transaction stays open across a probe.
use super::*;
use crate::{
    domain::scan::catalog::{Candidate, Inspection, Selection, StreamFacts},
    infra::media::catalog_file::Observation,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

mod archive;
mod arrivals;
pub(crate) use archive::CoverCandidate;
mod corrections;
pub use corrections::ReviewInput;
mod cues;
mod grouping;
mod pending;
mod playlists;
mod provider_art;
mod publish;
pub use provider_art::ProviderPicture;
mod retag;
mod slices;
mod summaries;

enum Publication {
    Published,
    Unchanged,
    AwaitingReview,
    Invalid,
}

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct Inventory {
    pub library: LibraryId,
    pub generation: i64,
    pub anime_lookup: AnimeLookup,
    pub music_lookup: bool,
    had_audio: bool,
    roots: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Previous {
    id: AssetId,
    root: PathBuf,
    relative: PathBuf,
    observed: Observation,
    facts: Option<StreamFacts>,
    available: bool,
    item: Option<ItemId>,
    curated: bool,
    pending: bool,
    arrival: bool,
    confirming: bool,
    metadata_key: Option<String>,
}

impl Previous {
    fn moved_recording(&self, candidate: &Candidate) -> bool {
        candidate.family == LibraryFamily::Music
            && (self.root != candidate.root
                || self.relative != candidate.relative)
            && !self.curated
            && self.item.is_some()
            && self
                .facts
                .as_ref()
                .is_some_and(|f| f.content == Content::Audio)
    }

    // A unique file key is only a candidate. The volume may reuse the
    // number after a delete. Do not borrow a review decision from a path
    // the operator is no longer reviewing.
    fn verified_move(&self, incoming: &Inspection) -> bool {
        !self.pending
            && self.observed.file_key.is_some()
            && self.observed.file_key == incoming.candidate.observed.file_key
            && incoming.item.as_ref().is_some_and(|item| {
                !item.metadata_invalid && item.kind == ItemKind::Recording
            })
            && self
                .facts
                .as_ref()
                .zip(incoming.streams.as_ref())
                .is_some_and(|(old, new)| old.same_recording(new))
    }
}

pub(crate) struct Inspected {
    previous: Option<Previous>,
    result: Inspection,
    changed: bool,
}

pub(crate) struct VerifiedRelease {
    patch: LocalCorrection,
    by_id: bool,
}

impl Inspected {
    pub(crate) async fn identify(
        &self,
        matcher: &mut dyn crate::domain::scan::catalog::AnimePass,
    ) -> Option<std::result::Result<VerifiedRelease, TmdbIssue>> {
        if self.result.candidate.family != LibraryFamily::MixedVideo
            || self
                .previous
                .as_ref()
                .is_some_and(|p| p.curated || p.pending || p.item.is_some())
        {
            return None;
        }
        Some(match self.result.anime_query().await {
            Some(query) => {
                matcher.identify(&query).await.map(|patch| VerifiedRelease {
                    patch,
                    by_id: query.tmdb.is_some(),
                })
            }
            None => Err(TmdbIssue::Query),
        })
    }

    pub(crate) async fn confirm(
        &mut self,
        tools: &crate::domain::scan::catalog::MediaTools,
    ) -> Result<bool> {
        if tokio::time::timeout(
            Duration::from_secs(3),
            self.result.verify_anime_query(),
        )
        .await
        .map_err(|_| conflict())?
        {
            return Ok(true);
        }
        // A sidecar changed while the remote request was outstanding.
        // Re-read the local proposal once, without retrying the provider.
        // resolve also checks the original file stamp before admitting it.
        let streams = self.result.streams.take().ok_or_else(conflict)?;
        self.result = self
            .result
            .candidate
            .clone()
            .resolve(tools, Some(streams))
            .await?;
        Ok(false)
    }
}

enum Decision {
    Local(Option<TmdbIssue>),
    Reviewed(ItemId, i64),
    Verified(Box<VerifiedRelease>),
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(invalid)
}

impl PostgresCatalogRepository {
    pub(crate) async fn dependent_files(
        &self,
        library: LibraryId,
        root: &Path,
        paths: &[String],
    ) -> Result<Vec<PathBuf>> {
        let root = text(root)?;
        let files=sqlx::query_scalar!(
            r#"SELECT a.relative_path AS "path!" FROM ferrex.catalog_local_bindings b
               JOIN ferrex.catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
              WHERE b.library_id=$1 AND a.root_path=$2 AND b.dependencies && $3
              UNION
             SELECT a.relative_path FROM ferrex.catalog_anime_proposals p
               JOIN ferrex.catalog_assets a ON a.library_id=p.library_id AND a.id=p.asset_id
              WHERE p.library_id=$1 AND a.root_path=$2 AND p.dependencies && $3
              UNION
             SELECT a.relative_path FROM ferrex.catalog_assets a
               JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
              WHERE a.library_id=$1 AND a.root_path=$2 AND a.relative_path=ANY($3)
                AND a.media_type LIKE 'audio/%'"#,
            library.0,root,paths
        ).fetch_all(&self.pool).await?;
        Ok(files.into_iter().map(PathBuf::from).collect())
    }

    pub(crate) async fn start_inventory(
        &self,
        source: &CatalogSource,
    ) -> Result<Inventory> {
        let paths: Vec<_> = source
            .roots
            .iter()
            .map(|p| text(p).map(str::to_owned))
            .collect::<Result<_>>()?;
        let run=sqlx::query!(
            r#"INSERT INTO ferrex.catalog_scans AS s(library_id,generation)
               SELECT id,1 FROM ferrex.libraries WHERE id=$1 AND library_type=$2 AND paths=$3 AND enabled
               ON CONFLICT(library_id) DO UPDATE SET generation=s.generation+1,
                   started_at=clock_timestamp(),completed_at=NULL
               RETURNING generation AS "generation!",
                   (SELECT l.music_lookup FROM ferrex.libraries l WHERE l.id=$1) AS "music_lookup!",
                   (SELECT l.anime_lookup FROM ferrex.libraries l WHERE l.id=$1) AS "choice?",
                  EXISTS(SELECT FROM ferrex.catalog_assets a WHERE a.library_id=$1 AND a.content='audio'
                    AND a.probe_version=2 AND a.probe_notes ? 'audio_digest') AS "had_audio!""#,
            source.id.0,source.family.code(),&paths
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?;
        Ok(Inventory {
            library: source.id,
            generation: run.generation,
            music_lookup: run.music_lookup,
            had_audio: run.had_audio,
            roots: paths,
            anime_lookup: run
                .choice
                .as_deref()
                .and_then(AnimeLookup::from_code)
                .unwrap_or_default(),
        })
    }

    async fn current_scan(
        &self,
        run: &Inventory,
    ) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SELECT s.generation FROM ferrex.catalog_scans s JOIN ferrex.libraries l ON l.id=s.library_id
             WHERE s.library_id=$1 AND s.generation=$2 AND s.completed_at IS NULL AND l.enabled FOR SHARE OF s,l",
            run.library.0,run.generation
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        Ok(tx)
    }

    async fn previous(
        &self,
        run: &Inventory,
        candidate: &Candidate,
    ) -> Result<Option<Previous>> {
        let root = text(&candidate.root)?;
        let relative = text(&candidate.relative)?;
        let mut rows=sqlx::query!(
            r#"SELECT a.id,a.root_path,a.relative_path,a.byte_len,a.modified_ns,a.file_key,
                      a.content,a.media_type,a.duration_ms,a.audio_codec,a.video_codec,a.available,
                      a.embedded_title,a.embedded_artist,a.embedded_album,a.attached_picture,a.probe_version,a.probe_notes,a.issue,
                      b.item_id AS "item?",b.metadata_key AS "metadata_key?",
                CASE WHEN a.issue='audio_arrival' THEN EXISTS(SELECT FROM ferrex.catalog_audio_arrivals m
                   WHERE m.library_id=a.library_id AND m.asset_id=a.id AND m.decision IS NOT NULL)
                   ELSE false END AS "confirming!",
                      (b.item_id IS NULL AND EXISTS(
                        SELECT FROM ferrex.catalog_parts p WHERE p.library_id=a.library_id AND p.asset_id=a.id
                      )) AS "curated!"
                 FROM ferrex.catalog_assets a
                 LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
                WHERE a.library_id=$1 AND ((a.root_path=$2 AND a.relative_path=$3) OR a.file_key=$4)
                ORDER BY (a.root_path=$2 AND a.relative_path=$3) DESC LIMIT 2"#,
            run.library.0,root,relative,candidate.observed.file_key
        ).fetch_all(&self.pool).await?.into_iter();
        let Some(row) = rows.next() else {
            return Ok(None);
        };
        let observed = Observation {
            byte_len: row.byte_len,
            modified_ns: row.modified_ns,
            file_key: row.file_key,
        };
        if row.root_path != root || row.relative_path != relative {
            // A copy or hard link is an independent item. Reuse an identity
            // only if the old location is verifiably gone on a mounted root.
            // A volume change can preserve (or reuse) a file key. Never
            // inspect a previous location outside this inventory. For
            // recordings in different roots, wait for the complete walk
            // so a temporarily empty mount cannot prove a move.
            if row.root_path != root
                && (!run.roots.contains(&row.root_path)
                    || candidate.family == LibraryFamily::Music
                        && row.content.as_deref() == Some("audio"))
            {
                return Ok(None);
            }
            let prior_root = Path::new(&row.root_path);
            let may_be_retagged = candidate.family == LibraryFamily::Music
                && row.item.is_some()
                && !row.curated
                && row.probe_version == 2
                && row.content.as_deref() == Some("audio");
            if row.issue.as_deref() == Some("audio_arrival")
                || rows.next().is_some()
                || (candidate.observed != observed && !may_be_retagged)
                || !tokio::fs::metadata(prior_root)
                    .await
                    .is_ok_and(|m| m.is_dir())
                || !matches!(tokio::fs::symlink_metadata(prior_root.join(&row.relative_path)).await,
                    Err(error) if error.kind()==std::io::ErrorKind::NotFound)
            {
                return Ok(None);
            }
        }
        let facts = match (row.content, row.media_type) {
            (Some(code), Some(media_type)) if row.probe_version == 2 => {
                Some(StreamFacts {
                    content: Content::from_code(&code).ok_or_else(invalid)?,
                    media_type,
                    notes: serde_json::from_value(row.probe_notes)?,
                    duration_ms: row.duration_ms,
                    audio_codec: row.audio_codec,
                    video_codec: row.video_codec,
                    title: row.embedded_title,
                    artist: row.embedded_artist,
                    album: row.embedded_album,
                    attached_picture: row
                        .attached_picture
                        .map(|index| index as u32),
                })
            }
            _ => None,
        };
        Ok(Some(Previous {
            id: AssetId(row.id),
            root: row.root_path.into(),
            relative: row.relative_path.into(),
            observed,
            facts,
            available: row.available,
            curated: row.curated,
            confirming: row.confirming,
            arrival: row.issue.as_deref() == Some("audio_arrival"),
            pending: row.issue.as_deref() == Some("replacement_pending"),
            item: row.item.map(ItemId),
            metadata_key: row.metadata_key,
        }))
    }

    pub(crate) async fn inspect_asset(
        &self,
        run: &Inventory,
        candidate: Candidate,
        tools: &crate::domain::scan::catalog::MediaTools,
        notified: bool,
        confirm_release: bool,
    ) -> Result<Inspected> {
        let mut previous = self.previous(run, &candidate).await?;
        let moved = previous
            .as_ref()
            .is_some_and(|p| p.moved_recording(&candidate));
        // Some taggers restore the timestamp after an in-place write.
        // A matching stat cannot override a notification for the audio
        // file itself. A pending replacement must be checked again even
        // if its stamp matches the retained, unavailable original.
        let recheck = candidate.family == LibraryFamily::Music
            && previous.as_ref().is_some_and(|p| {
                (notified || p.pending || moved || p.confirming)
                    && p.facts
                        .as_ref()
                        .is_some_and(|f| f.content == Content::Audio)
            });
        let mut cached = previous
            .as_ref()
            .filter(|p| !recheck && p.observed == candidate.observed)
            .and_then(|p| p.facts.clone());
        if confirm_release && let Some(facts) = &mut cached {
            tools.confirm_release(facts, &candidate).await;
        }
        if let Some(facts) = &mut cached
            && facts.notes.embedded_cover == Some(true)
        {
            // A restored or detached catalog may still have probe notes
            // without the corresponding image. Never skip repair in that case.
            let stored = if let Some(item) =
                previous.as_ref().and_then(|p| p.item)
            {
                sqlx::query!(
                    "SELECT slot,width,height,revision FROM ferrex.catalog_artwork
              WHERE library_id=$1 AND item_id=$2 ORDER BY slot",
                    run.library.0, item.0
                ).fetch_all(&self.pool).await?.iter().any(|a| a.slot == "cover")
            } else {
                false
            };
            if !stored {
                facts.notes.embedded_cover = None;
            }
        }
        let result = candidate.resolve(tools, cached).await?;
        if moved && !previous.as_ref().is_some_and(|p| p.verified_move(&result))
        {
            // A different recording at a new location gets a new identity.
            // A successful complete walk will retire the missing location.
            previous = None;
        }
        let changed = previous.as_ref().is_some_and(|p| {
            moved
                || p.observed != result.candidate.observed
                || (recheck
                    && (p.facts != result.streams
                        || !result
                            .streams
                            .as_ref()
                            .is_some_and(|f| f.notes.audio_digest.is_some())))
        });
        Ok(Inspected {
            previous,
            result,
            changed,
        })
    }

    pub(crate) async fn admit(
        &self,
        run: &Inventory,
        inspection: Inspected,
        report: &mut ScanReport,
        verified: Option<std::result::Result<VerifiedRelease, TmdbIssue>>,
    ) -> Result<()> {
        let tx = self.current_scan(run).await?;
        self.admit_on(tx, run, inspection, report, verified, false)
            .await
    }

    async fn admit_on(
        &self,
        mut tx: Transaction<'_, Postgres>,
        run: &Inventory,
        inspection: Inspected,
        report: &mut ScanReport,
        verified: Option<std::result::Result<VerifiedRelease, TmdbIssue>>,
        resolved: bool,
    ) -> Result<()> {
        let Inspected {
            mut previous,
            result,
            changed,
        } = inspection;
        let library = run.library.0;
        let candidate = &result.candidate;
        let stamp = &candidate.observed;
        let root = text(&candidate.root)?;
        let relative = text(&candidate.relative)?;
        let asset = previous.as_ref().map_or_else(AssetId::generate, |p| p.id);
        if !resolved {
            report.inspected += 1;
        }
        let stage = !resolved
            && run.had_audio
            && candidate.family == LibraryFamily::Music
            && previous
                .as_ref()
                .is_none_or(|p| p.item.is_none() && !p.curated)
            && Self::possible_move(&mut tx, run, &result).await?;
        let retag = if let Some(prior) = &previous
            && candidate.family == LibraryFamily::Music
            && !prior.curated
            && prior.item.is_some()
            && (prior.pending || changed)
        {
            if resolved {
                // A reviewed recording may deliberately change catalog IDs.
                // It still has to be the same audio on the same time base.
                if prior.pending
                    || !prior.moved_recording(candidate)
                    || !prior
                        .facts
                        .as_ref()
                        .zip(result.streams.as_ref())
                        .is_some_and(|(a, b)| a.same_audio(b))
                {
                    return Err(conflict());
                }
                true
            } else {
                Self::retag(&mut tx, run, prior, &result).await?
            }
        } else {
            false
        };
        if retag && let Some(prior) = &mut previous {
            // Reproject tags and fence old stream grants. Keep the item,
            // edition, placements, viewer facts and offline play receipts.
            prior.metadata_key = None;
            let target = prior.item.ok_or_else(invalid)?;
            sqlx::query!("DELETE FROM ferrex.catalog_leases WHERE library_id=$1 AND item_id=$2",
                library,target.0).execute(&mut *tx).await?;
        }
        let previous = previous.as_ref();
        if let Some(prior) = previous {
            if !retag && (prior.curated || prior.item.is_some()) && changed {
                // Never give the replacement bytes the original's history.
                sqlx::query!("UPDATE ferrex.catalog_assets SET issue='replacement_pending',
                      seen_generation=$3,available=false,missing_since=NULL WHERE library_id=$1 AND id=$2",
                      library,asset.0,run.generation).execute(&mut *tx).await?;
                if prior.available {
                    Self::invalidate_assets(&mut tx, library, &[asset.0])
                        .await?;
                }
                tx.commit().await?;
                report.quarantined += 1;
                return Ok(());
            }
            if prior.root != candidate.root
                || prior.relative != candidate.relative
            {
                let old_root = text(&prior.root)?;
                let old_path = text(&prior.relative)?;
                sqlx::query!("INSERT INTO ferrex.catalog_asset_locations(library_id,asset_id,root_path,relative_path,generation)
                      VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
                      library,asset.0,old_root,old_path,run.generation).execute(&mut *tx).await?;
            }
        }
        let facts = result.streams.as_ref();
        let issue = match (&result.item, facts) {
            _ if stage => Some("audio_arrival"),
            (None, None) => Some("probe_failed"),
            (None, Some(_)) => Some("family_mismatch"),
            (Some(item), _) if item.metadata_invalid => {
                Some("invalid_metadata")
            }
            (Some(item), _)
                if item
                    .artwork
                    .iter()
                    .any(|a| matches!(a.selection, Selection::Invalid)) =>
            {
                Some("invalid_artwork")
            }
            _ => None,
        };
        let ready = result.item.is_some() && !stage;
        let notes = match facts {
            Some(f)
                if matches!(
                    candidate.family,
                    LibraryFamily::Music | LibraryFamily::MixedVideo
                ) =>
            {
                serde_json::to_value(&f.notes)?
            }
            _ => serde_json::json!({}),
        };
        sqlx::query!(
            "INSERT INTO ferrex.catalog_assets AS a(library_id,id,root_path,relative_path,byte_len,
                modified_ns,file_key,content,media_type,duration_ms,audio_codec,video_codec,
                embedded_title,embedded_artist,embedded_album,attached_picture,available,issue,seen_generation,probe_version,probe_notes)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,2,$21)
             ON CONFLICT(library_id,id) DO UPDATE SET root_path=excluded.root_path,relative_path=excluded.relative_path,
                byte_len=excluded.byte_len,modified_ns=excluded.modified_ns,file_key=excluded.file_key,
                content=excluded.content,media_type=excluded.media_type,duration_ms=excluded.duration_ms,
                audio_codec=excluded.audio_codec,video_codec=excluded.video_codec,
                embedded_title=excluded.embedded_title,embedded_artist=excluded.embedded_artist,
                embedded_album=excluded.embedded_album,attached_picture=excluded.attached_picture,
                available=excluded.available,issue=excluded.issue,seen_generation=excluded.seen_generation,
                probe_version=excluded.probe_version,probe_notes=excluded.probe_notes,
                revision=a.revision+CASE WHEN $20 THEN 1 ELSE 0 END,missing_since=NULL",
            library,asset.0,root,relative,stamp.byte_len,stamp.modified_ns,stamp.file_key,
            facts.map(|f|f.content.code()),facts.map(|f|f.media_type.as_str()),
            facts.and_then(|f|f.duration_ms), facts.and_then(|f|f.audio_codec.as_deref()),
            facts.and_then(|f|f.video_codec.as_deref()),facts.and_then(|f|f.title.as_deref()),
            facts.and_then(|f|f.artist.as_deref()),facts.and_then(|f|f.album.as_deref()),
            facts.and_then(|f|f.attached_picture).and_then(|n|i32::try_from(n).ok()),
            ready,issue,run.generation,changed,notes
        ).execute(&mut *tx).await?;
        if stage {
            let input = serde_json::to_value(candidate)?;
            sqlx::query!("INSERT INTO ferrex.catalog_audio_arrivals AS m(library_id,asset_id,candidate)
                VALUES($1,$2,$3) ON CONFLICT(library_id,asset_id) DO UPDATE SET
                candidate=excluded.candidate,revision=m.revision+1,evidence_key=NULL,preview=NULL,decision=NULL,decision_generation=NULL
                WHERE m.candidate IS DISTINCT FROM excluded.candidate",
                library,asset.0,input).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(());
        }
        if previous.is_some_and(|p| p.arrival) {
            sqlx::query!("DELETE FROM ferrex.catalog_audio_arrivals WHERE library_id=$1 AND asset_id=$2",
                library,asset.0).execute(&mut *tx).await?;
        }
        if let Some(prior) = previous.filter(|p| p.curated) {
            // A curator detached the single-file import. Continue tracking
            // the bytes for every existing use without inventing a new work.
            if prior.available != ready {
                Self::invalidate_assets(&mut tx, library, &[asset.0]).await?;
                report.published += 1;
            } else {
                report.unchanged += 1;
            }
            if issue.is_some() {
                report.warnings += 1;
            }
        } else if let Some(item) = result.item {
            let content = facts.ok_or_else(invalid)?.content;
            match Self::publish_local(
                &mut tx,
                run.library,
                asset,
                candidate.family,
                content,
                item,
                previous,
                match verified {
                    Some(Ok(patch)) => Decision::Verified(Box::new(patch)),
                    Some(Err(issue)) => Decision::Local(Some(issue)),
                    None => Decision::Local(None),
                },
            )
            .await?
            {
                Publication::Published => report.published += 1,
                Publication::Unchanged => report.unchanged += 1,
                Publication::AwaitingReview => report.awaiting_review += 1,
                Publication::Invalid => {
                    report.quarantined += 1;
                    tx.commit().await?;
                    return Ok(());
                }
            }
            if issue.is_some() {
                report.warnings += 1;
            }
        } else {
            if previous.is_some_and(|p| p.available) {
                Self::invalidate_assets(&mut tx, library, &[asset.0]).await?;
            }
            report.quarantined += 1;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn invalidate_assets(
        tx: &mut PgConnection,
        library: Uuid,
        assets: &[Uuid],
    ) -> Result<()> {
        sqlx::query!(
            "UPDATE ferrex.catalog_items i SET title=i.title WHERE i.library_id=$1 AND i.id IN
               (SELECT e.item_id FROM ferrex.catalog_editions e JOIN ferrex.catalog_renditions r
                     ON r.library_id=e.library_id AND r.edition_id=e.id
                 JOIN ferrex.catalog_parts p ON p.library_id=r.library_id AND p.rendition_id=r.id
                 WHERE e.library_id=$1 AND p.asset_id=ANY($2))",
            library,assets
        ).execute(tx).await?;
        Ok(())
    }

    pub(crate) async fn complete_inventory(
        &self,
        run: &Inventory,
        full: bool,
        grace: Duration,
        report: &mut ScanReport,
    ) -> Result<()> {
        // Keep projection work resumable. Each batch releases the library
        // lock before the next one, even after an interrupted full scan.
        loop {
            let mut batch = self.current_scan(run).await?;
            let more = Self::refresh_groups(&mut batch, run.library).await?;
            batch.commit().await?;
            if !more {
                break;
            }
        }
        let mut tx = self.current_scan(run).await?;
        let library = run.library.0;
        if full {
            // A vanished proposal carries no public identity. Retire it
            // after the same grace interval and discard its old decision.
            sqlx::query!("WITH absent AS (
                    UPDATE ferrex.catalog_assets SET missing_since=clock_timestamp()
                    WHERE library_id=$1 AND seen_generation<$2 AND issue='audio_arrival'
                    AND missing_since IS NULL RETURNING library_id,id
                ) UPDATE ferrex.catalog_audio_arrivals m SET revision=m.revision+1,decision=NULL,decision_generation=NULL
                    FROM absent a WHERE m.library_id=a.library_id AND m.asset_id=a.id",
                library,run.generation).execute(&mut *tx).await?;
            sqlx::query!("DELETE FROM ferrex.catalog_assets a WHERE a.library_id=$1 AND a.seen_generation<$2
                AND a.issue='audio_arrival' AND NOT a.available
                AND a.missing_since<=clock_timestamp()-make_interval(secs=>$3)
                AND NOT EXISTS(SELECT FROM ferrex.catalog_parts p WHERE p.library_id=a.library_id AND p.asset_id=a.id)",
                library,run.generation,grace.as_secs_f64()).execute(&mut *tx).await?;
            sqlx::query!(
                "UPDATE ferrex.catalog_playlists SET missing_since=clock_timestamp()
                   WHERE library_id=$1 AND source_key IS NOT NULL AND seen_generation<$2 AND missing_since IS NULL",
                library, run.generation
            ).execute(&mut *tx).await?;
            sqlx::query!(
                "DELETE FROM ferrex.catalog_playlists WHERE library_id=$1 AND source_key IS NOT NULL
                   AND seen_generation<$2 AND missing_since<=clock_timestamp()-make_interval(secs=>$3)",
                library, run.generation, grace.as_secs_f64()
            ).execute(&mut *tx).await?;
            sqlx::query!("UPDATE ferrex.catalog_assets SET missing_since=clock_timestamp()
                WHERE library_id=$1 AND seen_generation>0 AND seen_generation<$2 AND missing_since IS NULL
                  AND (available OR id IN(SELECT id FROM ferrex.catalog_anime_repairs WHERE library_id=$1))",
                library,run.generation).execute(&mut *tx).await?;
            let gone=sqlx::query_scalar!(
                "UPDATE ferrex.catalog_assets SET available=false,issue='missing'
                  WHERE library_id=$1 AND available AND seen_generation>0 AND seen_generation<$2
                    AND missing_since <= clock_timestamp()-make_interval(secs=>$3) RETURNING id",
                library,run.generation,grace.as_secs_f64()
            ).fetch_all(&mut *tx).await?;
            if !gone.is_empty() {
                Self::invalidate_assets(&mut tx, library, &gone).await?;
            }
            report.unavailable = gone.len() as u64;
        }
        sqlx::query!("UPDATE ferrex.catalog_scans SET completed_at=clock_timestamp() WHERE library_id=$1 AND generation=$2",
            library,run.generation).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
