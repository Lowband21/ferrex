use super::{
    Candidate, MediaTools, StreamFacts, metadata::Metadata, path::read_bounded,
};
use crate::{
    api::types::catalog::LibraryFamily,
    infra::media::artwork::normalize_artwork,
};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(super) const MAX_INPUT: usize =
    crate::api::types::artwork::ARTWORK_MAX_UPLOAD_BYTES;

pub use crate::api::types::catalog::ArtSlot as ArtworkSlot;

#[derive(Debug)]
pub struct Picture {
    pub fingerprint: String,
    pub provenance: String,
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// A broken or partially written source retains the last good image. Confirmed
/// absence clears only the externally selected slot.
#[derive(Debug)]
pub enum Selection {
    Selected(Picture),
    Absent,
    Invalid,
}

#[derive(Debug)]
pub struct Artwork {
    pub slot: ArtworkSlot,
    pub selection: Selection,
    /// Include higher-priority paths even when they are currently missing.
    pub dependencies: Vec<PathBuf>,
}

async fn normalize(bytes: Vec<u8>, provenance: String) -> Selection {
    tokio::task::spawn_blocking(move || {
        let Ok((jpeg, width, height)) = normalize_artwork(&bytes) else {
            return Selection::Invalid;
        };
        let fingerprint = format!("jpeg-v1-{:x}", Sha256::digest(&bytes));
        Selection::Selected(Picture {
            fingerprint,
            provenance,
            jpeg,
            width,
            height,
        })
    })
    .await
    .unwrap_or(Selection::Invalid)
}

impl Artwork {
    pub(super) async fn resolve(
        slot: ArtworkSlot,
        candidate: &Candidate,
        metadata: &Metadata,
        facts: &StreamFacts,
        tools: &MediaTools,
    ) -> Self {
        let mut result = Self {
            slot,
            selection: Selection::Absent,
            dependencies: vec![],
        };
        let (explicit, suffix) = match slot {
            ArtworkSlot::Cover => (metadata.cover.as_ref(), "poster"),
            ArtworkSlot::Thumbnail => (metadata.thumbnail.as_ref(), "thumb"),
            ArtworkSlot::Backdrop => (None, "fanart"),
        };
        if metadata.invalid && slot != ArtworkSlot::Backdrop {
            result.selection = Selection::Invalid;
            return result;
        }
        if let Some(path) = explicit {
            result.dependencies.push(path.clone());
        }
        let relative = &candidate.relative;
        let extensions = ["jpg", "jpeg", "png", "webp"];
        if candidate.unique_stem
            && let Some(stem) = relative.file_stem().and_then(|s| s.to_str())
        {
            for ext in extensions {
                result.dependencies.push(
                    relative.with_file_name(format!("{stem}-{suffix}.{ext}")),
                );
            }
        }
        if candidate.single_owner {
            let folder = if slot == ArtworkSlot::Cover
                && candidate.family == LibraryFamily::Music
            {
                "cover"
            } else {
                suffix
            };
            for ext in extensions {
                result
                    .dependencies
                    .push(relative.with_file_name(format!("{folder}.{ext}")));
            }
        }
        for path in &result.dependencies {
            match read_bounded(&candidate.root, path, MAX_INPUT).await {
                Ok(Some(bytes)) => {
                    result.selection =
                        normalize(bytes, path.to_string_lossy().into_owned())
                            .await;
                    return result;
                }
                Ok(None) => continue,
                Err(_) => {
                    result.selection = Selection::Invalid;
                    return result;
                }
            }
        }
        if slot == ArtworkSlot::Cover
            && let Some(index) = facts.attached_picture
        {
            result.selection = match tools
                .picture(&candidate.root, relative, &candidate.observed, index)
                .await
            {
                Ok(bytes) => {
                    normalize(bytes, format!("embedded:{index}")).await
                }
                Err(_) => Selection::Invalid,
            };
        }
        result
    }
}
