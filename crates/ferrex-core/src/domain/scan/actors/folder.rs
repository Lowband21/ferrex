use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::domain::media::extras::ExtrasParser;
use regex::Regex;
use tokio::fs;

use crate::domain::media::tv_parser::{EpisodeAddress, TvParser};
use crate::domain::scan::actors::messages::MediaKindHint;
use crate::domain::scan::actors::provider::episode_evidence::{
    EpisodeSidecar, embedded_enabled, embedded_episode, episode_sidecar,
    has_descendant_hint, season_hint,
};
use crate::domain::scan::orchestration::context::{
    FolderScanContext, MovieScanHierarchy, ScanNodeKind, SeasonFolderPath,
    SeasonFolderScanContext, SeasonLink, SeriesFolderScanContext, SeriesHint,
    SeriesLink,
};
use crate::error::{MediaError, Result};
use ferrex_model::{MediaID, VideoMediaType};

pub(in crate::domain::scan) mod ignore_rules;
use ignore_rules::IgnoreRules;
pub(in crate::domain::scan) use ignore_rules::{
    is_ignore_marker, is_scan_sidecar,
};

use super::messages::{
    FolderScanOutcome, FolderScanSummary, MediaFileDiscovered, ScanExclusion,
};
use crate::domain::scan::orchestration::job::{
    FolderScanJob, MediaFingerprint,
};
use crate::domain::scan::orchestration::scan_cursor::{
    ListingEntry, compute_listing_hash,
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
    pub directories: Vec<PathBuf>,
    pub media_files: Vec<PathBuf>,
    pub ancillary_files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_paths: Vec<(String, ScanExclusion)>,
    pub generated_listing_hash: String,
    /// Number of raw directory entries observed before scan-context filtering.
    #[serde(default)]
    pub total_entries: usize,
    /// True when the requested folder no longer exists or is no longer a directory.
    /// Missing folders reconcile as recursive tombstones instead of dead-lettering.
    #[serde(default)]
    pub folder_missing: bool,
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

/// Folder scan actor that performs filesystem operations for one folder per job.
#[derive(Debug)]
pub struct DefaultFolderScanActor {
    filters: ScannerFileFilterPolicy,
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
        Self {
            filters: ScannerFileFilterPolicy::default(),
        }
    }

    pub fn with_filter_policy(filters: ScannerFileFilterPolicy) -> Self {
        Self { filters }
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
        static SAMPLE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:^|[._-])(?:sample|minta)$").unwrap()
        });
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
        if entry.size < 300_000_000
            && SAMPLE.is_match(stem)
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

    async fn list_directory(
        &self,
        path: &Path,
        unreadable: &mut Vec<(String, ScanExclusion)>,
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
}

#[async_trait]
impl FolderScanActor for DefaultFolderScanActor {
    async fn plan_listing(
        &self,
        job: &FolderScanJob,
    ) -> Result<FolderListingPlan> {
        let context = &job.context;
        let folder_path = PathBuf::from(context.folder_path_norm());
        match fs::metadata(&folder_path).await {
            Ok(metadata) if !metadata.is_dir() => {
                tracing::warn!(
                    target: "scan::jobs",
                    path = %folder_path.display(),
                    "folder scan path is no longer a directory; reconciling as deleted"
                );
                return Ok(FolderListingPlan {
                    directories: Vec::new(),
                    media_files: Vec::new(),
                    ancillary_files: Vec::new(),
                    excluded_paths: Vec::new(),
                    generated_listing_hash: compute_listing_hash(&[]),
                    total_entries: 0,
                    folder_missing: true,
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!(
                    target: "scan::jobs",
                    path = %folder_path.display(),
                    "folder scan path no longer exists; reconciling as deleted"
                );
                return Ok(FolderListingPlan {
                    directories: Vec::new(),
                    media_files: Vec::new(),
                    ancillary_files: Vec::new(),
                    excluded_paths: Vec::new(),
                    generated_listing_hash: compute_listing_hash(&[]),
                    total_entries: 0,
                    folder_missing: true,
                });
            }
            Err(err) => {
                return Err(MediaError::Io(std::io::Error::other(format!(
                    "Failed to stat directory {}: {}",
                    folder_path.display(),
                    err
                ))));
            }
        }

        let library_root = context.library_root_path();
        let ignore = IgnoreRules::load(
            library_root,
            &folder_path,
            &self.filters.ignored_path_patterns,
        )
        .await?;
        let mut excluded_paths = Vec::new();
        let entries = self
            .list_directory(&folder_path, &mut excluded_paths)
            .await?;

        let mut directories = Vec::new();
        let mut media_files = Vec::new();
        let mut ancillary_files = Vec::new();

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
        for entry in &entries {
            let entry_path = folder_path.join(&entry.name);
            if entry.name.starts_with('.') {
                continue;
            }
            if ignore.excludes(library_root, &entry_path, entry.is_dir) {
                if entry.is_dir || self.is_media_file(&entry_path) {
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
                } else if !matches!(
                    context,
                    FolderScanContext::MovieLibraryRoot(_)
                ) {
                    let reason = if matches!(
                        entry.name.to_ascii_lowercase().as_str(),
                        "sample" | "samples" | "minta"
                    ) {
                        Some(ScanExclusion::Sample)
                    } else if ExtrasParser::extras_folder_patterns()
                        .iter()
                        .any(|(_, pattern, _)| pattern.is_match(&entry.name))
                    {
                        Some(ScanExclusion::Extra)
                    } else {
                        None
                    };
                    if let Some(reason) = reason {
                        excluded_paths.push((
                            entry_path.to_string_lossy().into_owned(),
                            reason,
                        ));
                    }
                }
            } else if self.is_media_file(&entry_path) {
                if let Some(reason) = self.excluded_video_reason(
                    context,
                    &entry_path,
                    entry,
                    &stems,
                ) {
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

        // Only the accepted roles contribute to this cursor. A prior scanner
        // included extras as primary files, so its hash must be re-evaluated.
        let tracked_names: BTreeSet<_> = directories
            .iter()
            .chain(&media_files)
            .filter_map(|path| path.file_name())
            .collect();
        let tracked_entries: Vec<_> = entries
            .iter()
            .filter(|entry| {
                tracked_names.contains(std::ffi::OsStr::new(&entry.name))
                    || is_scan_sidecar(Path::new(&entry.name))
            })
            .cloned()
            .collect();
        let generated_listing_hash = compute_listing_hash(&tracked_entries);
        Ok(FolderListingPlan {
            directories,
            media_files,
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
                    let sidecar = match episode_sidecar(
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
                        } else if default_season.is_some()
                            || TvParser::has_flat_episode_address(file)
                        {
                            EpisodeAddress::from_path_with_season(
                                file,
                                default_season,
                            )
                        } else {
                            None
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
        MovieFolderScanContext, MovieRootPath, SeriesRootPath,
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
        assert_eq!(listing.excluded_paths.len(), 6);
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
