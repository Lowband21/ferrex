use super::*;
use crate::api::types::playback::markers::{
    EditMarkers, MarkerChange, MarkerFile, MarkerLibrary, MarkerMaintenance,
    MarkerReview, MarkerSeason, ScanMarkers,
};
use sqlx::{Postgres, Transaction};

impl PlaybackMarkers {
    /// Also called before a maintenance request with a filtered response.
    /// A bad filter should never leave behind a completed side effect.
    pub fn validate_search(q: Option<&str>) -> Result<()> {
        if q.is_some_and(|s| s.len() > 256 || s.contains('\0')) {
            return Err(invalid());
        }
        Ok(())
    }

    pub async fn library(
        &self,
        account: Uuid,
        library_id: Uuid,
        q: Option<&str>,
        after: Option<Uuid>,
    ) -> Result<MarkerLibrary> {
        self.library_page(account, library_id, q, after, false)
            .await
    }

    pub async fn library_page(
        &self,
        account: Uuid,
        library_id: Uuid,
        q: Option<&str>,
        after: Option<Uuid>,
        failed_only: bool,
    ) -> Result<MarkerLibrary> {
        Self::validate_search(q)?;
        let rows = sqlx::query_file!(
            "src/database/repositories/playback_markers/files.sql",
            account,
            library_id,
            q,
            after,
            failed_only
        )
        .fetch_all(&self.pool)
        .await?;
        let (series, numbers): (Vec<_>, Vec<_>) = rows
            .iter()
            .take(50)
            .filter_map(|r| r.series.zip(r.season).filter(|(_, n)| *n > 0))
            .unzip();
        let summary = sqlx::query_file!(
            "src/database/repositories/playback_markers/library.sql",
            account,
            library_id,
            &series,
            &numbers,
        )
        .fetch_all(&self.pool)
        .await?;
        let mut seasons = std::collections::HashMap::new();
        let mut totals = None;
        for row in summary {
            if row.whole {
                totals = Some(row);
            } else if let Some((series_id, number)) = row.series.zip(row.season)
            {
                seasons.insert(
                    (series_id, number),
                    MarkerSeason {
                        series_id,
                        number,
                        files: row.total as u64,
                        estimated_read_bytes: row.estimated_read_bytes as u64,
                    },
                );
            }
        }
        let totals = totals.ok_or_else(missing)?;
        let more = rows.len() > 50;
        let files: Vec<_> = rows
            .into_iter()
            .take(50)
            .map(|row| MarkerFile {
                file_id: row.file_id,
                season: row
                    .series
                    .zip(row.season)
                    .and_then(|key| seasons.get(&key).copied()),
                name: row.name,
                revision: row.revision,
                duration_ms: row.duration_ms.map(|d| d as u64),
                chapters: row.chapters as u32,
                recognized: row.recognized as u32,
                suggestions: row.suggestions as u32,
                edited: row.edited,
                analyzed: row.analyzed,
                reported: row.reported,
                queued: row.queued,
                failed: row.failed,
            })
            .collect();
        Ok(MarkerLibrary {
            library_id,
            status: None,
            checked: totals.checked as u64,
            analyzed: totals.analyzed as u64,
            policy: policy(totals.policy)?,
            next: files.last().filter(|_| more).map(|f| f.file_id),
            files,
            total: totals.total as u64,
            with_chapters: totals.with_chapters as u64,
            recognized: totals.recognized as u64,
            with_suggestions: totals.with_suggestions as u64,
            reported: totals.reported as u64,
            queued: totals.queued as u64,
            failed: totals.failed as u64,
            cache_bytes: totals.cache_bytes as u64,
            estimated_read_bytes: totals.estimated_read_bytes as u64,
        })
    }

    pub async fn maintain(
        &self,
        account: Uuid,
        library: Uuid,
        request: MarkerMaintenance,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query_scalar!(
            "SELECT l.id FROM libraries l JOIN users u ON u.id=$1 AND u.is_active
              WHERE l.id=$2 AND l.enabled AND l.library_type IN ('movies','tvshows')
              AND ferrex.content_account_can_read_library(u.id,l.id) FOR SHARE OF l",
            account, library
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let configure = matches!(&request, MarkerMaintenance::Configure { .. });
        match request {
            MarkerMaintenance::Pause { paused } => {
                // This control changes just one bit even if somebody adjusted
                // the schedule in a second console between refreshes.
                let policy = MarkerPolicy {
                    paused,
                    ..MarkerPolicy::default()
                };
                let settings = serde_json::to_value(policy)?;
                sqlx::query!(
                    "INSERT INTO playback_marker_settings AS p(library_id,policy) VALUES ($1,$2)
                     ON CONFLICT(library_id) DO UPDATE
                     SET policy=jsonb_set(p.policy,'{paused}',excluded.policy->'paused')",
                    library, settings
                ).execute(&mut *tx).await?;
            }
            MarkerMaintenance::RetryFailed => {
                sqlx::query!(
                    "UPDATE playback_marker_jobs SET token=gen_random_uuid(),
                        attempts=0,available_at=now(),failure=NULL
                     WHERE library_id=$1 AND attempts>=4 AND (failure IS NOT NULL OR available_at<=now())",
                    library
                ).execute(&mut *tx).await?;
            }
            MarkerMaintenance::Settings { mut policy }
            | MarkerMaintenance::Configure { mut policy } => {
                if configure {
                    policy.paused = MarkerPolicy::default().paused;
                }
                if policy.from_hour > 23
                    || policy.until_hour > 23
                    || policy.cache_mib > 16_384
                {
                    return Err(invalid());
                }
                let settings = serde_json::to_value(&policy)?;
                sqlx::query!(
                    "INSERT INTO playback_marker_settings AS p(library_id,policy) VALUES ($1,$2)
                     ON CONFLICT (library_id) DO UPDATE SET policy=CASE WHEN $3 THEN
                        jsonb_set(excluded.policy,'{paused}',coalesce(p.policy->'paused','false'::jsonb))
                        ELSE excluded.policy END",
                    library, settings, configure
                ).execute(&mut *tx).await?;
                trim(&mut tx, library, policy.cache_mib).await?;
            }
            MarkerMaintenance::Season {
                file_id,
                series_id,
                number,
                mode,
            } => {
                let kind = match mode {
                    ScanMarkers::Analyze => "analyze",
                    ScanMarkers::Chapters => "chapters",
                    ScanMarkers::Cancel => "cancel",
                };
                let scope = sqlx::query_file!(
                    "src/database/repositories/playback_markers/season.sql",
                    library,
                    file_id,
                    series_id,
                    number,
                    kind
                )
                .fetch_one(&mut *tx)
                .await?;
                if !scope.current {
                    return Err(changed());
                }
            }
            MarkerMaintenance::Scan {
                file_id,
                mode: ScanMarkers::Cancel,
            } => {
                sqlx::query!(
                    "DELETE FROM playback_marker_jobs
                     WHERE library_id=$1 AND ($2::uuid IS NULL OR file_id=$2)",
                    library,
                    file_id
                )
                .execute(&mut *tx)
                .await?;
            }
            MarkerMaintenance::Scan { file_id, mode } => {
                let kind = if mode == ScanMarkers::Analyze {
                    "analyze"
                } else {
                    "chapters"
                };
                let count = sqlx::query_file!(
                    "src/database/repositories/playback_markers/scan.sql",
                    library,
                    file_id,
                    kind
                )
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if count == 0 && file_id.is_some() {
                    return Err(missing());
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn review(
        &self,
        account: Uuid,
        file: Uuid,
        edit: Option<EditMarkers>,
    ) -> Result<MarkerReview> {
        let row = sqlx::query_file!(
            "src/database/repositories/playback_markers/review.sql",
            account,
            file
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(missing)?;
        if !current(&row.file_path, &row.source_stamp).await
            || edit.as_ref().is_some_and(|e| e.revision != row.revision)
        {
            return Err(changed());
        }
        let mut changed_cut = row.edited.is_some()
            && row.edit_stamp.as_deref() != Some(row.source_stamp.as_str());
        let sidecar: Option<MarkerMap> = if row.sidecar_pending {
            Some(MarkerMap::default())
        } else {
            row.sidecar.map(serde_json::from_value).transpose()?
        };
        let chapters = serde_json::from_value::<Vec<Segment>>(row.recognized)?;
        let suggestions =
            serde_json::from_value::<Vec<Suggestion>>(row.suggestions)?;
        let mut saved: Option<MarkerMap> = if changed_cut {
            None
        } else {
            row.edited.map(serde_json::from_value).transpose()?
        };
        let duration = row.duration_ms as u64;
        let mut previous = row.previous_edit.filter(|_| !changed_cut);
        let mut revision = row.revision;
        let mut reports: Vec<
            crate::api::types::playback::markers::ReportedTiming,
        > = serde_json::from_value(row.reports)?;
        let mut preview = None;
        let mut write = false;
        let mut dismiss = false;
        let mut approve = None;
        if let Some(edit) = edit {
            match edit.change {
                MarkerChange::Preview { map } => preview = Some(map),
                MarkerChange::Save { map } => {
                    previous = Some(serde_json::json!({"saved": saved}));
                    saved = Some(map);
                    write = true;
                }
                MarkerChange::Reset => {
                    previous = Some(serde_json::json!({"saved": saved}));
                    saved = None;
                    write = true;
                }
                MarkerChange::Undo => {
                    let before = previous.take().ok_or_else(changed)?;
                    saved = serde_json::from_value(before["saved"].clone())?;
                    write = true;
                }
                MarkerChange::DismissReports => {
                    if reports.is_empty() {
                        return Err(changed());
                    }
                    dismiss = true;
                    reports.clear();
                }
                MarkerChange::ApproveTheme { start_ms, end_ms } => {
                    let opening = Segment {
                        kind: SegmentKind::Opening,
                        start_ms,
                        end_ms,
                    };
                    if !saved
                        .as_ref()
                        .is_some_and(|m| m.segments.contains(&opening))
                    {
                        return Err(invalid());
                    }
                    approve = Some(opening);
                    write = true;
                }
            }
        }
        let map = preview.as_ref().or(saved.as_ref()).or(sidecar.as_ref());
        if map.is_some_and(|m| !resolve::valid(m, duration)) {
            return Err(invalid());
        }
        let projection =
            resolve::compile(file, duration, &chapters, map, &suggestions);
        // The filesystem check can wait for a network mount. Acquire a
        // connection and lock only for a write, rechecking access, the
        // source and the exact revision after that wait.
        let transaction = if write || dismiss {
            let mut tx = self.pool.begin().await?;
            sqlx::query_scalar!(
                r#"SELECT m.file_id AS "file!"
                   FROM playback_markers m
                   JOIN playback_marker_active a ON a.file_id=m.file_id AND a.revision=m.revision
                   JOIN users u ON u.id=$1 AND u.is_active
                   WHERE m.file_id=$2 AND m.revision=$3 AND NOT m.stale
                     AND ferrex.content_account_can_read_library(u.id,a.library_id)
                   FOR UPDATE OF m"#,
                account, file, revision
            ).fetch_optional(&mut *tx).await?.ok_or_else(changed)?;
            if dismiss {
                // A dismissal neither creates an override nor changes
                // the previous edit, example, or the underlying clock.
                revision = sqlx::query_scalar!(
                        "UPDATE playback_markers SET reports='[]',revision=gen_random_uuid(),updated_at=now()
                         WHERE file_id=$1 AND revision=$2 AND NOT stale RETURNING revision",
                        file, revision
                    ).fetch_optional(&mut *tx).await?.ok_or_else(changed)?;
            } else {
                let published = serde_json::to_value(&projection)?;
                let value =
                    saved.as_ref().map(serde_json::to_value).transpose()?;
                revision = sqlx::query_scalar!(
                "UPDATE playback_markers SET edited=$3,edit_stamp=source_stamp,previous_edit=$4,
                    published=$5,reports=CASE WHEN $6 THEN reports ELSE '[]'::jsonb END,
                    revision=gen_random_uuid(),updated_at=now()
                 WHERE file_id=$1 AND revision=$2 AND NOT stale RETURNING revision",
                file, revision, value, previous, published, approve.is_some()
            ).fetch_optional(&mut *tx).await?.ok_or_else(changed)?;
                if let Some(opening) = approve {
                    approve_theme(&mut tx, file, opening).await?;
                } else {
                    reports.clear();
                    // Reset and correction withdraw permission immediately,
                    // including on cuts with a cached transferred placement.
                    sqlx::query!(
                        "DELETE FROM playback_marker_themes WHERE original=$1",
                        file
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                changed_cut = false;
            }

            Some(tx)
        } else {
            None
        };
        let playback = projection.bind(
            file,
            revision,
            duration,
            &policy(row.policy)?,
            threshold(),
            row.warning,
            if row.template_held && !reports.is_empty() {
                None
            } else {
                row.approved
            },
        );
        if !playback.valid_for(file, None) {
            return Err(invalid());
        }
        if let Some(tx) = transaction {
            tx.commit().await?;
        }
        changed_cut |= row.sidecar_pending && saved.is_none();
        Ok(MarkerReview {
            file_id: file,
            duration_ms: duration,
            revision,
            playback,
            chapters: sidecar.map_or(chapters, |m| m.segments),
            suggestions,
            saved,
            can_undo: previous.is_some(),
            changed_cut,
            reports,
        })
    }
}

/// Approval stores a bounded example, never a global time range. Matching
/// against each already indexed neighbor still needs to succeed on its cut.
async fn approve_theme(
    tx: &mut Transaction<'_, Postgres>,
    file: Uuid,
    opening: Segment,
) -> Result<()> {
    let outcome = sqlx::query!(
        "INSERT INTO playback_marker_themes
         (library_id,series_id,season,original,start_ms,end_ms,signature)
         SELECT f.library_id,f.series_id,f.season,f.file_id,$2,$3,f.opening
           FROM playback_marker_features f JOIN playback_marker_active a USING (file_id,source_stamp)
          WHERE f.file_id=$1 AND f.opening IS NOT NULL AND f.season>0
          AND a.series_id=f.series_id AND a.season=f.season
         ON CONFLICT (original) DO UPDATE SET id=gen_random_uuid(),signature=excluded.signature,
            start_ms=excluded.start_ms,end_ms=excluded.end_ms,series_id=excluded.series_id,
            season=excluded.season,library_id=excluded.library_id
         RETURNING library_id,series_id,season",
        file, opening.start_ms as i64, opening.end_ms as i64
    ).fetch_optional(&mut **tx).await?.ok_or_else(invalid)?;
    sqlx::query!(
        "INSERT INTO playback_marker_jobs (file_id,library_id,kind)
         SELECT file_id,library_id,'match' FROM playback_marker_features
          WHERE library_id=$1 AND series_id=$2 AND season=$3 AND file_id<>$4
          AND opening IS NOT NULL ORDER BY file_id
         ON CONFLICT (file_id) DO NOTHING",
        outcome.library_id,
        outcome.series_id,
        outcome.season,
        file
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
