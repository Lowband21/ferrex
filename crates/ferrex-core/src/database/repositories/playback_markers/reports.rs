//! An explicit timing concern belongs to one published jump. The request is
//! useful only while the local playback, source and viewer access are current.
//! Store the jump and issue once, with no link back to the reporter.

use super::PlaybackMarkers;
use crate::{
    api::types::playback::markers::ReportedTiming,
    domain::content_access::AuthorizedCorpus, error::Result,
};
use ferrex_model::playback::cues::{CueReport, MAX_CUES};
use uuid::Uuid;

impl PlaybackMarkers {
    pub async fn report(
        &self,
        corpus: &AuthorizedCorpus,
        file: Uuid,
        device: Option<Uuid>,
        report: CueReport,
    ) -> Result<bool> {
        // Reuse the ordinary cue read, including file identity, clock,
        // live settings, example approval and authenticated playback.
        let Some(resolved) = self
            .resolve(corpus, file, Some(report.session), device)
            .await?
        else {
            return Ok(false);
        };
        let cues = resolved.cues;
        if cues.revision != report.revision {
            return Ok(false);
        }
        let Some(offer) = cues.offers.iter().find(|o| o.id == report.offer_id)
        else {
            return Ok(false);
        };
        let timing = ReportedTiming {
            kind: offer.kind,
            from_ms: offer.from_ms,
            to_ms: offer.to_ms,
            issue: report.issue,
            generated: offer.automatic,
        };
        let mut tx = self.pool.begin().await?;
        // Avoid racing an edit, re-import or revoked playback after the
        // physical source check. No filesystem I/O while holding this lock.
        let Some(stored) = sqlx::query_scalar!(
            r#"SELECT m.reports AS "reports!"
               FROM playback_markers m
               JOIN playback_marker_active a ON a.file_id=m.file_id AND a.revision=m.revision
               JOIN playbacks d ON d.id=$3 AND d.user_id=$4 AND d.media_file_id=m.file_id
                   AND d.marker_source_revision=m.source_revision
                   AND d.stream IS NULL
                   AND d.device_session_id IS NOT DISTINCT FROM $5
                   AND d.used_at>now()-interval '1 day'
               JOIN account_content_policies p ON p.account_id=d.user_id AND p.revision=$6
               JOIN users u ON u.id=d.user_id AND u.is_active
               JOIN content_access_server s ON s.server_id=$7 AND s.corpus_revision=$8
               WHERE m.file_id=$1 AND m.revision=$2 AND NOT m.stale
                   AND ferrex.content_account_can_read_library(u.id,a.library_id)
                   AND coalesce((a.policy->>'offers')::boolean,true)
                   AND (NOT $9 OR (a.approved=$10 AND NOT a.template_held
                       AND (a.policy->>'use_templates')::boolean))
               FOR UPDATE OF m"#,
            file,report.revision,report.session,corpus.account_id(),device,
            corpus.policy_revision(),corpus.server_id(),corpus.corpus_revision(),
            offer.automatic,offer.theme_id
        ).fetch_optional(&mut *tx).await? else {
            return Ok(false);
        };
        let mut reports: Vec<ReportedTiming> = serde_json::from_value(stored)?;
        if !reports.contains(&timing) {
            if reports.len() >= 3 * MAX_CUES {
                return Ok(false);
            }
            reports.push(timing);
            let payload = serde_json::to_value(reports)?;
            // Rotate the optimistic edit revision even for a manual jump.
            // A reviewer cannot dismiss a newer issue they never saw.
            sqlx::query!(
                "UPDATE playback_markers SET reports=$2,revision=gen_random_uuid(),updated_at=now()
                 WHERE file_id=$1",
                file, payload
            ).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}
