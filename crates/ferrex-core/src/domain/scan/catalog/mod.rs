//! Provider-independent inventory and local evidence. Manual scans and
//! filesystem notifications use the same directory listing and resolver.
//! Discovery assigns no library item or provider identity.
mod artwork;
mod metadata;
pub use crate::infra::media::catalog_file as path;
mod probe;

pub use artwork::{Artwork, ArtworkSlot, Picture, Selection};
pub use metadata::{LocalFields, Upload};
pub use probe::{MediaTools, StreamFacts};

use super::actors::folder::{
    ScannerFileFilterPolicy, ignore_rules::IgnoreRules, is_hidden, is_hidden_in,
};
use crate::{
    api::types::catalog::{ItemKind, LibraryFamily},
    error::{MediaError, Result},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

/// The registry is intentionally closed. A book, still image or unrecognized
/// family must never fall through to an audiovisual matcher.
pub fn local_kind(family: LibraryFamily) -> Option<ItemKind> {
    Some(match family {
        LibraryFamily::PersonalVideos => ItemKind::PersonalVideo,
        LibraryFamily::CreatorVideos => ItemKind::Upload,
        LibraryFamily::Music => ItemKind::Recording,
        LibraryFamily::Audiobooks => ItemKind::Audiobook,
        LibraryFamily::Podcasts => ItemKind::PodcastEpisode,
        LibraryFamily::Movies
        | LibraryFamily::Series
        | LibraryFamily::Books
        | LibraryFamily::Comics
        | LibraryFamily::Photos => return None,
    })
}

fn clean(raw: &str, limit: usize) -> Option<String> {
    let value = raw.trim();
    (!value.is_empty()
        && value.len() <= limit
        && !value.chars().any(char::is_control))
    .then(|| value.to_owned())
}

fn consider(path: &Path, filters: &ScannerFileFilterPolicy) -> bool {
    let Some(extension) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if filters
        .ignored_extensions()
        .any(|e| e.eq_ignore_ascii_case(extension))
    {
        return false;
    }
    filters.is_supported_media_ext(extension)
        || matches!(
            extension.to_ascii_lowercase().as_str(),
            "flac"
                | "mp3"
                | "m4a"
                | "m4b"
                | "aac"
                | "oga"
                | "ogg"
                | "opus"
                | "wav"
                | "aif"
                | "aiff"
                | "ape"
                | "wv"
                | "mka"
        )
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub root: PathBuf,
    pub relative: PathBuf,
    pub family: LibraryFamily,
    pub observed: path::Observation,
    unique_stem: bool,
    single_owner: bool,
}

#[derive(Debug)]
pub struct Folder {
    pub directories: Vec<PathBuf>,
    pub candidates: Vec<Candidate>,
}

/// Paths returned here are relative to `root`. Fail the listing on an I/O
/// error so a partial inventory can never be mistaken for a completed sweep.
pub async fn list_folder(
    root: &Path,
    relative: &Path,
    family: LibraryFamily,
    filters: &ScannerFileFilterPolicy,
) -> Result<Folder> {
    list_selected(root, relative, family, filters, None).await
}

/// Count all siblings to decide whether short artwork names are ambiguous.
/// Only inspect files that depend on a changed sidecar or image.
pub(crate) async fn list_selected(
    root: &Path,
    relative: &Path,
    family: LibraryFamily,
    filters: &ScannerFileFilterPolicy,
    selected: Option<&HashSet<PathBuf>>,
) -> Result<Folder> {
    if local_kind(family).is_none()
        || !root.is_absolute()
        || (!relative.as_os_str().is_empty() && !path::safe_relative(relative))
    {
        return Err(MediaError::InvalidMedia("invalid_catalog_folder".into()));
    }
    let dir = root.join(relative);
    if is_hidden_in(root, &dir) {
        return Ok(Folder {
            directories: Vec::new(),
            candidates: Vec::new(),
        });
    }
    if tokio::fs::canonicalize(&dir).await? != dir {
        return Err(MediaError::InvalidMedia("catalog_root_moved".into()));
    }
    let rules =
        IgnoreRules::load(root, &dir, filters.ignored_path_patterns()).await?;
    let mut listing = tokio::fs::read_dir(&dir).await?;
    let mut directories = Vec::new();
    let mut files = Vec::new();
    let mut stems = HashMap::new();
    while let Some(entry) = listing.next_entry().await? {
        let kind = entry.file_type().await?;
        let path = relative.join(entry.file_name());
        if is_hidden(&entry.file_name().to_string_lossy())
            || kind.is_symlink()
            || !path::safe_relative(&path)
            || rules.excludes(root, &entry.path(), kind.is_dir())
        {
            continue;
        }
        if kind.is_dir() {
            directories.push(path);
        } else if kind.is_file() && consider(&path, filters) {
            *stems
                .entry(path.file_stem().unwrap_or_default().to_owned())
                .or_insert(0usize) += 1;
            files.push(path);
        }
    }
    let single_owner = files.len() == 1;
    if let Some(selected) = selected {
        files.retain(|p| selected.contains(p));
    }
    let mut candidates = Vec::with_capacity(files.len());
    for relative in files {
        let observed = path::observe(root, &relative).await?;
        let unique_stem =
            stems.get(relative.file_stem().unwrap_or_default()) == Some(&1);
        candidates.push(Candidate {
            root: root.to_owned(),
            relative,
            family,
            observed,
            unique_stem,
            single_owner,
        });
    }
    Ok(Folder {
        directories,
        candidates,
    })
}

#[derive(Debug)]
pub struct LocalItem {
    pub kind: ItemKind,
    pub fields: LocalFields,
    pub metadata_invalid: bool,
    pub sidecars: Vec<PathBuf>,
    pub artwork: Vec<Artwork>,
}

#[derive(Debug)]
pub struct Inspection {
    pub candidate: Candidate,
    pub streams: Option<StreamFacts>,
    pub item: Option<LocalItem>,
}

impl Candidate {
    pub async fn inspect(self, tools: &MediaTools) -> Result<Inspection> {
        self.resolve(tools, None).await
    }

    pub(crate) async fn resolve(
        self,
        tools: &MediaTools,
        existing: Option<StreamFacts>,
    ) -> Result<Inspection> {
        let kind = local_kind(self.family).ok_or_else(|| {
            MediaError::InvalidMedia("unsupported_catalog_family".into())
        })?;
        let streams = match existing {
            Some(known) => Some(known),
            None => tools
                .inspect(&self.root, &self.relative, &self.observed)
                .await
                .ok(),
        };
        let item = if let Some(facts) =
            streams.as_ref().filter(|s| kind.accepts(s.content))
        {
            let metadata = metadata::Metadata::load(&self).await;
            let mut artwork = Vec::new();
            for slot in [
                ArtworkSlot::Cover,
                ArtworkSlot::Thumbnail,
                ArtworkSlot::Backdrop,
            ] {
                artwork.push(
                    Artwork::resolve(slot, &self, &metadata, facts, tools)
                        .await,
                );
            }
            let mut fields = metadata.fields;
            let filename = self
                .relative
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| clean(s, 1024));
            fields.title =
                fields.title.or_else(|| facts.title.clone()).or(filename);
            if self.family != LibraryFamily::PersonalVideos {
                fields.creator =
                    fields.creator.or_else(|| facts.artist.clone());
                fields.album = facts.album.clone();
            }
            Some(LocalItem {
                kind,
                fields,
                metadata_invalid: metadata.invalid,
                sidecars: metadata.sidecars,
                artwork,
            })
        } else {
            None
        };
        if path::observe(&self.root, &self.relative).await? != self.observed {
            return Err(MediaError::Conflict("catalog_asset_changed".into()));
        }
        Ok(Inspection {
            candidate: self,
            streams,
            item,
        })
    }
}
