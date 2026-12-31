//! Full-login artwork changes keep the grant that was used for the preview.
use super::*;
pub use ferrex_core::api::types::catalog::{MusicCoverHint, MusicCoverSource};
use ferrex_core::api::types::{
    artwork::{ARTWORK_MAX_UPLOAD_BYTES, ArtworkUpload},
    catalog::{
        COVER_CHOICES, ItemId, MusicCoverAction, MusicCoverOptions,
        MusicCoverRequest,
    },
};

#[derive(Debug, Clone)]
pub struct CoverMember {
    pub title: CatalogTitle,
    revision: i64,
}

#[derive(Debug, Clone)]
pub struct MusicCovers {
    pub source: MusicCoverSource,
    pub hint: Option<MusicCoverHint>,
    pub candidates: Vec<CoverMember>,
}

pub enum CoverEdit<'a> {
    Inspect,
    Upload(Uuid, &'a [u8]),
    Member(&'a CoverMember),
    Automatic,
}

impl std::fmt::Debug for CoverEdit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Inspect => "CoverEdit::Inspect",
            Self::Upload(..) => "CoverEdit::Upload",
            Self::Member(_) => "CoverEdit::Member",
            Self::Automatic => "CoverEdit::Automatic",
        })
    }
}

impl CatalogConnection {
    pub async fn edit_music_cover(
        &self,
        grant: &FeatureGrant,
        title: &CatalogTitle,
        change: CoverEdit<'_>,
    ) -> Result<MusicCovers, HistoryError> {
        let local = || HistoryError::local(HistoryFailure::InvalidRequest);
        let stale = || HistoryError::local(HistoryFailure::IdentityChanged);
        let (target, expected) = self.command_target(grant, title)?;
        if !matches!(title.kind.as_str(), "music.release" | "music.artist")
            || title.revision < 1
        {
            return Err(local());
        }
        let action = match change {
            CoverEdit::Inspect => MusicCoverAction::Inspect,
            CoverEdit::Automatic => MusicCoverAction::Automatic,
            CoverEdit::Member(member) => {
                if member.title.target.library != title.target.library {
                    return Err(local());
                }
                MusicCoverAction::Member {
                    item: ItemId(
                        member
                            .title
                            .target
                            .item
                            .parse()
                            .map_err(|_| local())?,
                    ),
                    revision: member.revision,
                }
            }
            CoverEdit::Upload(upload, bytes) => {
                if upload.is_nil()
                    || bytes.is_empty()
                    || bytes.len() > ARTWORK_MAX_UPLOAD_BYTES
                {
                    return Err(local());
                }
                let staged: ArtworkUpload = self
                    .client
                    .native_request_body(
                        &self.lineage,
                        Method::POST,
                        &format!("/api/v1/artwork/uploads/{upload}"),
                        &[],
                        Some(bytes),
                        true,
                        65_536,
                        "application/octet-stream",
                    )
                    .await?;
                if staged.upload_id != upload || self.grant()? != *grant {
                    return Err(stale());
                }
                MusicCoverAction::Upload { upload }
            }
        };
        let write = action != MusicCoverAction::Inspect;
        let delivery = if write {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let instruction = MusicCoverRequest {
            target,
            expected: expected.clone(),
            revision: title.revision,
            action,
        };
        let result = self
            .title_command::<MusicCoverOptions>(
                grant,
                route::MUSIC_COVERS,
                &expected,
                &instruction,
                write,
            )
            .await;
        if let Err(error) = &result
            && error.delivery == Delivery::Rejected
            && let MusicCoverAction::Upload { upload } = action
        {
            // Another edit won. The ordinary upload service also expires
            // drafts if connectivity prevented a definite acknowledgement.
            let _ = self
                .client
                .native_request::<serde_json::Value>(
                    &self.lineage,
                    Method::DELETE,
                    &format!("/api/v1/artwork/uploads/{upload}"),
                    &[],
                    None,
                    true,
                )
                .await;
        }
        let value = result?;
        let bad = || HistoryError::new(HistoryFailure::Protocol, delivery);
        if value.target != target
            || value.candidates.len() > COVER_CHOICES
            || (write
                && (value.revision <= title.revision
                    || !value.candidates.is_empty()))
            || (!write && value.revision != title.revision)
        {
            return Err(bad());
        }
        let mut candidates = Vec::new();
        for summary in value.candidates {
            if summary.target.library != target.library
                || summary.target.item.0.is_nil()
                || !matches!(
                    summary.kind.as_str(),
                    "music.recording" | "music.release"
                )
                || summary.title.trim().is_empty()
                || summary.title.len() > 4096
                || summary.title.chars().any(char::is_control)
            {
                return Err(bad());
            }
            let revision =
                summary.cover_revision.filter(|v| *v > 0).ok_or_else(bad)?;
            candidates.push(CoverMember {
                title: summary.into(),
                revision,
            });
        }
        Ok(MusicCovers {
            source: value.source,
            hint: value.hint,
            candidates,
        })
    }
}
