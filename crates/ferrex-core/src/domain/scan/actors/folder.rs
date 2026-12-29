use crate::database::repository_ports::library::LibraryRepository;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use crate::domain::media::extras::ExtrasParser;
use crate::infra::media::metadata::FilenameParser;
use regex::Regex;
use tokio::fs;

use crate::domain::media::tv_parser::{EpisodeAddress, TvParser};
use crate::domain::scan::actors::messages::MediaKindHint;
use crate::domain::scan::actors::provider::episode_evidence::{
    EpisodeSidecar, embedded_enabled, embedded_episode, episode_sidecar,
    has_descendant_hint, season_hint,
};
use crate::domain::scan::actors::provider::evidence::is_of_extra;
use crate::domain::scan::orchestration::context::{
    FolderScanContext, MovieScanHierarchy, ScanNodeKind, SeasonFolderPath,
    SeasonFolderScanContext, SeasonLink, SeriesHint, SeriesLink,
};
use crate::error::{MediaError, Result};
use ferrex_model::{MediaID, VideoMediaType};

pub(in crate::domain::scan) mod ignore_rules;
pub use ignore_rules::is_hidden;
use ignore_rules::{IgnoreRules, is_blu_ray};
pub(in crate::domain::scan) use ignore_rules::{
    is_hidden_in, is_ignore_marker, is_scan_sidecar,
};
pub(in crate::domain::scan) mod links;
use links::leads_to_folder;
pub use links::without_ending;

use super::messages::{
    FolderScanOutcome, FolderScanSummary, MediaFileDiscovered, ScanExclusion,
};
use crate::domain::scan::orchestration::job::{
    FolderScanJob, MediaFingerprint,
};
use crate::domain::scan::orchestration::problem::{FileStamp, links_in};
use crate::domain::scan::orchestration::scan_cursor::{
    ListingEntry, compute_listing_hash,
};
use crate::domain::scan::trailers::{
    FoundTrailer, Home, Video, file_name, is_called_trailer, stem,
};

/// Work item accepted by a `FolderScanActor`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FolderScanCommand {
    pub job: FolderScanJob,
}

impl FolderScanCommand {
    pub fn context(&self) -> &FolderScanContext {
        &self.job.context
    }
}

/// Summary of filesystem entries to process.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FolderListingPlan {
    /// Snapshot the release parser for this listing and its cursor.
    #[serde(default)]
    pub anime_profile: bool,
    /// Local names, read once and used only for an enabled series profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anime_names: Vec<String>,
    /// The seasons of a series.
    pub directories: Vec<PathBuf>,
    /// Folders that nobody scans. A film or an episode in one of them is lost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_folders: Vec<PathBuf>,
    pub media_files: Vec<PathBuf>,
    /// They belong to a film or to the series. None of them is a media file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trailers: Vec<FoundTrailer>,
    pub ancillary_files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_paths: Vec<(String, ScanExclusion)>,
    pub generated_listing_hash: String,
    /// Number of raw directory entries observed before scan-context filtering.
    #[serde(default)]
    pub total_entries: usize,
    /// True when the requested folder no longer exists, is no longer a
    /// directory, or is hidden. Missing folders reconcile as recursive
    /// tombstones instead of dead-lettering.
    #[serde(default)]
    pub folder_missing: bool,
}

impl FolderListingPlan {
    /// The listing of a folder that is gone, or that no scan looks into.
    fn missing() -> Self {
        Self {
            generated_listing_hash: compute_listing_hash(&[]),
            folder_missing: true,
            ..Self::default()
        }
    }

    /// Whether the folder has neither a video nor the folder of a season.
    pub fn nothing_fits(&self) -> bool {
        self.media_files.is_empty() && self.directories.is_empty()
    }
}

/// What a listing holds for the media pipeline.
#[derive(Clone, Debug, Default)]
pub struct DiscoveredMedia {
    pub files: Vec<MediaFileDiscovered>,
    /// Files that look like media and still had to be left out.
    pub excluded_paths: Vec<(String, ScanExclusion)>,
}

/// Captures state while the folder scan actor is running.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FolderScanState {
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub discovered: Vec<MediaFileDiscovered>,
    pub enqueued_folders: Vec<FolderScanContext>,
}

impl FolderScanState {
    pub fn new(started_at: DateTime<Utc>) -> Self {
        Self {
            started_at,
            completed_at: None,
            discovered: Vec::new(),
            enqueued_folders: Vec::new(),
        }
    }

    pub fn complete(
        mut self,
        mut summary: FolderScanSummary,
    ) -> FolderScanSummary {
        let completed_at = Utc::now();
        self.completed_at = Some(completed_at);
        summary.completed_at = completed_at;
        summary
    }
}

/// Trait describing behaviour required from folder scan actors.
#[async_trait]
pub trait FolderScanActor: Send + Sync {
    async fn refresh_film_names(
        &self,
        _library: crate::types::ids::LibraryId,
        _files: &[String],
    ) -> Result<()> {
        Ok(())
    }

    async fn refresh_profile(
        &self,
        _library: crate::types::ids::LibraryId,
        _files: &[(uuid::Uuid, crate::api::types::catalog::AnimeTags)],
    ) -> Result<()> {
        Ok(())
    }

    async fn plan_listing(
        &self,
        job: &FolderScanJob,
    ) -> Result<FolderListingPlan>;

    async fn discover_media(
        &self,
        plan: &FolderListingPlan,
        job: &FolderScanJob,
    ) -> Result<Vec<MediaFileDiscovered>>;

    /// [`discover_media`](Self::discover_media), with the files it left out.
    async fn sort_media(
        &self,
        plan: &FolderListingPlan,
        job: &FolderScanJob,
    ) -> Result<DiscoveredMedia> {
        Ok(DiscoveredMedia {
            files: self.discover_media(plan, job).await?,
            excluded_paths: Vec::new(),
        })
    }

    async fn derive_child_contexts(
        &self,
        plan: &FolderListingPlan,
        command: &FolderScanJob,
    ) -> Result<Vec<FolderScanContext>>;

    fn finalize(
        &self,
        context: &FolderScanContext,
        plan: &FolderListingPlan,
        discovered: &[MediaFileDiscovered],
        children: &[FolderScanContext],
    ) -> Result<FolderScanSummary>;
}

/// Extension policy applied when classifying files during folder scans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannerFileFilterPolicy {
    media_extensions: BTreeSet<String>,
    ignored_extensions: BTreeSet<String>,
    ignored_path_patterns: Vec<String>,
}

impl ScannerFileFilterPolicy {
    pub fn new(
        media_extensions: impl IntoIterator<Item = String>,
        ignored_extensions: impl IntoIterator<Item = String>,
    ) -> Self {
        let media_extensions = media_extensions
            .into_iter()
            .filter_map(|ext| normalize_extension(&ext))
            .collect();
        let ignored_extensions = ignored_extensions
            .into_iter()
            .filter_map(|ext| normalize_extension(&ext))
            .collect();

        Self {
            media_extensions,
            ignored_extensions,
            ignored_path_patterns: Vec::new(),
        }
    }

    pub fn with_ignored_path_patterns(mut self, patterns: Vec<String>) -> Self {
        self.ignored_path_patterns = patterns;
        self
    }

    pub fn media_extensions(&self) -> impl Iterator<Item = &str> {
        self.media_extensions.iter().map(String::as_str)
    }

    pub(in crate::domain::scan) fn ignored_path_patterns(&self) -> &[String] {
        &self.ignored_path_patterns
    }

    pub fn ignored_extensions(&self) -> impl Iterator<Item = &str> {
        self.ignored_extensions.iter().map(String::as_str)
    }

    pub fn is_supported_media_ext(&self, ext: &str) -> bool {
        let Some(ext) = normalize_extension(ext) else {
            return false;
        };
        self.media_extensions.contains(&ext)
            && !self.ignored_extensions.contains(&ext)
    }

    pub fn is_media_file_path(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|ext| self.is_supported_media_ext(ext))
            .unwrap_or(false)
    }

    /// Whether scans leave out a video that a library has already. It can have
    /// got into a recycle bin, or somebody has made a rule since.
    pub(in crate::domain::scan) async fn leaves_out(
        &self,
        library: &Path,
        video: &Path,
    ) -> Result<bool> {
        if is_hidden_in(library, video) || !self.is_media_file_path(video) {
            return Ok(true);
        }
        let folder = video.parent().unwrap_or(library);
        let patterns = self.ignored_path_patterns();
        let rules = IgnoreRules::load(library, folder, patterns).await?;
        Ok(rules.excludes(library, video, false))
    }
}

impl Default for ScannerFileFilterPolicy {
    fn default() -> Self {
        Self::new(
            crate::domain::scan::scanner::settings::default_video_file_extensions_vec(),
            Vec::<String>::new(),
        )
    }
}

fn normalize_extension(ext: &str) -> Option<String> {
    let normalized = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    (!normalized.is_empty()
        && !normalized.contains('/')
        && !normalized.contains('\\')
        && !normalized.contains('*'))
    .then_some(normalized)
}

/// How many folders to read below one that nobody scans. There can be a copy
/// of a whole disk.
const MOST_FOLDERS_BELOW: usize = 50;

/// Folders that are often beside films and episodes, and have none that is
/// missed.
const FOLDERS_BESIDE_VIDEOS: [&str; 9] = [
    "backdrops",
    "clips",
    "extrafanart",
    "extrathumbs",
    "metadata",
    "plex versions",
    "sub",
    "subs",
    "subtitles",
];

/// Why nothing in a folder with this name is scanned.
fn excluded_folder_reason(name: &str) -> Option<ScanExclusion> {
    let mut extras = ExtrasParser::extras_folder_patterns().iter();
    match name.to_ascii_lowercase().as_str() {
        "sample" | "samples" | "minta" => Some(ScanExclusion::Sample),
        _ => extras
            .any(|(_, pattern, _)| pattern.is_match(name))
            .then_some(ScanExclusion::Extra),
    }
}

/// Whether a video is a short piece of another one, as far as its name and its
/// size tell.
fn is_sample(name: &str, size: u64) -> bool {
    static SAMPLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[._-])(?:sample|minta)$").unwrap()
    });
    size < 300_000_000 && SAMPLE.is_match(name)
}

/// Whether a folder has only what comes with a film or an episode, as far as
/// its name tells, such as `Subs` or `Extras`.
pub fn is_beside_a_title(name: &str) -> bool {
    let is = |known: &&str| known.eq_ignore_ascii_case(name);
    excluded_folder_reason(name).is_some()
        || FOLDERS_BESIDE_VIDEOS.iter().any(is)
}

/// Whether a folder belongs to the film or the series in the folder `title`,
/// such as `Subs` or `Making Of`.
fn belongs_to(name: &str, title: &Path) -> bool {
    let title = title.file_name().unwrap_or_default().to_string_lossy();
    // Another film can be called `The Interview (2014)`, but what follows the
    // year is no part of its title.
    let year = FilenameParser::new().find_year(name);
    let rest = year.map_or(name, |year| &name[year.end..]);
    let name = name.to_ascii_lowercase();
    // A NAS and Jellyfin keep pictures and small copies there.
    name.starts_with('@')
        || name.ends_with(".trickplay")
        || FOLDERS_BESIDE_VIDEOS.contains(&name.as_str())
        || is_of_extra(rest, &title)
}

/// Folder scan actor that performs filesystem operations for one folder per job.
pub struct DefaultFolderScanActor {
    filters: ScannerFileFilterPolicy,
    profiles: OnceLock<Arc<dyn LibraryRepository>>,
}

impl std::fmt::Debug for DefaultFolderScanActor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefaultFolderScanActor")
            .field("filters", &self.filters)
            .finish_non_exhaustive()
    }
}

/// Shared helper so other actors (e.g., LibraryActor) can apply the
/// same definition of what constitutes a media file.
pub fn is_supported_media_ext(ext: &str) -> bool {
    ScannerFileFilterPolicy::default().is_supported_media_ext(ext)
}

pub fn is_media_file_path(path: &Path) -> bool {
    ScannerFileFilterPolicy::default().is_media_file_path(path)
}

impl Default for DefaultFolderScanActor {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultFolderScanActor {
    pub fn new() -> Self {
        Self::with_filter_policy(ScannerFileFilterPolicy::default())
    }

    pub fn with_filter_policy(filters: ScannerFileFilterPolicy) -> Self {
        Self {
            filters,
            profiles: OnceLock::new(),
        }
    }

    /// Enabled once alongside the provider actor at server startup.
    pub fn enable_anime_profiles(&self, libraries: Arc<dyn LibraryRepository>) {
        let _ = self.profiles.set(libraries);
    }

    fn is_media_file(&self, path: &Path) -> bool {
        self.filters.is_media_file_path(path)
    }

    fn excluded_video_reason(
        &self,
        context: &FolderScanContext,
        path: &Path,
        entry: &ListingEntry,
        stems: &BTreeSet<String>,
    ) -> Option<ScanExclusion> {
        let stem = path.file_stem()?.to_str()?;
        let parent = path.parent()?.file_name()?.to_str()?;
        let is_movie_root =
            matches!(context, FolderScanContext::MovieLibraryRoot(_));
        let title_matches_folder = parent.eq_ignore_ascii_case(stem)
            || parent.rsplit_once(" (").is_some_and(|(title, suffix)| {
                title.eq_ignore_ascii_case(stem)
                    && suffix.strip_suffix(')').is_some_and(|year| {
                        year.len() == 4
                            && year.bytes().all(|byte| byte.is_ascii_digit())
                    })
            });
        if is_sample(stem, entry.size)
            && (is_movie_root || !title_matches_folder)
        {
            return Some(ScanExclusion::Sample);
        }
        if let Some(owner) = ExtrasParser::inline_extra_owner(stem) {
            let owner_matches_folder =
                !is_movie_root && parent.eq_ignore_ascii_case(owner);
            let owner_matches_sibling = stems.contains(&owner.to_lowercase());
            if owner_matches_folder
                || owner_matches_sibling
                || (context.series_root_path().is_some()
                    && TvParser::has_numbered_episode_address(path))
            {
                return Some(ScanExclusion::Extra);
            }
        }
        if context.series_root_path().is_none()
            && TvParser::has_numbered_episode_address(path)
        {
            return Some(ScanExclusion::EpisodeInMovieLibrary);
        }
        None
    }

    /// The videos among what is in a folder.
    fn videos(
        &self,
        root: &Path,
        folder: &Path,
        entries: &[ListingEntry],
        ignore: &IgnoreRules,
    ) -> Vec<Video> {
        let videos = entries.iter().filter_map(|entry| {
            let path = folder.join(&entry.name);
            let counts = !entry.is_dir
                && self.is_media_file(&path)
                && !is_hidden(&entry.name)
                && !is_sample(stem(&path), entry.size)
                && !ignore.excludes(root, &path, false);
            let stamp = FileStamp {
                size: entry.size,
                modified: entry.modified_ms,
            };
            counts.then_some(Video { path, stamp })
        });
        videos.collect()
    }

    /// The videos in a folder for extras. A link can lead anywhere, so it does
    /// not count.
    async fn videos_in(
        &self,
        root: &Path,
        folder: &Path,
    ) -> Result<Vec<Video>> {
        let patterns = &self.filters.ignored_path_patterns;
        let ignore = IgnoreRules::load(root, folder, patterns).await?;
        let (mut unreadable, mut links) = (Vec::new(), Vec::new());
        let entries = self
            .list_directory(folder, &mut unreadable, &mut links)
            .await?;
        Ok(self.videos(root, folder, &entries, &ignore))
    }

    async fn list_directory(
        &self,
        path: &Path,
        unreadable: &mut Vec<(String, ScanExclusion)>,
        links: &mut Vec<ListingEntry>,
    ) -> Result<Vec<ListingEntry>> {
        let mut entries = Vec::new();
        let mut dir = fs::read_dir(path).await.map_err(|e| {
            MediaError::Io(std::io::Error::other(format!(
                "Failed to read directory {}: {}",
                path.display(),
                e
            )))
        })?;

        while let Some(entry_res) = dir.next_entry().await.transpose() {
            let entry = match entry_res {
                Ok(ent) => ent,
                Err(e) => {
                    tracing::warn!(target: "scan::jobs", path = %path.display(), error = %e, "skipping unreadable directory entry");
                    unreadable.push((
                        path.to_string_lossy().into_owned(),
                        ScanExclusion::Unreadable,
                    ));
                    continue;
                }
            };

            let name_string = entry.file_name().to_string_lossy().to_string();
            let (is_dir, size, modified_ms) = match entry.metadata().await {
                Ok(metadata) => {
                    // Alias files can cross library audiences, even when the
                    // configured roots themselves are disjoint.
                    if metadata.file_type().is_symlink() {
                        let path = entry.path();
                        let is_dir = !self.is_media_file(&path)
                            && leads_to_folder(&path).await;
                        links.push(ListingEntry {
                            name: name_string,
                            is_dir,
                            size: 0,
                            modified_ms: 0,
                        });
                        continue;
                    }
                    let is_dir = metadata.is_dir();
                    let size = metadata.len();
                    let modified_ms = metadata
                        .modified()
                        .ok()
                        .and_then(|t| {
                            t.duration_since(std::time::UNIX_EPOCH).ok()
                        })
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or_default();
                    (is_dir, size, modified_ms)
                }
                Err(e) => {
                    tracing::warn!(target: "scan::jobs", entry = %name_string, path = %path.display(), error = %e, "skipping entry due to metadata error");
                    // A file that has just been removed is no problem.
                    if e.kind() != std::io::ErrorKind::NotFound {
                        unreadable.push((
                            path.join(&name_string)
                                .to_string_lossy()
                                .into_owned(),
                            ScanExclusion::Unreadable,
                        ));
                    }
                    continue;
                }
            };

            entries.push(ListingEntry {
                name: name_string,
                is_dir,
                size,
                modified_ms,
            });
        }

        Ok(entries)
    }

    /// Whether there is a video somewhere in a folder that nobody scans.
    async fn has_video(&self, root: &Path, folder: &Path) -> bool {
        let mut below = VecDeque::from([folder.to_owned()]);
        for _ in 0..MOST_FOLDERS_BELOW {
            let Some(folder) = below.pop_front() else {
                break;
            };
            match self.look_into(root, &folder, &mut below).await {
                Ok(false) => {}
                Ok(true) => return true,
                Err(error) => {
                    tracing::warn!(target: "scan::jobs", path = %folder.display(), %error, "skipping unreadable folder that is not scanned");
                }
            }
        }
        false
    }

    /// Whether there is a video directly in this folder. Adds the folders in it
    /// that could have one, too.
    async fn look_into(
        &self,
        root: &Path,
        folder: &Path,
        below: &mut VecDeque<PathBuf>,
    ) -> Result<bool> {
        let patterns = &self.filters.ignored_path_patterns;
        let ignore = IgnoreRules::load(root, folder, patterns).await?;
        let mut entries = fs::read_dir(folder).await?;
        while let Some(entry) = entries.next_entry().await? {
            let (path, kind) = (entry.path(), entry.file_type().await?);
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_hidden(&name) || ignore.excludes(root, &path, kind.is_dir()) {
                continue;
            }
            if kind.is_file() && self.is_media_file(&path) {
                return Ok(true);
            }
            if kind.is_dir()
                && excluded_folder_reason(&name).is_none()
                && !belongs_to(&name, folder)
            {
                below.push_back(path);
            }
        }
        Ok(false)
    }
}

#[async_trait]
impl FolderScanActor for DefaultFolderScanActor {
    async fn refresh_film_names(
        &self,
        library: crate::types::ids::LibraryId,
        files: &[String],
    ) -> Result<()> {
        if let Some(profiles) = self.profiles.get() {
            for chunk in files.chunks(256) {
                let mut updated = Vec::with_capacity(chunk.len());
                for path in chunk {
                    let names = crate::domain::scan::catalog::film_names(
                        Path::new(path),
                    )
                    .await;
                    updated.push((path.clone(), names));
                }
                profiles.refresh_film_names(library, &updated).await?;
            }
        }
        Ok(())
    }

    async fn refresh_profile(
        &self,
        library: crate::types::ids::LibraryId,
        files: &[(uuid::Uuid, crate::api::types::catalog::AnimeTags)],
    ) -> Result<()> {
        if let Some(profiles) = self.profiles.get() {
            profiles.refresh_episode_orders(library, files).await?;
        }
        Ok(())
    }

    async fn plan_listing(
        &self,
        job: &FolderScanJob,
    ) -> Result<FolderListingPlan> {
        let context = &job.context;
        let folder_path = PathBuf::from(context.folder_path_norm());
        let library_root = context.library_root_path();
        // The library can have films from a recycle bin. They leave it as if
        // the bin was gone.
        if is_hidden_in(library_root, &folder_path) {
            return Ok(FolderListingPlan::missing());
        }
        match fs::metadata(&folder_path).await {
            Ok(metadata) if !metadata.is_dir() => {
                tracing::warn!(
                    target: "scan::jobs",
                    path = %folder_path.display(),
                    "folder scan path is no longer a directory; reconciling as deleted"
                );
                return Ok(FolderListingPlan::missing());
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!(
                    target: "scan::jobs",
                    path = %folder_path.display(),
                    "folder scan path no longer exists; reconciling as deleted"
                );
                return Ok(FolderListingPlan::missing());
            }
            Err(err) => {
                return Err(MediaError::Io(std::io::Error::other(format!(
                    "Failed to stat directory {}: {}",
                    folder_path.display(),
                    err
                ))));
            }
        }

        let ignore = IgnoreRules::load(
            library_root,
            &folder_path,
            &self.filters.ignored_path_patterns,
        )
        .await?;
        let (mut excluded_paths, mut links) = (Vec::new(), Vec::new());
        let entries = self
            .list_directory(&folder_path, &mut excluded_paths, &mut links)
            .await?;

        let mut directories = Vec::new();
        let mut unknown_folders = Vec::new();
        let mut extras = Vec::new();
        let mut media_files = Vec::new();
        let mut ancillary_files = Vec::new();
        let is_library =
            matches!(context, FolderScanContext::MovieLibraryRoot(_));
        // The folder that is named after the film or the series.
        let title = context
            .series_root_path()
            .map_or(folder_path.as_path(), |series| Path::new(series.as_str()));

        let stems = entries
            .iter()
            .filter(|entry| {
                !entry.is_dir && self.is_media_file(Path::new(&entry.name))
            })
            .filter_map(|entry| {
                Path::new(&entry.name)
                    .file_stem()?
                    .to_str()
                    .map(str::to_lowercase)
            })
            .collect();
        let home = Home::of(context);
        let mut videos =
            self.videos(library_root, &folder_path, &entries, &ignore);
        let largest = videos.iter().map(|video| video.stamp.size).max();
        let largest = largest.unwrap_or_default();
        if matches!(home, Home::Series(_)) {
            // An episode can be called `Trailer`, too. An NFO file tells.
            let names: HashSet<_> =
                entries.iter().map(|entry| entry.name.as_str()).collect();
            videos.retain(|video| {
                let nfo = video.path.with_extension("nfo");
                !names.contains(file_name(&nfo))
            });
        }
        let mut trailers = home.trailers(&videos);
        let is_trailer: HashSet<_> = trailers
            .iter()
            .map(|one| PathBuf::from(&one.path))
            .collect();
        for entry in &entries {
            let entry_path = folder_path.join(&entry.name);
            if is_hidden(&entry.name) {
                continue;
            }
            if ignore.excludes(library_root, &entry_path, entry.is_dir) {
                if !is_library
                    && entry.is_dir
                    && is_blu_ray(&entry_path)
                    && !ignore.names(library_root, &entry_path, true)
                {
                    unknown_folders.push(entry_path);
                } else if entry.is_dir || self.is_media_file(&entry_path) {
                    excluded_paths.push((
                        entry_path.to_string_lossy().into_owned(),
                        ScanExclusion::IgnoreRule,
                    ));
                }
                continue;
            }
            if entry.is_dir {
                let has_hint =
                    if let Some(series_root) = context.series_root_path() {
                        has_descendant_hint(
                            Path::new(series_root.as_str()),
                            &entry_path,
                        )
                        .await?
                    } else {
                        false
                    };
                if has_hint {
                    directories.push(entry_path);
                } else if let FolderScanContext::Series(series) = context
                    && SeasonFolderPath::try_new_with_hint(
                        &series.series_root_path,
                        entry_path.to_string_lossy().into_owned(),
                        season_hint(&entry_path).await.unwrap_or_else(|error| {
                            tracing::warn!(path = %entry_path.display(), %error, "invalid season hint");
                            None
                        }),
                    ).is_ok()
                {
                    directories.push(entry_path);
                } else if !is_library {
                    let reason = excluded_folder_reason(&entry.name);
                    let belongs_here =
                        reason.is_some() || belongs_to(&entry.name, title);
                    if reason == Some(ScanExclusion::Extra)
                        || belongs_here
                            && is_called_trailer(&entry.name, file_name(title))
                    {
                        extras.push(entry_path.clone());
                    }
                    if let Some(reason) = reason {
                        excluded_paths.push((
                            entry_path.to_string_lossy().into_owned(),
                            reason,
                        ));
                    } else if !belongs_here {
                        unknown_folders.push(entry_path);
                    }
                }
            } else if is_trailer.contains(&entry_path) {
                // It comes with the film or the series.
            } else if self.is_media_file(&entry_path) {
                let reason = self
                    .excluded_video_reason(context, &entry_path, entry, &stems)
                    .or_else(|| {
                        home.is_of_episode(&entry_path, entry.size, largest)
                            .then_some(ScanExclusion::Extra)
                    });
                if let Some(reason) = reason {
                    excluded_paths.push((
                        entry_path.to_string_lossy().into_owned(),
                        reason,
                    ));
                } else {
                    // Evidence in the episode sidecar can identify a file
                    // whose basename alone has no episode address.
                    media_files.push(entry_path);
                }
            } else {
                ancillary_files.push(entry_path);
            }
        }

        if !extras.is_empty() {
            videos.retain(|video| media_files.contains(&video.path));
        }
        for folder in extras {
            match self.videos_in(library_root, &folder).await {
                Ok(inside) => {
                    let more = home.trailers_in(&folder, &inside, &videos);
                    trailers.extend(more);
                }
                Err(error) => {
                    tracing::warn!(target: "scan::jobs", path = %folder.display(), %error, "skipping unreadable folder for extras");
                }
            }
        }

        // What would count if it was no link is missing in the library.
        links.retain(|link| {
            let path = folder_path.join(&link.name);
            if is_hidden(&link.name)
                || ignore.names(library_root, &path, link.is_dir)
            {
                return false;
            }
            if link.is_dir {
                return is_library
                    || (excluded_folder_reason(&link.name).is_none()
                        && !belongs_to(&link.name, title));
            }
            self.is_media_file(&path)
                && !is_called_trailer(stem(&path), file_name(title))
                && !matches!(
                    self.excluded_video_reason(context, &path, link, &stems),
                    Some(ScanExclusion::Sample | ScanExclusion::Extra)
                )
        });
        if !links.is_empty() {
            excluded_paths.push((
                links_in(folder_path.display()),
                ScanExclusion::FolderWithLinks,
            ));
        }

        // Only the accepted roles contribute to this cursor. A prior scanner
        // included extras as primary files, so its hash must be re-evaluated.
        // The same goes for trailers, which nobody kept.
        let trailer_entries = trailers.iter().map(|trailer| {
            let path = Path::new(&trailer.path);
            let name = path.strip_prefix(&folder_path).unwrap_or(path);
            ListingEntry {
                name: format!("trailer/{}", name.display()),
                is_dir: false,
                size: trailer.stamp.size,
                modified_ms: trailer.stamp.modified,
            }
        });
        let tracked_names: BTreeSet<_> = directories
            .iter()
            .chain(&unknown_folders)
            .chain(&media_files)
            .filter_map(|path| path.file_name())
            .collect();
        let mut tracked_entries: Vec<_> = entries
            .iter()
            .filter(|entry| {
                tracked_names.contains(std::ffi::OsStr::new(&entry.name))
                    || is_scan_sidecar(Path::new(&entry.name))
            })
            .chain(&links)
            .cloned()
            .chain(trailer_entries)
            .collect();
        let anime_profile = match self.profiles.get() {
            Some(profiles) => {
                profiles.anime_profile(context.library_id()).await?
            }
            None => false,
        };
        let mut anime_names = Vec::new();
        if anime_profile {
            if let Some(root) = context.series_root_path() {
                anime_names = crate::domain::scan::catalog::profile_names(
                    Path::new(root.as_str()),
                )
                .await;
                for alias in &anime_names {
                    tracked_entries.push(ListingEntry {
                        name: format!("ferrex/anime-name/{}", alias),
                        is_dir: false,
                        size: 0,
                        modified_ms: 0,
                    });
                }
            }
            // A switch on an unchanged collection is itself a reason to
            // read release evidence. This name cannot occur in a directory.
            tracked_entries.push(ListingEntry {
                name: "ferrex/anime-profile/1".into(),
                is_dir: false,
                size: 0,
                modified_ms: 0,
            });
        }
        let generated_listing_hash = compute_listing_hash(&tracked_entries);
        Ok(FolderListingPlan {
            anime_profile,
            anime_names,
            directories,
            unknown_folders,
            media_files,
            trailers,
            ancillary_files,
            excluded_paths,
            generated_listing_hash,
            total_entries: entries.len(),
            folder_missing: false,
        })
    }

    async fn discover_media(
        &self,
        plan: &FolderListingPlan,
        job: &FolderScanJob,
    ) -> Result<Vec<MediaFileDiscovered>> {
        Ok(self.sort_media(plan, job).await?.files)
    }

    async fn sort_media(
        &self,
        plan: &FolderListingPlan,
        job: &FolderScanJob,
    ) -> Result<DiscoveredMedia> {
        let context = &job.context;

        let anime = plan.anime_profile;
        let only_hinted = if let FolderScanContext::Season(season) = context {
            let path = Path::new(season.season_folder_path.as_str());
            let root = Path::new(season.series_root_path.as_str());
            if path.parent() != Some(root) {
                true
            } else {
                SeasonFolderPath::try_new_under_series_root(
                    &season.series_root_path,
                    path.to_string_lossy().into_owned(),
                )
                .is_err()
                    && season_hint(path).await?.is_none()
            }
        } else {
            false
        };
        let use_embedded = if let Some(root) = context.series_root_path() {
            embedded_enabled(Path::new(root.as_str())).await?
        } else {
            false
        };

        let mut out = Vec::new();
        let mut excluded_paths = Vec::new();
        let mut leave_out = |file: &Path, reason: ScanExclusion| {
            excluded_paths.push((file.to_string_lossy().into_owned(), reason));
        };

        for file in &plan.media_files {
            let md = match fs::metadata(file).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(target: "scan::jobs", file = %file.display(), error = %e, "skipping file due to metadata error");
                    if e.kind() != std::io::ErrorKind::NotFound {
                        leave_out(file, ScanExclusion::Unreadable);
                    }
                    continue;
                }
            };
            let modified_ms = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or_default();

            let fingerprint = MediaFingerprint {
                device_id: None,
                inode: None,
                size: md.len(),
                mtime: modified_ms,
                weak_hash: None,
            };

            let (variant, kind_hint, node, hierarchy) = match context {
                FolderScanContext::Movie(movie_ctx)
                | FolderScanContext::MovieLibraryRoot(movie_ctx) => {
                    let hierarchy = MovieScanHierarchy {
                        movie_root_path: movie_ctx.movie_root_path.clone(),
                        movie_id: None,
                        extra_tag: None,
                    };
                    (
                        VideoMediaType::Movie,
                        MediaKindHint::Movie,
                        if matches!(
                            context,
                            FolderScanContext::MovieLibraryRoot(_)
                        ) {
                            ScanNodeKind::MovieFile
                        } else {
                            ScanNodeKind::MovieFolder
                        },
                        crate::domain::scan::AnalyzeScanHierarchy::Movie(
                            hierarchy,
                        ),
                    )
                }
                FolderScanContext::Season(_) | FolderScanContext::Series(_) => {
                    let Some(series_root_path) = context.series_root_path()
                    else {
                        continue;
                    };
                    let default_season = match context {
                        FolderScanContext::Season(season) => {
                            Some(season.season_number)
                        }
                        _ => None,
                    };
                    let series_path = Path::new(series_root_path.as_str());
                    let mut sidecar = match episode_sidecar(
                        file,
                        series_path,
                        default_season,
                    )
                    .await
                    {
                        Ok(evidence) => evidence,
                        Err(error) => {
                            tracing::warn!(path = %file.display(), %error, "invalid episode address sidecar");
                            leave_out(file, ScanExclusion::InvalidSidecar);
                            continue;
                        }
                    };
                    if anime {
                        let Ok((address, mut tags)) =
                            crate::domain::scan::catalog::profile_episode(
                                series_path,
                                file,
                                default_season,
                                sidecar.address,
                                &mut sidecar.title,
                            )
                            .await
                        else {
                            leave_out(file, ScanExclusion::InvalidSidecar);
                            continue;
                        };
                        for name in &plan.anime_names {
                            if tags.aliases.len() < 32
                                && !tags.aliases.contains(name)
                            {
                                tags.aliases.push(name.clone());
                            }
                        }
                        sidecar.address = address;
                        sidecar.anime = Some(tags);
                    }
                    if only_hinted
                        && sidecar.address.is_none()
                        && !sidecar.has_catalog_id()
                    {
                        continue;
                    }
                    let embedded = if use_embedded
                        && sidecar.address.is_none()
                        && !sidecar.has_catalog_id()
                    {
                        embedded_episode(file, series_path).await
                    } else {
                        None
                    };
                    let address = sidecar.address.or(embedded).or_else(|| {
                        if sidecar.has_catalog_id() {
                            Some(EpisodeAddress::ExplicitIdentity)
                        } else {
                            let usual = (default_season.is_some()
                                || TvParser::has_flat_episode_address(file))
                            .then(|| {
                                EpisodeAddress::from_path_with_season(
                                    file,
                                    default_season,
                                )
                            })
                            .flatten();
                            if anime
                                && matches!(
                                    usual,
                                    None | Some(
                                        EpisodeAddress::Absolute { .. }
                                    )
                                )
                            {
                                crate::domain::scan::catalog::profile_address(
                                    file,
                                    default_season,
                                )
                                .or(usual)
                            } else {
                                usual
                            }
                        }
                    });
                    let Some(address) = address else {
                        leave_out(file, ScanExclusion::EpisodeAddressMissing);
                        continue;
                    };
                    let (season, number) = match address {
                        EpisodeAddress::Numbered { season, first, .. } => {
                            if sidecar.address.is_none()
                                && embedded.is_none()
                                && default_season
                                    .is_some_and(|expected| expected != season)
                            {
                                leave_out(
                                    file,
                                    ScanExclusion::EpisodeInOtherSeason,
                                );
                                continue;
                            }
                            (season, first)
                        }
                        EpisodeAddress::Absolute { number } => {
                            (default_season.unwrap_or_default(), number)
                        }
                        _ => (default_season.unwrap_or_default(), 0),
                    };

                    let series_folder_name =
                        Path::new(series_root_path.as_str())
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| {
                                series_root_path.as_str().to_string()
                            });

                    let series_hint = SeriesHint {
                        title: series_folder_name.clone(),
                        slug: None,
                        year: None,
                        region: None,
                    };

                    let season_hierarchy = crate::domain::scan::orchestration::context::SeasonScanHierarchy {
                        series_root_path: series_root_path.clone(),
                        series: SeriesLink::Hint(series_hint),
                        season: SeasonLink::Number(season),
                    };

                    let hierarchy =
                        crate::domain::scan::orchestration::context::EpisodeScanHierarchy::from_season_hierarch(
                            season_hierarchy,
                            crate::domain::scan::orchestration::context::EpisodeLink::Hint(
                                crate::domain::scan::orchestration::context::EpisodeHint {
                                    number,
                                    title: sidecar.title.clone(),
                                    address: Some(address),
                                    sidecar: (sidecar != EpisodeSidecar::default()).then_some(sidecar),
                                },
                            ),
                        );

                    (
                        VideoMediaType::Episode,
                        MediaKindHint::Episode,
                        ScanNodeKind::EpisodeFile,
                        crate::domain::scan::AnalyzeScanHierarchy::Episode(
                            hierarchy,
                        ),
                    )
                }
            };

            let media_id = MediaID::new(variant);

            out.push(MediaFileDiscovered {
                library_id: context.library_id(),
                path_norm: file.to_string_lossy().to_string(),
                fingerprint,
                classified_as: kind_hint,
                media_id,
                variant,
                node: node.clone(),
                hierarchy: hierarchy.clone(),
                context: context.clone(),
                scan_reason: job.scan_reason,
            });
        }
        let reason = match context {
            FolderScanContext::Series(_) => ScanExclusion::FolderWithoutSeason,
            _ => ScanExclusion::MisplacedFolder,
        };
        let nothing_fits = plan.nothing_fits();
        for folder in &plan.unknown_folders {
            let is_lost = if is_blu_ray(folder) {
                // Nobody misses its films if they are also in files.
                nothing_fits
            } else {
                let root = context.library_root_path();
                self.has_video(root, folder).await
            };
            if is_lost {
                leave_out(folder, reason);
                // One is enough to know that nothing is where it should be.
                if nothing_fits {
                    break;
                }
            }
        }
        Ok(DiscoveredMedia {
            files: out,
            excluded_paths,
        })
    }

    async fn derive_child_contexts(
        &self,
        plan: &FolderListingPlan,
        job: &FolderScanJob,
    ) -> Result<Vec<FolderScanContext>> {
        let parent = &job.context;

        let mut children = Vec::new();

        let Some(series_root_path) = parent.series_root_path() else {
            return Ok(children);
        };
        let library_id = parent.library_id();
        let root = Path::new(series_root_path.as_str());
        let default_season = match parent {
            FolderScanContext::Season(season) => season.season_number,
            _ => 1,
        };

        for dir in &plan.directories {
            let folder_path_norm = dir.to_string_lossy().to_string();
            let explicit = season_hint(dir).await.unwrap_or_else(|error| {
                tracing::warn!(path = %dir.display(), %error, "invalid season hint");
                None
            });
            let context = match SeasonFolderPath::try_new_with_hint(
                series_root_path,
                &folder_path_norm,
                explicit,
            ) {
                Ok(pair) => Ok(pair),
                Err(_) if has_descendant_hint(root, dir).await? => {
                    SeasonFolderPath::hinted_descendant(
                        series_root_path,
                        folder_path_norm,
                    )
                    .map(|path| (path, explicit.unwrap_or(default_season)))
                }
                Err(error) => Err(error),
            };
            match context {
                Ok((season_folder_path, season_number)) => {
                    children.push(FolderScanContext::Season(
                        SeasonFolderScanContext {
                            library_id,
                            series_root_path: series_root_path.clone(),
                            season_folder_path,
                            season_number,
                        },
                    ));
                }
                Err(err) => {
                    tracing::warn!(
                        target: "scan::jobs",
                        error = %err,
                        folder = %dir.display(),
                        "skipping child directory (not a valid season folder)"
                    );
                    continue;
                }
            }
        }

        Ok(children)
    }

    fn finalize(
        &self,
        context: &FolderScanContext,
        plan: &FolderListingPlan,
        discovered: &[MediaFileDiscovered],
        children: &[FolderScanContext],
    ) -> Result<FolderScanSummary> {
        let outcome = if plan.folder_missing {
            FolderScanOutcome::Missing
        } else if !discovered.is_empty() || !children.is_empty() {
            FolderScanOutcome::Changed
        } else if plan.total_entries == 0 {
            FolderScanOutcome::Empty
        } else {
            FolderScanOutcome::Unsupported
        };

        Ok(FolderScanSummary {
            context: context.clone(),
            discovered_files: discovered.len(),
            enqueued_subfolders: children.len(),
            excluded_paths: plan.excluded_paths.clone(),
            listing_hash: plan.generated_listing_hash.clone(),
            outcome,
            completed_at: Utc::now(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::scan::context::{
        MovieFolderScanContext, MovieRootPath, SeriesFolderScanContext,
        SeriesRootPath,
    };
    use crate::domain::scan::orchestration::job::ScanReason;
    use crate::types::ids::LibraryId;

    fn movie_scan_job(library_root: &Path, movie_path: &Path) -> FolderScanJob {
        let library_root = library_root.to_string_lossy().to_string();
        let movie_path = movie_path.to_string_lossy().to_string();
        FolderScanJob {
            context: FolderScanContext::Movie(MovieFolderScanContext {
                library_id: LibraryId::new(),
                movie_root_path: MovieRootPath::try_new_under_library_root(
                    &library_root,
                    movie_path,
                )
                .expect("movie path under library root"),
            }),
            scan_reason: ScanReason::MaintenanceSweep,
            enqueue_time: Utc::now(),
            device_id: None,
        }
    }

    #[test]
    fn filter_policy_preserves_media_allow_and_ignore_lists() {
        let filters = ScannerFileFilterPolicy::new(
            vec![".MKV".to_string(), "mp4".to_string()],
            vec!["tmp".to_string()],
        );

        assert!(filters.is_media_file_path(Path::new("movie.mkv")));
        assert!(filters.is_media_file_path(Path::new("movie.MP4")));
        assert!(!filters.is_media_file_path(Path::new("movie.avi")));
        assert!(!filters.is_media_file_path(Path::new("partial.tmp")));
    }

    #[tokio::test]
    async fn missing_folder_reconciles_as_deleted_plan() {
        let temp = tempfile::tempdir().expect("tempdir");
        let missing_movie = temp.path().join("Deleted Movie");
        let actor = DefaultFolderScanActor::new();

        let plan = actor
            .plan_listing(&movie_scan_job(temp.path(), &missing_movie))
            .await
            .expect("missing folders should not fail planning");

        assert!(plan.folder_missing);
        assert!(plan.directories.is_empty());
        assert!(plan.media_files.is_empty());
        assert_eq!(plan.generated_listing_hash, compute_listing_hash(&[]));
    }

    #[tokio::test]
    async fn file_at_folder_path_reconciles_as_deleted_plan() {
        let temp = tempfile::tempdir().expect("tempdir");
        let movie_path = temp.path().join("Not A Directory");
        tokio::fs::write(&movie_path, b"not a directory")
            .await
            .expect("create file at scan path");
        let actor = DefaultFolderScanActor::new();

        let plan = actor
            .plan_listing(&movie_scan_job(temp.path(), &movie_path))
            .await
            .expect("non-directory paths should not fail planning");

        assert!(plan.folder_missing);
        assert!(plan.directories.is_empty());
        assert!(plan.media_files.is_empty());
        assert_eq!(plan.generated_listing_hash, compute_listing_hash(&[]));
    }

    #[tokio::test]
    async fn season_scan_skips_unparseable_and_misfiled_episode_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let show = temp.path().join("Show");
        let season = show.join("Staffel 1");
        tokio::fs::create_dir_all(&season)
            .await
            .expect("create season folder");
        for name in [
            "Show.S01E01.mkv",
            "Behind the Scenes.mkv",
            "Show.S02E01.mkv",
            "Show.S01E01-deleted1.mkv",
        ] {
            tokio::fs::write(season.join(name), b"")
                .await
                .expect("create episode file");
        }

        let series_root_path = SeriesRootPath::try_new_under_library_root(
            &temp.path().to_string_lossy(),
            show.to_string_lossy().to_string(),
        )
        .expect("series root under library root");
        let (season_folder_path, season_number) =
            SeasonFolderPath::try_new_under_series_root(
                &series_root_path,
                season.to_string_lossy().to_string(),
            )
            .expect("season folder under series root");
        assert_eq!(season_number, 1);

        let job = FolderScanJob {
            context: FolderScanContext::Season(SeasonFolderScanContext {
                library_id: LibraryId::new(),
                series_root_path,
                season_folder_path,
                season_number,
            }),
            scan_reason: ScanReason::MaintenanceSweep,
            enqueue_time: Utc::now(),
            device_id: None,
        };
        let actor = DefaultFolderScanActor::new();

        let plan = actor.plan_listing(&job).await.expect("plan season folder");
        assert_eq!(plan.media_files.len(), 3);
        assert_eq!(
            plan.excluded_paths,
            vec![(
                season
                    .join("Show.S01E01-deleted1.mkv")
                    .to_string_lossy()
                    .into_owned(),
                ScanExclusion::Extra,
            )]
        );

        let discovered = actor
            .discover_media(&plan, &job)
            .await
            .expect("bad files must not fail the season folder");
        assert_eq!(discovered.len(), 1);
        assert!(discovered[0].path_norm.ends_with("Show.S01E01.mkv"));
    }

    #[tokio::test]
    async fn series_listing_discovers_flat_episodes_and_contextual_seasons()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let show = temp.path().join("Dark (2017)");
        for name in ["Staffel 1", "02", "Dark Saison 3", "Not A Season"] {
            fs::create_dir_all(show.join(name)).await?;
        }
        for name in ["Dark S01E01.mkv", "Closing Party 01.mkv"] {
            fs::write(show.join(name), b"fixture").await?;
        }
        let series_root_path =
            SeriesRootPath::try_new(show.to_string_lossy().into_owned())?;
        let job = FolderScanJob {
            context: FolderScanContext::Series(SeriesFolderScanContext {
                library_id: LibraryId::new(),
                series_root_path,
            }),
            scan_reason: ScanReason::BulkSeed,
            enqueue_time: Utc::now(),
            device_id: None,
        };
        let actor = DefaultFolderScanActor::new();
        let listing = actor.plan_listing(&job).await?;
        let children = actor.derive_child_contexts(&listing, &job).await?;
        assert_eq!(
            children
                .iter()
                .filter_map(|context| match context {
                    FolderScanContext::Season(season) =>
                        Some(season.season_number),
                    _ => None,
                })
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([1, 2, 3])
        );
        let assets = actor.discover_media(&listing, &job).await?;
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].variant, VideoMediaType::Episode);
        assert!(assets[0].path_norm.ends_with("Dark S01E01.mkv"));
        Ok(())
    }

    #[tokio::test]
    async fn no_film_below_the_folder_of_another_gets_lost() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Rocky Films");
        let add = async |file: &str| -> Result<()> {
            let file = folder.join(file);
            fs::create_dir_all(file.parent().unwrap()).await?;
            // An empty `.ignore` hides the folder that it is in.
            let is_rule = file.ends_with(".ignore");
            let content: &[u8] = if is_rule { b"" } else { b"fixture" };
            Ok(fs::write(file, content).await?)
        };
        let actor = DefaultFolderScanActor::new();
        let job = movie_scan_job(temp.path(), &folder);
        let hash = async || -> Result<String> {
            Ok(actor.plan_listing(&job).await?.generated_listing_hash)
        };
        let lost = async || -> Result<BTreeSet<String>> {
            let plan = actor.plan_listing(&job).await?;
            let left_out = actor.sort_media(&plan, &job).await?.excluded_paths;
            let lost = left_out.iter().filter_map(|(path, reason)| {
                let path = Path::new(path).strip_prefix(&folder).ok()?;
                (*reason == ScanExclusion::MisplacedFolder)
                    .then(|| path.to_string_lossy().into_owned())
            });
            Ok(lost.collect())
        };

        add("BDMV/STREAM/00001.m2ts").await?;
        assert_eq!(lost().await?, BTreeSet::from(["BDMV".to_owned()]));
        // Now there is a file that can be played.
        add("Rocky (1976).mkv").await?;
        assert_eq!(lost().await?, BTreeSet::new());

        let before = hash().await?;
        for file in [
            "Rocky (1976) Bonus Disc/Training.mkv",
            "Making Of/Training.mkv",
            "Featurettes/Training.mkv",
            "Subs/2_English.mkv",
            "backdrops/theme.mp4",
            "@eaDir/Rocky (1976).mkv/SYNOPHOTO_FILM.mp4",
        ] {
            add(file).await?;
            assert_eq!(lost().await?, BTreeSet::new(), "{file}");
        }
        assert_eq!(hash().await?, before);

        for file in [
            "Rocky II (1979)/Rocky II.mkv",
            "The Interview (2014)/film.mkv",
            "More/Sets/Rocky III/Rocky III.mkv",
            "Artwork/poster.jpg",
            "Private/.ignore",
            "Private/Rocky.mkv",
        ] {
            add(file).await?;
        }
        let films = ["More", "Rocky II (1979)", "The Interview (2014)"];
        let films = films.map(str::to_owned);
        assert_eq!(lost().await?, BTreeSet::from(films));
        assert_ne!(hash().await?, before);
        Ok(())
    }

    #[tokio::test]
    async fn catalog_profile_listing_tracks_release_sidecars() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Harbor (2020)");
        fs::create_dir_all(&folder).await?;
        fs::write(folder.join("Harbor.mkv"), b"fixture").await?;
        let actor = DefaultFolderScanActor::new();
        let job = movie_scan_job(temp.path(), &folder);
        let original = actor.plan_listing(&job).await?;
        fs::write(folder.join("stats.json"), b"{}").await?;
        assert_eq!(
            original.generated_listing_hash,
            actor.plan_listing(&job).await?.generated_listing_hash
        );
        fs::write(folder.join("Harbor.ferrex.json"), br#"{"title":"New"}"#)
            .await?;
        let changed = actor.plan_listing(&job).await?;
        assert_ne!(
            original.generated_listing_hash,
            changed.generated_listing_hash
        );
        assert_eq!(original.media_files, changed.media_files);
        Ok(())
    }

    #[tokio::test]
    async fn every_change_of_a_trailer_is_noticed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Rocky (1976)");
        let put = async |file: &str, size: usize| -> Result<()> {
            let file = folder.join(file);
            fs::create_dir_all(file.parent().unwrap()).await?;
            Ok(fs::write(file, vec![0; size]).await?)
        };
        put("Rocky.mkv", 100).await?;
        let actor = DefaultFolderScanActor::new();
        let job = movie_scan_job(temp.path(), &folder);
        let mut before = actor.plan_listing(&job).await?;
        assert!(before.trailers.is_empty());

        // Nothing in the names of the last two says it, but their folders do.
        for (file, size, expected) in [
            ("Rocky - Official Trailer.mkv", 9, 1),
            ("Rocky - Official Trailer.mkv", 8, 1),
            ("Extras/Teaser.mkv", 9, 2),
            ("Extras/Training.mkv", 9, 2),
            ("Trailers/Fight.mkv", 9, 3),
            ("Rocky (1976) Trailers/Mickey.mkv", 9, 4),
        ] {
            put(file, size).await?;
            let plan = actor.plan_listing(&job).await?;
            assert_eq!(plan.trailers.len(), expected, "{file}");
            assert_eq!(
                plan.generated_listing_hash == before.generated_listing_hash,
                plan.trailers == before.trailers,
                "{file}"
            );
            assert_eq!(plan.media_files, [folder.join("Rocky.mkv")]);
            assert!(plan.unknown_folders.is_empty(), "{file}");
            before = plan;
        }
        let owner = folder.to_str();
        let mut trailers = before.trailers.iter();
        assert!(trailers.all(|one| one.beside.as_deref() == owner));
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn links_to_films_and_folders_are_noticed_but_not_followed()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let disk = temp.path().join("disk");
        let folder = temp.path().join("films/Rocky (1976)");
        fs::create_dir_all(disk.join("Rocky II (1979)")).await?;
        fs::create_dir_all(&folder).await?;
        fs::write(disk.join("film.mkv"), b"fixture").await?;
        fs::write(folder.join("Rocky.mkv"), b"fixture").await?;
        let link = |name: &str, target: &str| {
            std::os::unix::fs::symlink(disk.join(target), folder.join(name))
        };
        let actor = DefaultFolderScanActor::new();
        let job = movie_scan_job(folder.parent().unwrap(), &folder);
        let mut hash = actor.plan_listing(&job).await?.generated_listing_hash;

        for (name, target) in [
            ("poster.jpg", "film.mkv"),
            ("Rocky.srt", "gone.srt"),
            ("Rocky-trailer.mkv", "film.mkv"),
            ("Extras", "Rocky II (1979)"),
        ] {
            link(name, target)?;
        }
        let plan = actor.plan_listing(&job).await?;
        assert!(plan.excluded_paths.is_empty(), "{:?}", plan.excluded_paths);
        assert_eq!(plan.generated_listing_hash, hash);

        let place = links_in(folder.display());
        let missed = [(place, ScanExclusion::FolderWithLinks)];
        for (name, target) in [
            ("Rocky 4K.mkv", "film.mkv"),
            ("Rocky 720p.mkv", "gone.mkv"),
            ("Rocky II (1979)", "Rocky II (1979)"),
            ("Rocky III (1982)", "gone"),
        ] {
            link(name, target)?;
            let plan = actor.plan_listing(&job).await?;
            assert_eq!(plan.excluded_paths, missed, "{name}");
            assert_eq!(plan.media_files, [folder.join("Rocky.mkv")]);
            assert!(plan.unknown_folders.is_empty(), "{name}");
            // The next scan looks at the folder again.
            assert_ne!(plan.generated_listing_hash, hash, "{name}");
            hash = plan.generated_listing_hash;
        }
        Ok(())
    }

    #[tokio::test]
    async fn no_episode_in_a_folder_that_is_no_season_gets_lost() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let show = temp.path().join("The Interview (2005)");
        for file in [
            "Season 1/The Interview S01E01.mkv",
            "Season 1/The.Interview.S01E02-GRP/e02.mkv",
            "Season 1/Subs/2_English.mkv",
            "Season 1/Plex Versions/Mobile/The Interview S01E01.mp4",
            "Season 2/BDMV/STREAM/00001.m2ts",
            "The.Interview.S03.1080p-GRP/e01.mkv",
            "The.Interview.S04.1080p-GRP/poster.jpg",
            "Making Of/Training.mkv",
            "Extras/Training.mkv",
        ] {
            let file = show.join(file);
            fs::create_dir_all(file.parent().unwrap()).await?;
            fs::write(file, b"fixture").await?;
        }
        let scan_of = |context| FolderScanJob {
            context,
            scan_reason: ScanReason::BulkSeed,
            enqueue_time: Utc::now(),
            device_id: None,
        };
        let series_root_path =
            SeriesRootPath::try_new(show.to_string_lossy().into_owned())?;
        let series = FolderScanContext::Series(SeriesFolderScanContext {
            library_id: LibraryId::new(),
            series_root_path,
        });
        let mut jobs = vec![scan_of(series)];
        let actor = DefaultFolderScanActor::new();
        let plan = actor.plan_listing(&jobs[0]).await?;
        let seasons = actor.derive_child_contexts(&plan, &jobs[0]).await?;
        jobs.extend(seasons.into_iter().map(scan_of));

        let mut lost = BTreeSet::new();
        for job in &jobs {
            let plan = actor.plan_listing(job).await?;
            let left_out = actor.sort_media(&plan, job).await?.excluded_paths;
            for (path, reason) in left_out {
                let path = Path::new(&path).strip_prefix(&show).unwrap();
                let path = path.to_string_lossy().into_owned();
                lost.insert((path, reason.reason_code()));
            }
        }
        let expected = [
            ("Season 1/The.Interview.S01E02-GRP", "folder_not_scannable"),
            ("Season 2/BDMV", "folder_not_scannable"),
            ("The.Interview.S03.1080p-GRP", "folder_without_season"),
        ];
        let expected = expected.map(|(path, code)| (path.to_owned(), code));
        assert_eq!(lost, BTreeSet::from(expected));
        Ok(())
    }

    #[tokio::test]
    async fn loose_movies_protect_titles_and_obey_role_and_ignore_evidence()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        for name in [
            "The Interview (2014).mkv",
            "The Interview (2014)-trailer.mkv",
            "the-interview.sample.mkv",
            "A Movie S01E01.mkv",
            "plex-only.mkv",
            "jellyfin-only.mkv",
            "rescued.mkv",
            "configured.mkv",
        ] {
            fs::write(root.join(name), b"fixture").await?;
        }
        fs::write(
            root.join(".plexignore"),
            b"# scoped
plex-*.mkv
",
        )
        .await?;
        fs::write(
            root.join(".ignore"),
            b"jellyfin-*.mkv
rescued.mkv
!rescued.mkv
",
        )
        .await?;
        let job = FolderScanJob {
            context: FolderScanContext::MovieLibraryRoot(
                MovieFolderScanContext {
                    library_id: LibraryId::new(),
                    movie_root_path: MovieRootPath::try_new(
                        root.to_string_lossy().into_owned(),
                    )?,
                },
            ),
            scan_reason: ScanReason::BulkSeed,
            enqueue_time: Utc::now(),
            device_id: None,
        };
        let actor = DefaultFolderScanActor::with_filter_policy(
            ScannerFileFilterPolicy::default()
                .with_ignored_path_patterns(vec!["configured.mkv".into()]),
        );
        let listing = actor.plan_listing(&job).await?;
        let assets = actor.discover_media(&listing, &job).await?;
        assert_eq!(
            assets
                .iter()
                .map(|asset| asset.path_norm.as_str())
                .collect::<BTreeSet<_>>(),
            [
                root.join("The Interview (2014).mkv"),
                root.join("rescued.mkv")
            ]
            .iter()
            .map(|path| path.to_str().unwrap())
            .collect()
        );
        assert_eq!(listing.excluded_paths.len(), 5);
        let trailers = listing.trailers.iter();
        let trailers: Vec<_> = trailers
            .map(|one| (one.path.as_str(), one.beside.as_deref()))
            .collect();
        let film = root.join("The Interview (2014)");
        let trailer = root.join("The Interview (2014)-trailer.mkv");
        assert_eq!(
            trailers,
            [(trailer.to_str().unwrap(), Some(film.to_str().unwrap()))]
        );
        assert!(
            listing.excluded_paths.contains(&(
                root.join("the-interview.sample.mkv")
                    .to_string_lossy()
                    .into_owned(),
                ScanExclusion::Sample,
            ))
        );
        Ok(())
    }
}
