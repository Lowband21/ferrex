//! Why a scan could not use a file or a folder.
//!
//! Every problem has a stable code. It tells programs what to offer, and it
//! stands for one sentence that tells people what happened and what to do next.

use std::{
    collections::{HashMap, HashSet},
    fmt::Display,
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::{
    job::{JobKind, MediaFingerprint},
    lease::JobLease,
};
use crate::{
    api::types::MediaProblemKind, domain::scan::actors::ScanExclusion,
    error::Result, types::LibraryId,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum ProblemCode {
    FileUnreadable,
    FileNotPermitted,
    FileEmpty,
    MediaUnreadable,
    MatchNotFound,
    ProviderIdNotFound,
    TitleMissing,
    SeriesUnresolved,
    SeasonNotFound,
    EpisodeNotFound,
    EpisodeAddressMissing,
    EpisodeAddressNotFound,
    EpisodeInOtherSeason,
    EpisodeRangeInvalid,
    AbsoluteOrderRequired,
    LocalEpisodeAddress,
    MatchAmbiguous,
    IdentityConflict,
    EpisodeAddressAmbiguous,
    EpisodeIdentityConflict,
    ProviderKeyRefused,
    ProviderRateLimited,
    ProviderUnavailable,
    ProviderFailed,
    EpisodeOrderNotConfigured,
    SidecarInvalid,
    TranscriptFailed,
    ArtworkNotFound,
    ArtworkUnavailable,
    FolderUnreadable,
    FolderNotPermitted,
    FolderNotScannable,
    FolderWithoutSeason,
    FolderWithoutVideo,
    FolderWithLinks,
    EpisodeInMovieLibrary,
    TimedOut,
    Interrupted,
    InternalError,
}

impl ProblemCode {
    const ALL: [Self; 39] = [
        Self::FileUnreadable,
        Self::FileNotPermitted,
        Self::FileEmpty,
        Self::MediaUnreadable,
        Self::MatchNotFound,
        Self::ProviderIdNotFound,
        Self::TitleMissing,
        Self::SeriesUnresolved,
        Self::SeasonNotFound,
        Self::EpisodeNotFound,
        Self::EpisodeAddressMissing,
        Self::EpisodeAddressNotFound,
        Self::EpisodeInOtherSeason,
        Self::EpisodeRangeInvalid,
        Self::AbsoluteOrderRequired,
        Self::LocalEpisodeAddress,
        Self::MatchAmbiguous,
        Self::IdentityConflict,
        Self::EpisodeAddressAmbiguous,
        Self::EpisodeIdentityConflict,
        Self::ProviderKeyRefused,
        Self::ProviderRateLimited,
        Self::ProviderUnavailable,
        Self::ProviderFailed,
        Self::EpisodeOrderNotConfigured,
        Self::SidecarInvalid,
        Self::TranscriptFailed,
        Self::ArtworkNotFound,
        Self::ArtworkUnavailable,
        Self::FolderUnreadable,
        Self::FolderNotPermitted,
        Self::FolderNotScannable,
        Self::FolderWithoutSeason,
        Self::FolderWithoutVideo,
        Self::FolderWithLinks,
        Self::EpisodeInMovieLibrary,
        Self::TimedOut,
        Self::Interrupted,
        Self::InternalError,
    ];

    /// Its name, its kind, what happened in a few words, and the same with
    /// what to do next.
    fn facts(
        self,
    ) -> (&'static str, MediaProblemKind, &'static str, &'static str) {
        use MediaProblemKind::*;
        match self {
            Self::FileUnreadable => (
                "file_unreadable",
                Unreadable,
                "The file cannot be read",
                "The server could not read this file. Check the disk it is on, then scan again.",
            ),
            Self::FileNotPermitted => (
                "file_permission_denied",
                Unreadable,
                "The server may not read the file",
                "The server may not read this file. Give it read access, then scan again.",
            ),
            Self::FileEmpty => (
                "file_empty",
                Unreadable,
                "The file is empty",
                "This file is empty. Copy it again, then scan again.",
            ),
            Self::MediaUnreadable => (
                "media_unreadable",
                Unreadable,
                "The file is damaged or not complete",
                "This file could not be read as a video. It may be damaged, or its copy was not finished. Check the file, then scan again.",
            ),
            Self::MatchNotFound => (
                "media_match_not_found",
                Unmatched,
                "No title fits the name",
                "Nothing in the catalog fits this title and year. Correct the name or add a provider ID to it, then scan again.",
            ),
            Self::ProviderIdNotFound => (
                "provider_id_not_found",
                Unmatched,
                "The number given for it does not exist",
                "The provider ID given for this does not exist. Correct the ID, then scan again.",
            ),
            Self::TitleMissing => (
                "title_missing",
                Unmatched,
                "The name has no title",
                "The folder name has no title to search for. Rename the folder or add a provider ID to it, then scan again.",
            ),
            Self::SeriesUnresolved => (
                "series_unresolved",
                Unmatched,
                "The series is not known yet",
                "The series of this episode is not identified yet. Solve the problem of the series folder first, then scan again.",
            ),
            Self::SeasonNotFound => (
                "season_not_found",
                Unmatched,
                "The series has no such season",
                "The catalog has no such season for this series. Check the season number, then scan again.",
            ),
            Self::EpisodeNotFound => (
                "episode_not_found",
                Unmatched,
                "The season has no such episode",
                "The catalog has no such episode in this season. Check the episode number, then scan again.",
            ),
            Self::EpisodeAddressMissing => (
                "episode_address_missing",
                Unmatched,
                "The name has no episode number",
                "The file name does not say which episode this is. Use a name with a number such as S01E02, then scan again.",
            ),
            Self::EpisodeAddressNotFound => (
                "episode_address_not_found",
                Unmatched,
                "No episode has this number or date",
                "The catalog has no episode with this number or date in the chosen order. Check the name of the file, then scan again.",
            ),
            Self::EpisodeInOtherSeason => (
                "episode_in_other_season",
                Unmatched,
                "The folder is for another season",
                "The file name gives another season than its folder. Move or rename the file, then scan again.",
            ),
            Self::EpisodeRangeInvalid => (
                "invalid_episode_range",
                Unmatched,
                "The episode numbers make no sense",
                "The range of episodes in the file name is reversed or too long. Correct the name, then scan again.",
            ),
            Self::AbsoluteOrderRequired => (
                "episode_absolute_order_required",
                Unmatched,
                "The name counts across all seasons",
                "The file name counts episodes across seasons. Choose an absolute episode order for this series, then scan again.",
            ),
            Self::LocalEpisodeAddress => (
                "local_episode_requires_special_address",
                Unmatched,
                "An episode of your own needs a number from 1000",
                "An episode of your own needs a number in season 0 from 1000 to 32767. Rename the file, then scan again.",
            ),
            Self::MatchAmbiguous => (
                "media_match_ambiguous",
                Ambiguous,
                "Several titles fit the name equally well",
                "Several titles in the catalog fit this name. Add the year or a provider ID to the name, then scan again.",
            ),
            Self::IdentityConflict => (
                "media_identity_conflict",
                Ambiguous,
                "The numbers given for it disagree",
                "The provider IDs given for this belong to different titles. Keep only the right one, then scan again.",
            ),
            Self::EpisodeAddressAmbiguous => (
                "episode_address_ambiguous",
                Ambiguous,
                "Several episodes fit the name",
                "Several episodes fit this number or date. Add a hint that names the episode, then scan again.",
            ),
            Self::EpisodeIdentityConflict => (
                "episode_identity_conflict",
                Ambiguous,
                "It is not clear which episode this is",
                "The name, the sidecar file and the catalog disagree about which episode this is. Correct the one that is wrong, then scan again.",
            ),
            Self::ProviderKeyRefused => (
                "provider_key_refused",
                Metadata,
                "The provider does not accept the key",
                "The metadata provider refused the key of this server. Correct it in the console under Metadata. Once it is accepted, the server looks again by itself.",
            ),
            Self::ProviderRateLimited => (
                "provider_rate_limited",
                Metadata,
                "The provider had too much to do",
                "The metadata provider asked the server to wait, several times in a row. Scan again later.",
            ),
            Self::ProviderUnavailable => (
                "provider_unavailable",
                Metadata,
                "The provider could not be reached",
                "The metadata provider could not be reached. Check the connection of the server, then scan again.",
            ),
            Self::ProviderFailed => (
                "provider_error",
                Metadata,
                "The answer of the provider makes no sense",
                "The metadata provider gave an answer that the server could not use. Scan again later.",
            ),
            Self::EpisodeOrderNotConfigured => (
                "episode_order_not_configured",
                Metadata,
                "The order of the episodes needs a key",
                "The episode order chosen for this series comes from TheTVDB, which needs a key. Enter a valid TVDB token in the console under Metadata, then scan again.",
            ),
            Self::SidecarInvalid => (
                "sidecar_invalid",
                Metadata,
                "A file beside it is not valid",
                "An NFO, .plexmatch or hint file for this is not valid. Correct or remove it, then scan again.",
            ),
            Self::TranscriptFailed => (
                "transcript_failed",
                Metadata,
                "The subtitles cannot be read",
                "The subtitles in this file could not be read, so a search does not find what is said in it.",
            ),
            Self::ArtworkNotFound => (
                "artwork_not_found",
                Artwork,
                "The artwork does not exist any more",
                "The provider no longer has the artwork for this. Choose another picture.",
            ),
            Self::ArtworkUnavailable => (
                "artwork_unavailable",
                Artwork,
                "The artwork could not be stored",
                "The artwork for this could not be downloaded or stored. Check the connection and the disk space of the server.",
            ),
            Self::FolderUnreadable => (
                "folder_unreadable",
                Folder,
                "The folder cannot be read",
                "The server could not read this folder. Check that the disk or share is connected, then scan again.",
            ),
            Self::FolderNotPermitted => (
                "folder_permission_denied",
                Folder,
                "The server may not read the folder",
                "The server may not read this folder. Give it read access, then scan again.",
            ),
            Self::FolderNotScannable => (
                "folder_not_scannable",
                Folder,
                "The folder is in the wrong place",
                "The scanner does not look at folders in this place. Move it to where films or seasons belong, or move its videos one folder up, then scan again.",
            ),
            Self::FolderWithoutSeason => (
                "folder_without_season",
                Folder,
                "The folder is not named like a season",
                "Episodes are only found in folders with a name such as Season 1 or Specials. Rename this folder, or move its videos into one of those, then scan again.",
            ),
            Self::FolderWithoutVideo => (
                "unsupported_media_layout",
                Folder,
                "The folder has no video that fits",
                "This folder has no video that the library can use. Films belong directly in their folder, episodes in folders with a name such as Season 1.",
            ),
            Self::FolderWithLinks => (
                "folder_with_links",
                Folder,
                "Ferrex does not follow the links in this folder",
                "This folder has links to videos or to other folders, and Ferrex does not follow links. Add the folder with the real files to the library, or use hard links, then scan again.",
            ),
            Self::EpisodeInMovieLibrary => (
                "scan_episode_in_movie_library",
                Folder,
                "This is an episode among films",
                "This file is named like an episode, but it is in a film library. Move it to a series library or rename it.",
            ),
            Self::TimedOut => (
                "timed_out",
                Internal,
                "It took too long",
                "The server needed too long for this, several times in a row. Scan again when it has less to do.",
            ),
            Self::Interrupted => (
                "interrupted",
                Internal,
                "The server stopped meanwhile",
                "The server stopped several times while it worked on this. Scan again.",
            ),
            Self::InternalError => (
                "internal_error",
                Internal,
                "The server failed",
                "The server failed to finish this. Its log has the details. Scan again, and report it if it stays.",
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        self.facts().0
    }

    pub fn kind(self) -> MediaProblemKind {
        self.facts().1
    }

    /// What happened, in a sentence without a full stop.
    pub fn brief(self) -> &'static str {
        self.facts().2
    }

    /// What happened and what to do next.
    pub fn message(self) -> &'static str {
        self.facts().3
    }

    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|known| known.as_str() == code)
    }

    /// The reason a folder scan had for leaving out a path, unless it was on
    /// purpose.
    pub fn of_exclusion(exclusion: ScanExclusion) -> Option<Self> {
        match exclusion {
            ScanExclusion::Sample
            | ScanExclusion::Extra
            | ScanExclusion::IgnoreRule => None,
            ScanExclusion::EpisodeInMovieLibrary => {
                Some(Self::EpisodeInMovieLibrary)
            }
            ScanExclusion::MisplacedFolder => Some(Self::FolderNotScannable),
            ScanExclusion::FolderWithoutSeason => {
                Some(Self::FolderWithoutSeason)
            }
            ScanExclusion::FolderWithLinks => Some(Self::FolderWithLinks),
            ScanExclusion::Unreadable => Some(Self::FileUnreadable),
            ScanExclusion::InvalidSidecar => Some(Self::SidecarInvalid),
            ScanExclusion::EpisodeAddressMissing => {
                Some(Self::EpisodeAddressMissing)
            }
            ScanExclusion::EpisodeInOtherSeason => {
                Some(Self::EpisodeInOtherSeason)
            }
        }
    }

    /// Why a file could not be opened as a video.
    pub fn of_probe(error: &str, size: u64) -> Self {
        if size == 0 {
            Self::FileEmpty
        } else if error.to_lowercase().contains("permission denied") {
            Self::FileNotPermitted
        } else {
            Self::MediaUnreadable
        }
    }

    /// Why a job failed for good. The scanner's own codes come through as they
    /// are; everything else is told apart by the words of the error.
    pub fn of_failed_job(
        kind: JobKind,
        about_episode: bool,
        error: Option<&str>,
    ) -> Self {
        let error = error.unwrap_or_default();
        let lower = error.to_lowercase();
        let has =
            |words: &[&str]| words.iter().any(|word| lower.contains(word));

        // Some codes carry numbers: `episode_not_found:1399:1:99`.
        let head = error.split(':').next().unwrap_or_default().trim();
        if let Some(code) = Self::parse(head) {
            return match code {
                // An episode has a code of its own for everything about it, so
                // this is about the series that it looked for.
                Self::MatchNotFound
                | Self::MatchAmbiguous
                | Self::TitleMissing
                    if about_episode =>
                {
                    Self::SeriesUnresolved
                }
                code => code,
            };
        }
        if has(&["dispatch timed out"]) {
            return Self::TimedOut;
        }
        if has(&["lease expired"]) {
            return Self::Interrupted;
        }
        match kind {
            JobKind::FolderScan if has(&["permission denied"]) => {
                Self::FolderNotPermitted
            }
            JobKind::FolderScan
                if has(&["failed to stat", "failed to read directory"]) =>
            {
                Self::FolderUnreadable
            }
            JobKind::FolderScan if is_sidecar_error(&lower) => {
                Self::SidecarInvalid
            }
            JobKind::ImageFetch if has(&["404", "not found"]) => {
                Self::ArtworkNotFound
            }
            JobKind::ImageFetch => Self::ArtworkUnavailable,
            JobKind::TranscriptExtract => Self::TranscriptFailed,
            // All it does is to wait for its series.
            JobKind::EpisodeMatch if has(&["episode match"]) => {
                Self::SeriesUnresolved
            }
            _ if has(&["series mapping not ready"]) => Self::SeriesUnresolved,
            _ if has(&["title required without an explicit id"]) => {
                if about_episode {
                    Self::SeriesUnresolved
                } else {
                    Self::TitleMissing
                }
            }
            _ if has(&["api key"]) => Self::ProviderKeyRefused,
            _ if has(&["rate limit", "too many requests", "code 429"]) => {
                Self::ProviderRateLimited
            }
            // Only an ID that people gave can be one the provider never had.
            _ if has(&["explicit", "code 404", "could not be found"]) => {
                Self::ProviderIdNotFound
            }
            _ if is_sidecar_error(&lower) => Self::SidecarInvalid,
            _ if has(&["permission denied"]) => Self::FileNotPermitted,
            _ if has(&["zero-length"]) => Self::FileEmpty,
            _ if has(&["unavailable", "connection", "sending request"]) => {
                Self::ProviderUnavailable
            }
            _ if has(&[
                "tmdb",
                "tvdb",
                "catalog lookup",
                "failed to fetch",
            ]) =>
            {
                Self::ProviderFailed
            }
            _ => Self::InternalError,
        }
    }
}

/// Where Review lists the links in a folder. The folder itself can be in there
/// as well, because it waits for the title of a series.
pub fn links_in(folder: impl Display) -> String {
    format!("{folder}/")
}

/// The folder whose links are listed at a place, if that is about links.
pub fn folder_of_links(place: &str) -> Option<&str> {
    place.strip_suffix('/')
}

/// The readers of NFO, .plexmatch and hint files all name what they read.
fn is_sidecar_error(lower: &str) -> bool {
    [
        "nfo",
        "sidecar",
        ".plexmatch",
        ".ferrex-",
        "ignore file",
        "episode provider id",
        "imdb id",
        "local episode",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// How a file was at some time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileStamp {
    pub size: u64,
    /// In milliseconds since 1970.
    pub modified: i64,
}

impl From<&MediaFingerprint> for FileStamp {
    fn from(file: &MediaFingerprint) -> Self {
        Self {
            size: file.size,
            modified: file.mtime,
        }
    }
}

/// Something that nobody wants to hear of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IgnoredFile {
    /// How it was when somebody said so. That is not known of folders.
    pub stamp: Option<FileStamp>,
    /// It has a title, so it belongs into the library all the same.
    pub has_title: bool,
}

/// What nobody wants to hear of, by path.
pub type Ignored = HashMap<String, IgnoredFile>;

/// Where the scan jobs keep the problems they meet. A failed job needs nothing
/// from here: the queue records its problem together with its end.
#[async_trait]
pub trait MediaProblemLog: Send + Sync {
    /// Keep what a job found although it goes on. Everything it does not
    /// report again is solved once it has ended.
    async fn report(
        &self,
        lease: &JobLease,
        found: Vec<(String, ProblemCode)>,
    ) -> Result<()>;

    /// Paths directly in this folder that still have a problem.
    async fn open_in_folder(
        &self,
        library_id: LibraryId,
        folder: &str,
    ) -> Result<HashSet<String>>;

    /// What somebody ignored directly in this folder, and the folder itself.
    async fn ignored_in_folder(
        &self,
        library_id: LibraryId,
        folder: &str,
    ) -> Result<Ignored>;

    /// These files have changed since somebody ignored them, so they count
    /// again.
    async fn notice_again(
        &self,
        library_id: LibraryId,
        paths: Vec<String>,
    ) -> Result<()>;

    /// These paths are gone with everything below them, and their problems
    /// with them.
    async fn forget_paths(
        &self,
        library_id: LibraryId,
        paths: Vec<String>,
    ) -> Result<()>;
}

/// For tests that are not about problems.
#[derive(Debug, Default)]
pub struct NoopMediaProblemLog;

#[async_trait]
impl MediaProblemLog for NoopMediaProblemLog {
    async fn report(
        &self,
        _lease: &JobLease,
        _found: Vec<(String, ProblemCode)>,
    ) -> Result<()> {
        Ok(())
    }

    async fn open_in_folder(
        &self,
        _library_id: LibraryId,
        _folder: &str,
    ) -> Result<HashSet<String>> {
        Ok(HashSet::new())
    }

    async fn ignored_in_folder(
        &self,
        _library_id: LibraryId,
        _folder: &str,
    ) -> Result<Ignored> {
        Ok(Ignored::new())
    }

    async fn notice_again(
        &self,
        _library_id: LibraryId,
        _paths: Vec<String>,
    ) -> Result<()> {
        Ok(())
    }

    async fn forget_paths(
        &self,
        _library_id: LibraryId,
        _paths: Vec<String>,
    ) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::media::providers::ProviderError;
    use ferrex_model::{MediaFile, MediaID, VideoMediaType};

    #[test]
    fn every_code_stands_for_one_reason_and_tells_people_something() {
        let mut codes = HashSet::new();
        for code in ProblemCode::ALL {
            assert!(codes.insert(code.as_str()), "{code:?} is not unique");
            assert_eq!(ProblemCode::parse(code.as_str()), Some(code));
            assert!(code.message().ends_with('.'), "{code:?}");
            let brief = code.brief();
            assert!(!brief.ends_with('.') && brief.len() < 50, "{code:?}");
        }
    }

    #[test]
    fn a_failed_job_is_told_apart_by_what_its_error_says() {
        use JobKind::*;
        use ProblemCode as Code;
        // Taken from the provider itself, so that new words there show up.
        let provider =
            |error: ProviderError| format!("TMDB search failed: {error}");
        let unavailable = ProviderError::ApiError(
            "TMDB temporarily unavailable (HTTP 503)".into(),
        );
        let unknown_id = ProviderError::ApiError(
            "internal server error with code 404: not there".into(),
        );
        let unusable = ProviderError::ParseError("missing field".into());
        // The same goes for what refuses an empty file.
        let nothing = tempfile::NamedTempFile::new().unwrap();
        let film = MediaID::new(VideoMediaType::Movie);
        let refused =
            MediaFile::new(film, nothing.path().into(), LibraryId::new());
        let cases = [
            (MetadataEnrich, false, "media_match_not_found".into(), Code::MatchNotFound),
            (SeriesResolve, false, "media_match_ambiguous".into(), Code::MatchAmbiguous),
            // An episode only looks for its series in this way.
            (MetadataEnrich, true, "media_match_ambiguous".into(), Code::SeriesUnresolved),
            (
                MetadataEnrich,
                true,
                "temporarily unavailable: series mapping not ready".into(),
                Code::SeriesUnresolved,
            ),
            (
                EpisodeMatch,
                true,
                "episode match missing resolved series id".into(),
                Code::SeriesUnresolved,
            ),
            (MetadataEnrich, true, "season_not_found:4".into(), Code::SeasonNotFound),
            (MetadataEnrich, true, "episode_not_found:1399:1:99".into(), Code::EpisodeNotFound),
            (MetadataEnrich, false, provider(ProviderError::InvalidApiKey), Code::ProviderKeyRefused),
            // The order of the episodes comes from TMDB as well.
            (
                MetadataEnrich,
                true,
                format!("episode catalog lookup failed: {}", ProviderError::InvalidApiKey),
                Code::ProviderKeyRefused,
            ),
            (MetadataEnrich, false, provider(ProviderError::RateLimited), Code::ProviderRateLimited),
            (MetadataEnrich, false, provider(unavailable), Code::ProviderUnavailable),
            (MetadataEnrich, false, provider(unknown_id), Code::ProviderIdNotFound),
            (MetadataEnrich, false, provider(unusable), Code::ProviderFailed),
            (
                MetadataEnrich,
                false,
                "explicit provider ID has no matching TMDB item".into(),
                Code::ProviderIdNotFound,
            ),
            (
                SeriesResolve,
                false,
                "series title required without an explicit ID".into(),
                Code::TitleMissing,
            ),
            (MetadataEnrich, false, "invalid local NFO XML".into(), Code::SidecarInvalid),
            (SeriesResolve, false, "invalid .plexmatch year".into(), Code::SidecarInvalid),
            (
                MetadataEnrich,
                false,
                "Permission denied (os error 13)".into(),
                Code::FileNotPermitted,
            ),
            (MetadataEnrich, false, refused.unwrap_err().to_string(), Code::FileEmpty),
            (
                FolderScan,
                false,
                "Failed to read directory /films: Stale file handle (os error 116)".into(),
                Code::FolderUnreadable,
            ),
            (
                FolderScan,
                false,
                "Failed to stat directory /films: Permission denied (os error 13)".into(),
                Code::FolderNotPermitted,
            ),
            (ImageFetch, false, "HTTP 404 Not Found (image)".into(), Code::ArtworkNotFound),
            (ImageFetch, false, "No space left on device".into(), Code::ArtworkUnavailable),
            (MediaAnalyze, false, "job dispatch timed out after 60000 ms".into(), Code::TimedOut),
            (IndexUpsert, false, "lease expired".into(), Code::Interrupted),
            (IndexUpsert, false, "duplicate key value".into(), Code::InternalError),
        ];
        for (kind, about_episode, error, expected) in cases {
            let error: String = error;
            assert_eq!(
                ProblemCode::of_failed_job(kind, about_episode, Some(&error)),
                expected,
                "{error}"
            );
        }
        assert_eq!(
            ProblemCode::of_failed_job(IndexUpsert, false, None),
            Code::InternalError
        );
    }
}
