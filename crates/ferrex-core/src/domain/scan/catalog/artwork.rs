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

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Picture {
    pub fingerprint: String,
    pub provenance: String,
    #[serde(skip)]
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// A broken or partially written source retains the last good image. Confirmed
/// absence clears only the externally selected slot.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum Selection {
    Selected(Picture),
    Absent,
    Invalid,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Artwork {
    pub slot: ArtworkSlot,
    pub selection: Selection,
    /// Include higher-priority paths even when they are currently missing.
    pub dependencies: Vec<PathBuf>,
}

struct Cached {
    fingerprint: String,
    jpeg: Vec<u8>,
    width: u32,
    height: u32,
}

// The adjacent file is always read and checked first. Cache only the
// deterministic normalization of identical public-format image bytes. No
// title, account, server path or decision about access is retained here.
static RECENT: std::sync::Mutex<std::collections::VecDeque<Cached>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

async fn normalize(
    bytes: Vec<u8>,
    provenance: String,
    reuse: bool,
) -> Selection {
    tokio::task::spawn_blocking(move || {
        let fingerprint = format!("jpeg-v1-{:x}", Sha256::digest(&bytes));
        if reuse
            && let Ok(cache) = RECENT.lock()
            && let Some(pic) =
                cache.iter().find(|p| p.fingerprint == fingerprint)
        {
            return Selection::Selected(Picture {
                provenance,
                fingerprint,
                jpeg: pic.jpeg.clone(),
                width: pic.width,
                height: pic.height,
            });
        }
        let Ok((jpeg, width, height)) = normalize_artwork(&bytes) else {
            return Selection::Invalid;
        };
        if reuse
            && jpeg.len() <= 1024 * 1024
            && let Ok(mut cache) = RECENT.lock()
            && !cache.iter().any(|p| p.fingerprint == fingerprint)
        {
            if cache.len() >= 16 {
                cache.pop_front();
            }
            cache.push_back(Cached {
                fingerprint: fingerprint.clone(),
                jpeg: jpeg.clone(),
                width,
                height,
            });
        }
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
        let reuse = matches!(
            candidate.family,
            LibraryFamily::Music | LibraryFamily::MixedVideo
        );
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
        if slot == ArtworkSlot::Cover
            && candidate.family == LibraryFamily::Music
        {
            for folder in relative
                .parent()
                .into_iter()
                .chain(super::music::disc_parent(relative))
            {
                for name in ["cover", "folder", "front", "Cover", "Folder"] {
                    for ext in extensions {
                        result
                            .dependencies
                            .push(folder.join(format!("{name}.{ext}")));
                    }
                }
            }
        } else if candidate.family == LibraryFamily::MixedVideo
            && slot == ArtworkSlot::Cover
            && let Some(show) = metadata
                .fields
                .notes
                .as_ref()
                .and_then(|n| n.anime.as_ref())
            && show.episode.is_some()
        {
            let base = super::anime::series_folder(relative);
            if let (Some(season), Some(base)) = (show.season, base) {
                for ext in extensions {
                    result.dependencies.push(
                        base.join(format!("season{season:02}-poster.{ext}")),
                    );
                }
            }
            for folder in relative
                .parent()
                .into_iter()
                .chain(base.filter(|b| Some(*b) != relative.parent()))
            {
                for ext in extensions {
                    result
                        .dependencies
                        .push(folder.join(format!("poster.{ext}")));
                }
            }
        } else if candidate.single_owner {
            let folder = suffix;
            for ext in extensions {
                result
                    .dependencies
                    .push(relative.with_file_name(format!("{folder}.{ext}")));
            }
        }
        for path in &result.dependencies {
            match read_bounded(&candidate.root, path, MAX_INPUT).await {
                Ok(Some(bytes)) => {
                    result.selection = normalize(
                        bytes,
                        path.to_string_lossy().into_owned(),
                        reuse,
                    )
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
                    normalize(bytes, format!("embedded:{index}"), reuse).await
                }
                Err(_) => Selection::Invalid,
            };
        }
        result
    }
}
