//! Provider-independent inventory and local evidence. Manual scans and
//! filesystem notifications use the same directory listing and resolver.
//! Discovery assigns no library item or provider identity.
mod anime;
mod artwork;
mod cue;
mod lyrics;
pub(crate) mod m3u;
mod music;
mod music_art;
pub(crate) use music_art::image_dependencies;
mod tag_reader;
pub use anime::automatic::{
    AnimeDirectory, AnimePass, AnimeQuery, EpisodeNumber,
};
pub(crate) use anime::release_revision;
pub use anime::{EpisodeSlice, Theme};
pub(super) use anime::{
    film_names, profile_address, profile_episode, profile_film, profile_names,
};
pub use music::VideoLink;
mod metadata;
pub use crate::infra::media::catalog_file as path;
mod probe;

pub use artwork::{Artwork, ArtworkSlot, Picture, Selection};
pub use metadata::{LocalFields, Upload};
pub use probe::{CONTAINERS, MediaTools, ProbeNotes, StreamFacts};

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
        LibraryFamily::MixedVideo => ItemKind::Movie,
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

pub(super) fn consider(path: &Path, filters: &ScannerFileFilterPolicy) -> bool {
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Candidate {
    pub root: PathBuf,
    pub relative: PathBuf,
    pub family: LibraryFamily,
    pub observed: path::Observation,
    unique_stem: bool,
    single_owner: bool,
    cue_sheet: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "music_art::Files::empty")]
    images: music_art::Files,
    lyric_files: Vec<(String, PathBuf)>,
}

#[derive(Debug)]
pub struct Folder {
    pub directories: Vec<PathBuf>,
    pub candidates: Vec<Candidate>,
    pub(crate) playlists: Vec<PathBuf>,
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
            playlists: Vec::new(),
        });
    }
    if tokio::fs::canonicalize(&dir).await? != dir {
        return Err(MediaError::InvalidMedia("catalog_root_moved".into()));
    }
    let rules =
        IgnoreRules::load(root, &dir, filters.ignored_path_patterns()).await?;
    let mut listing = tokio::fs::read_dir(&dir).await?;
    let mut directories = Vec::new();
    let mut playlists = Vec::new();
    let mut cues = Vec::new();
    let mut images = music_art::Index::default();
    let mut lyric_files: HashMap<String, Vec<(String, PathBuf)>> =
        HashMap::new();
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
        } else if family == LibraryFamily::Music
            && kind.is_file()
            && music_art::image(&path)
        {
            images.add(path);
        } else if kind.is_file()
            && family == LibraryFamily::Music
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
        {
            cues.push(path);
        } else if kind.is_file()
            && family == LibraryFamily::Music
            && let Some((name, tag)) = lyrics::named(&path)
        {
            lyric_files
                .entry(name.to_owned())
                .or_default()
                .push((tag.to_owned(), path));
        } else if kind.is_file()
            && family == LibraryFamily::Music
            && m3u::matches(&path)
        {
            if selected.is_none_or(|files| files.contains(&path)) {
                playlists.push(path);
            }
        } else if kind.is_file() && consider(&path, filters) {
            *stems
                .entry(path.file_stem().unwrap_or_default().to_owned())
                .or_insert(0usize) += 1;
            files.push(path);
        }
    }
    let single_owner = files.len() == 1;
    if let Some(selected) = selected {
        // One CUE may name several sources or change which sheet belongs
        // to each. A new translation can be qualified by filename or stem.
        let music = family == LibraryFamily::Music;
        let sheet = music
            && selected.iter().any(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
            });
        if !sheet {
            let names: HashSet<_> = selected
                .iter()
                .filter(|_| music)
                .filter_map(|p| lyrics::named(p).map(|(name, _)| name))
                .collect();
            files.retain(|p| {
                selected.contains(p)
                    || (!names.is_empty()
                        && [p.file_name(), p.file_stem()]
                            .into_iter()
                            .flatten()
                            .filter_map(|n| n.to_str())
                            .any(|n| names.contains(n)))
            });
        }
    }
    if family == LibraryFamily::Music && !files.is_empty() {
        images
            .collect_shared(root, relative, &directories, filters)
            .await;
    }
    let mut candidates = Vec::with_capacity(files.len());
    for relative in files {
        let observed = path::observe(root, &relative).await?;
        let unique_stem =
            stems.get(relative.file_stem().unwrap_or_default()) == Some(&1);
        let cue_sheet = cues
            .iter()
            .find(|p| p.file_stem() == relative.file_stem())
            .or_else(|| if cues.len() == 1 { cues.first() } else { None })
            .cloned();
        let mut translations = Vec::new();
        if !lyric_files.is_empty() {
            // A same-stem language suffix can also be the literal title of
            // another file. Its own primary sheet always takes precedence.
            let mut tags = HashSet::new();
            for name in [
                relative.file_name(),
                relative.file_stem().filter(|_| unique_stem),
            ]
            .into_iter()
            .flatten()
            .filter_map(|s| s.to_str())
            {
                let Some(mut rows) = lyric_files.remove(name) else {
                    continue;
                };
                rows.sort();
                for (tag, path) in rows {
                    if !stems.contains_key(path.file_stem().unwrap_or_default())
                        && tags.insert(tag.to_ascii_lowercase())
                    {
                        translations.push((tag, path));
                    }
                    if translations.len()
                        >= crate::api::types::catalog::MAX_LYRIC_TRACKS + 1
                    {
                        break;
                    }
                }
                if translations.len()
                    >= crate::api::types::catalog::MAX_LYRIC_TRACKS + 1
                {
                    break;
                }
            }
        }
        candidates.push(Candidate {
            images: images.files(&relative, unique_stem, single_owner),
            lyric_files: translations,
            cue_sheet,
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
        playlists,
    })
}

#[derive(Debug)]
pub struct LocalItem {
    pub kind: ItemKind,
    pub fields: LocalFields,
    pub metadata_invalid: bool,
    pub release_revision: Option<String>,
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
        mut self,
        tools: &MediaTools,
        existing: Option<StreamFacts>,
    ) -> Result<Inspection> {
        let mut kind = local_kind(self.family).ok_or_else(|| {
            MediaError::InvalidMedia("unsupported_catalog_family".into())
        })?;
        let mut streams = match existing {
            Some(mut known) => {
                if self.family == LibraryFamily::Music {
                    tools
                        .complete_clock(
                            &mut known,
                            &self.root,
                            &self.relative,
                            &self.observed,
                        )
                        .await;
                }
                Some(known)
            }
            None => tools
                .inspect(
                    &self.root,
                    &self.relative,
                    &self.observed,
                    self.family == LibraryFamily::Music,
                )
                .await
                .ok(),
        };
        let item = if let Some(facts) =
            streams.as_mut().filter(|s| kind.accepts(s.content))
        {
            let mut metadata = metadata::Metadata::load(&self).await;
            let mut release_revision = None;
            match self.family {
                LibraryFamily::Music => {
                    let mut music = facts.notes.music.clone();
                    let mut lyrics = facts.notes.lyrics.clone();
                    match music::sidecars(
                        &self,
                        &mut music,
                        &mut lyrics,
                        &mut metadata.sidecars,
                    )
                    .await
                    {
                        Ok(link) => metadata.fields.video_link = link,
                        Err(()) => metadata.invalid = true,
                    }
                    if !music.video
                        && let Some(path) = &self.cue_sheet
                    {
                        metadata.sidecars.push(path.clone());
                        if cue::load(&self, path, &mut music).await.is_err() {
                            metadata.invalid = true;
                        }
                    }
                    self.images.match_album(&music);
                    metadata.fields.folders = music::folders(&self);
                    metadata.fields.album_key = music::album_key(&self, &music);
                    metadata.fields.album.clone_from(&music.album);
                    if facts.title.is_none() && music.cue_tracks.len() == 1 {
                        metadata.fields.title =
                            Some(music.cue_tracks[0].title.clone());
                    }
                    let mut notes = crate::api::types::catalog::MediaNotes {
                        music: Some(music),
                        lyrics,
                        ..Default::default()
                    };
                    lyrics::languages(
                        &self,
                        &mut metadata.sidecars,
                        &mut notes,
                    )
                    .await;
                    metadata.fields.notes = Some(notes);
                }
                LibraryFamily::MixedVideo => {
                    match anime::load(
                        &self,
                        facts,
                        &mut metadata.fields.title,
                        &mut metadata.sidecars,
                    )
                    .await
                    {
                        Ok((
                            anime,
                            markers,
                            episodes,
                            themes,
                            ids,
                            revision,
                        )) => {
                            metadata.fields.references = ids;
                            release_revision = Some(revision);
                            metadata.fields.episodes = episodes;
                            metadata.fields.themes = themes;
                            if anime.episode.is_some() {
                                kind = ItemKind::Episode;
                            }
                            metadata.fields.notes =
                                Some(crate::api::types::catalog::MediaNotes {
                                    anime: Some(anime),
                                    markers,
                                    ..Default::default()
                                });
                        }
                        Err(()) => metadata.invalid = true,
                    }
                }
                _ => {}
            }
            if let Some(notes) = &mut metadata.fields.notes
                && serde_json::to_vec(notes)?.len()
                    > crate::api::types::catalog::MAX_NOTES_BYTES
            {
                notes.lyrics = None;
                notes.lyric_tracks.clear();
                notes.lyric_language = None;
                if serde_json::to_vec(notes)?.len()
                    > crate::api::types::catalog::MAX_NOTES_BYTES
                {
                    metadata.fields.notes = None;
                    metadata.invalid = true;
                }
            }
            let mut artwork = Vec::new();
            for slot in [
                ArtworkSlot::Cover,
                ArtworkSlot::Thumbnail,
                ArtworkSlot::Backdrop,
            ] {
                let art = if self.family == LibraryFamily::Music {
                    self.images.resolve(slot, &self, facts, tools).await
                } else {
                    Artwork::resolve(slot, &self, &metadata, facts, tools).await
                };
                artwork.push(art);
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
                fields.album = fields.album.or_else(|| facts.album.clone());
            }
            Some(LocalItem {
                kind,
                fields,
                metadata_invalid: metadata.invalid,
                release_revision,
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
