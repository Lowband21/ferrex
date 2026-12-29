//! A portable snapshot contains no resource URL, online lease, other
//! presentations or connected player controls. It cannot open a network
//! connection. Reopen and reauthorize the source before a transfer or renewal.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub(super) struct Intent {
    pub request: OfflineRequest,
    days: u8,
    title: CatalogTitle,
    playback: CatalogPlayback,
    media: Option<CatalogNotes>,
    album: Option<String>,
}

/// The authenticated, device-local manifest for one pinned part.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDownload {
    pub permit: String,
    pub installation: String,
    pub server: String,
    pub account: String,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub issued_ms: i64,
    pub expires_ms: i64,
    pub byte_len: u64,
    pub media_type: String,
    pub manifest_revision: i64,
    pub asset_revision: i64,
    pub edition: String,
    pub rendition: String,
    pub title: CatalogTitle,
    pub playback: CatalogPlayback,
    pub media: Option<CatalogNotes>,
    pub album: Option<String>,
}

/// Frozen once per completed, interrupted or stopped local playback.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogOfflineEvent {
    pub operation_id: String,
    pub installation: String,
    pub permit: String,
    pub target: CatalogTarget,
    pub observed_ms: i64,
    pub played_ms: u64,
    pub source_ms: u64,
    pub expected_revision: i64,
    pub write_position: bool,
    pub finished: bool,
}

/// A missing revision acknowledges the listen and preserves a newer cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSync {
    pub operation_id: String,
    pub revision: Option<i64>,
}

impl std::fmt::Debug for CatalogDownload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogDownload").finish_non_exhaustive()
    }
}
impl std::fmt::Debug for CatalogOfflineEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogOfflineEvent")
            .finish_non_exhaustive()
    }
}

impl CatalogSession {
    /// Request a device copy of one ordinary, whole, playable part.
    pub fn download(
        &self,
        current: &FeatureGrant,
        opened: &OpenedCatalogItem,
        detail: &CatalogDetail,
        installation: &str,
        now_ms: i64,
    ) -> Result<CatalogCall, Refusal> {
        let days = self.controls(current)?.offline_days;
        if days == 0 {
            return Err(Refusal::Unsupported);
        }
        let m = &opened.plan.manifest;
        let playback = opened.playback(current)?;
        let part = m.parts.first().ok_or(Refusal::Unsupported)?;
        opened.resource(current, &playback.part, now_ms)?;
        if !detail.summary.available
            || detail.summary.target.reference()? != m.target
            || ItemKind::from_code(&detail.summary.kind) != Some(m.kind)
            || !detail.choices.iter().any(|choice| {
                choice.available
                    && choice.edition == m.edition.0.to_string()
                    && choice.rendition == m.rendition.0.to_string()
            })
        {
            return Err(Refusal::Invalid);
        }
        let mut title = detail.summary.clone();
        title.cover_path = None;
        let mut media = detail.media.clone();
        if let Some(notes) = &mut media {
            notes.rooms.clear();
            notes.related.clear();
        }
        let request = OfflineRequest {
            expected: self.authority.scope.clone(),
            installation: id(installation)?,
            resource: ResourceRequest {
                lease_id: opened
                    .plan
                    .lease
                    .as_ref()
                    .ok_or(Refusal::Unsupported)?
                    .id,
                target: m.target,
                edition: m.edition,
                rendition: m.rendition,
                part: part.id,
                manifest_revision: m.revision,
                asset_revision: part.asset_revision,
            },
            audio_kbps: playback.audio_kbps,
        };
        let call = self.call(
            m.target.library,
            Subject::Download(Box::new(Intent {
                request,
                days,
                title,
                playback,
                media,
                album: detail.album.clone(),
            })),
        )?;
        if !matches!(
            call.family,
            Some(LibraryFamily::Music | LibraryFamily::MixedVideo)
        ) {
            return Err(Refusal::Unsupported);
        }
        Ok(call)
    }

    /// Submit the original event only after a fresh directory check.
    pub fn synchronize(
        &self,
        current: &FeatureGrant,
        sample: &CatalogOfflineEvent,
    ) -> Result<CatalogCall, Refusal> {
        if self.controls(current)?.offline_days == 0 {
            return Err(Refusal::Unsupported);
        }
        let target = sample.target.reference()?;
        let request = OfflineReport {
            expected: self.authority.scope.clone(),
            event: OfflineEvent {
                operation_id: id(&sample.operation_id)?,
                installation: id(&sample.installation)?,
                permit: id(&sample.permit)?,
                target,
                observed_ms: sample.observed_ms,
                played_ms: sample.played_ms,
                source_ms: sample.source_ms,
                expected_revision: sample.expected_revision,
                write_position: sample.write_position,
                finished: sample.finished,
            },
        };
        let call = self.call(target.library, Subject::Sync(request))?;
        if !matches!(
            call.family,
            Some(LibraryFamily::Music | LibraryFamily::MixedVideo)
        ) {
            return Err(Refusal::Unsupported);
        }
        Ok(call)
    }
}

impl Intent {
    pub(super) fn finish(
        &self,
        p: OfflinePermit,
        now_ms: i64,
    ) -> Result<CatalogDownload, Failure> {
        let r = &self.request.resource;
        let scope = &self.request.expected;
        decode::ensure(
            p.target == r.target
                && !p.id.is_nil()
                && p.id != r.lease_id
                && p.installation == self.request.installation
                && p.audio_kbps == self.playback.audio_kbps
                && p.issued_ms > 0
                && p.expires_ms > now_ms
                && p.issued_ms <= now_ms.saturating_add(300_000)
                && p.expires_ms.checked_sub(p.issued_ms).is_some_and(|len| {
                    (1..=i64::from(self.days) * 86_400_000).contains(&len)
                })
                && (1..=64 * 1024 * 1024 * 1024_u64).contains(&p.byte_len)
                && p.media_type.len() <= 128
                && p.media_type.bytes().all(|b| b.is_ascii_graphic())
                && p.media_type.starts_with(if self.playback.video {
                    "video/"
                } else {
                    "audio/"
                })
                && (p.audio_kbps.is_none() || p.media_type == "audio/mp4"),
        )?;
        Ok(CatalogDownload {
            permit: p.id.to_string(),
            installation: p.installation.to_string(),
            server: scope.server_id.to_string(),
            account: scope.account_id.to_string(),
            policy_revision: scope.policy_revision,
            corpus_revision: scope.corpus_revision,
            issued_ms: p.issued_ms,
            expires_ms: p.expires_ms,
            byte_len: p.byte_len,
            media_type: p.media_type,
            manifest_revision: r.manifest_revision,
            asset_revision: r.asset_revision,
            edition: r.edition.0.to_string(),
            rendition: r.rendition.0.to_string(),
            title: self.title.clone(),
            playback: self.playback.clone(),
            media: self.media.clone(),
            album: self.album.clone(),
        })
    }
}
