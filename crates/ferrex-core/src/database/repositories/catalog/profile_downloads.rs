//! Temporary device copies for ordinary video libraries with Anime enabled.
//! A video ticket remains the only online player. A transfer cannot issue
//! stream tickets or write Music/Mixed Video progress.
use super::super::watch_status::{
    PostgresWatchStatusRepository as Watch, ledger,
};
use super::*;
use crate::infra::media::catalog_file::{Observation, observe, open_checked};
use chrono::{DateTime, Utc};
use ferrex_model::{EpisodeID, MediaID, MovieID};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;

mod events;
mod source;

impl PostgresCatalogRepository {
    fn require_profile_download(&self) -> Result<()> {
        if self.features.is_some_and(|f| !f.anime) {
            return Err(missing());
        }
        Ok(())
    }

    /// Opening a download pins the exact rendition. Never fall back to
    /// another cut on a retry or a stale request.
    pub async fn open_profile_transfer<F>(
        &self,
        corpus: &AuthorizedCorpus,
        request: &OpenRequest,
        inspect: impl FnOnce(Uuid, std::path::PathBuf) -> F,
    ) -> Result<OpenPlan>
    where
        F: std::future::Future<Output = Result<u64>>,
    {
        self.require_profile_download()?;
        let target = request.target;
        let mut tx = self.authorized(corpus, target.library).await?;
        let account = corpus.account_id();
        let edition = request.edition.ok_or_else(invalid)?;
        let rendition = request.rendition.ok_or_else(invalid)?;
        let (mut manifest, delivery) =
            Self::manifest_on(&mut tx, target, edition, rendition).await?;
        let [part] = manifest.parts.as_slice() else {
            return Err(missing());
        };
        if delivery != Delivery::FilmTicket
            || part.extent != Extent::Whole
            || request.outputs.select(
                manifest.kind,
                manifest.content,
                request.presentation,
            ) != Some(Presentation::Video)
        {
            return Err(missing());
        }
        let expected = source::at(&mut tx, &manifest, part).await?;
        if part.duration_ms.is_none() {
            // A newly matched file can be ready to stream before the
            // inspector reaches it. Do not hold a database connection or
            // an account lock while inspecting a potentially slow share.
            tx.rollback().await?;
            let duration = inspect(
                part.id.0,
                Path::new(&expected.root).join(&expected.relative),
            )
            .await?;
            if duration == 0 || duration > i64::MAX as u64 {
                return Err(invalid());
            }
            tx = self.authorized(corpus, target.library).await?;
            let (current, mode) =
                Self::manifest_on(&mut tx, target, edition, rendition).await?;
            if current != manifest
                || mode != delivery
                || source::at(&mut tx, &manifest, part).await? != expected
            {
                return Err(conflict());
            }
            manifest.parts[0].duration_ms = Some(duration);
            if !manifest.valid() {
                return Err(invalid());
            }
        }
        let part = &manifest.parts[0];
        let view =
            events::watch_snapshot(&mut tx, corpus, target, manifest.kind)
                .await?;
        let duration = part.duration_ms.ok_or_else(missing)?;
        let position = view
            .offset_ms
            .filter(|ms| *ms > 0 && *ms < duration)
            .map(|offset_ms| SavedPosition {
                revision: 1,
                bookmark: Bookmark {
                    target,
                    edition,
                    manifest_revision: manifest.revision,
                    location: Locator::Time {
                        part: part.id,
                        offset_ms,
                    },
                },
            });
        let version = i64::from(position.is_some());
        sqlx::query!("DELETE FROM ferrex.profile_video_transfers WHERE account_id=$1
                        AND expires_at<now() AND (offline_until IS NULL OR offline_until<now()-interval '30 days')",account)
            .execute(&mut *tx).await?;
        let row=sqlx::query!(
            "INSERT INTO ferrex.profile_video_transfers(account_id,library_id,item_id,file_id,
                policy_revision,corpus_revision,manifest_revision,asset_revision,root_path,relative_path,
                byte_len,modified_ns,file_key,media_type,duration_ms,watch_key,last_watch,device_revision)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)
             RETURNING id,expires_at",account,target.library.0,target.item.0,part.id.0,
            corpus.policy_revision(),corpus.corpus_revision(),manifest.revision,part.asset_revision,
            expected.root,expected.relative,expected.observation.byte_len,expected.observation.modified_ns,
            expected.observation.file_key,expected.mime,duration as i64,view.key,view.snapshot,version
        ).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(OpenPlan {
            manifest,
            position,
            delivery: Delivery::CatalogResource,
            presentation: Presentation::Video,
            lease: Some(Lease {
                id: row.id,
                expires_at: row.expires_at,
                linked_listening: false,
            }),
        })
    }

    pub async fn issue_profile_permit(
        &self,
        corpus: &AuthorizedCorpus,
        request: &OfflineRequest,
        days: u8,
    ) -> Result<OfflinePermit> {
        self.require_profile_download()?;
        let r = &request.resource;
        if !(1..=30).contains(&days)
            || request.installation.is_nil()
            || request.audio_kbps.is_some()
        {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, r.target.library).await?;
        let (file, _) = source::transfer(&mut tx, corpus, r, false).await?;
        let permit = Uuid::new_v4();
        let row=sqlx::query!(
            "UPDATE ferrex.profile_video_transfers SET permit=$2,installation=$3,issued_at=now(),
                     offline_until=now()+($4::int * interval '24 hours')
              WHERE id=$1 AND permit IS NULL AND expires_at>clock_timestamp()
              RETURNING issued_at,offline_until",
            r.lease_id,permit,request.installation,i32::from(days)
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        tx.commit().await?;
        Ok(OfflinePermit {
            id: permit,
            installation: request.installation,
            target: r.target,
            issued_ms: row.issued_at.ok_or_else(invalid)?.timestamp_millis(),
            expires_ms: row
                .offline_until
                .ok_or_else(invalid)?
                .timestamp_millis(),
            byte_len: file.byte_len,
            media_type: file.media_type,
            audio_kbps: None,
        })
    }

    /// No resource bytes until the separate permit has been issued.
    pub async fn profile_resource(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
    ) -> Result<Resource> {
        self.profile_video_resource(corpus, request)
            .await
            .map(|(file, _)| file)
    }

    pub async fn profile_video_resource(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
    ) -> Result<(Resource, Companions)> {
        self.require_profile_download()?;
        let mut tx = self.authorized(corpus, request.target.library).await?;
        let resource = source::transfer(&mut tx, corpus, request, true).await?;
        tx.commit().await?;
        Ok(resource)
    }

    pub async fn profile_deadline(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
        session_id: Uuid,
    ) -> Result<DateTime<Utc>> {
        self.require_profile_download()?;
        let target = request.target;
        if !corpus.permits_library(target.library)
            || request.part.0 != request.rendition.0
            || request.edition.0 != target.item.0
        {
            return Err(missing());
        }
        sqlx::query_scalar!(
            r#"SELECT least(a.expires_at,t.expires_at,coalesce(t.offline_until,t.expires_at)) AS "deadline!"
                FROM ferrex.current_profile_transfers t
                JOIN ferrex.auth_sessions a ON a.user_id=t.account_id AND NOT a.revoked
                JOIN ferrex.account_content_policies c ON c.account_id=a.user_id AND c.revision=t.policy_revision
                JOIN ferrex.content_access_server v ON v.corpus_revision=t.corpus_revision
               WHERE t.id=$1 AND a.id=$2 AND t.account_id=$3 AND v.server_id=$4
                 AND t.library_id=$5 AND t.item_id=$6 AND t.file_id=$7
                 AND t.manifest_revision=$8 AND t.asset_revision=$9
                 AND t.policy_revision=$10 AND t.corpus_revision=$11
                 AND least(a.expires_at,t.expires_at,coalesce(t.offline_until,t.expires_at))>clock_timestamp()
                 AND ferrex.content_account_can_read_library(t.account_id,t.library_id)"#,
            request.lease_id,session_id,corpus.account_id(),corpus.server_id(),target.library.0,target.item.0,
            request.part.0,request.manifest_revision,request.asset_revision,corpus.policy_revision(),corpus.corpus_revision()
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)
    }
}
