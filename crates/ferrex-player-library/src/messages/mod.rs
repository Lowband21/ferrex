//! Library domain messages and realtime subscription payloads.
//!
//! Message types here describe library loading, running scans, media event, and
//! subscription updates independently of a concrete UI shell.

/// Media event subscription messages.
pub mod media_events_subscription;
/// Scan progress subscription messages.
pub mod scan_subscription;
/// Subscription factories and stream wiring helpers.
pub mod subscriptions;

use crate::types::LibrariesBootstrapPayload;
use ferrex_core::player_prelude::Library as CoreLibrary;
use ferrex_core::player_prelude::{
    LibraryId, LibraryMediaResponse, MediaFile, MovieBatchId,
    ScanProgressEvent, ScanSnapshotDto, SeriesID,
};
use ferrex_player_api::api_types::{Library as ApiLibrary, Media, MediaID};
use uuid::Uuid;

/// What the server says about the scans that are running.
#[derive(Debug, Clone)]
pub enum ScanMonitorOutcome {
    Ready(Vec<ScanSnapshotDto>),
    Denied,
    Failed(String),
}

#[derive(Clone)]
pub enum LibraryMessage {
    // Loading
    LibrariesListLoaded(Result<Vec<CoreLibrary>, String>),
    LibrariesLoaded(Result<LibrariesBootstrapPayload, String>),
    LoadLibraries,
    SelectLibrary(Option<LibraryId>),
    LibrarySelected(Uuid, Result<Vec<MediaFile>, String>),

    // Scanning
    ScanProgressFrame(ScanProgressEvent),
    FetchActiveScans,
    ActiveScansUpdated(Vec<ScanSnapshotDto>),
    ScanMonitorCompleted {
        request_id: Uuid,
        outcome: ScanMonitorOutcome,
    },
    #[cfg(feature = "demo")]
    FetchDemoStatus,
    #[cfg(feature = "demo")]
    DemoStatusLoaded(Result<ferrex_player_api::api_types::DemoStatus, String>),
    #[cfg(feature = "demo")]
    ApplyDemoSizing(ferrex_player_api::api_types::DemoResetRequest),
    #[cfg(feature = "demo")]
    DemoSizingApplied(Result<ferrex_player_api::api_types::DemoStatus, String>),

    // Media references
    LibraryMediasLoaded(Result<LibraryMediaResponse, String>),

    // Media events from server
    MediaDiscovered(Vec<Media>),
    MediaUpdated(Media),
    MediaDeleted(MediaID),

    // Movie reference batching
    FetchMovieBatch {
        library_id: LibraryId,
        batch_id: MovieBatchId,
    },
    MovieBatchLoaded {
        library_id: LibraryId,
        batch_id: MovieBatchId,
        result: Result<rkyv::util::AlignedVec, String>,
    },

    // Series bundles (series + seasons + episodes)
    FetchSeriesBundle {
        library_id: LibraryId,
        series_id: SeriesID,
    },
    SeriesBundleLoaded {
        library_id: LibraryId,
        series_id: SeriesID,
        result: Result<rkyv::util::AlignedVec, String>,
    },

    // No-operation message
    NoOp,
}

impl LibraryMessage {
    pub fn name(&self) -> &'static str {
        match self {
            // Loading
            Self::LibrariesListLoaded(_) => "Library::LibrariesListLoaded",
            Self::LibrariesLoaded(_) => "Library::LibrariesLoaded",
            Self::LoadLibraries => "Library::LoadLibraries",
            Self::SelectLibrary(_) => "Library::SelectLibrary",
            Self::LibrarySelected(_, _) => "Library::LibrarySelected",

            // Scanning
            Self::ScanProgressFrame(_) => "Library::ScanProgressFrame",
            Self::FetchActiveScans => "Library::FetchActiveScans",
            Self::ActiveScansUpdated(_) => "Library::ActiveScansUpdated",
            Self::ScanMonitorCompleted { .. } => {
                "Library::ScanMonitorCompleted"
            }
            #[cfg(feature = "demo")]
            Self::FetchDemoStatus => "Library::FetchDemoStatus",
            #[cfg(feature = "demo")]
            Self::DemoStatusLoaded(_) => "Library::DemoStatusLoaded",
            #[cfg(feature = "demo")]
            Self::ApplyDemoSizing(_) => "Library::ApplyDemoSizing",
            #[cfg(feature = "demo")]
            Self::DemoSizingApplied(_) => "Library::DemoSizingApplied",

            // Media references
            Self::LibraryMediasLoaded(_) => "Library::LibraryMediasLoaded",

            // Media events from server
            Self::MediaDiscovered(_) => "Library::MediaDiscovered",
            Self::MediaUpdated(_) => "Library::MediaUpdated",
            Self::MediaDeleted(_) => "Library::MediaDeleted",
            Self::FetchMovieBatch { .. } => "Library::FetchMovieReferenceBatch",
            Self::MovieBatchLoaded { .. } => {
                "Library::MovieReferenceBatchLoaded"
            }
            Self::FetchSeriesBundle { .. } => "Library::FetchSeriesBundle",
            Self::SeriesBundleLoaded { .. } => "Library::SeriesBundleLoaded",

            // No-op
            Self::NoOp => "Library::NoOp",
        }
    }
}

impl std::fmt::Debug for LibraryMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Loading
            Self::LibrariesListLoaded(result) => match result {
                Ok(libraries) => write!(
                    f,
                    "Library::LibrariesListLoaded(Ok: libraries={})",
                    libraries.len()
                ),
                Err(e) => {
                    write!(f, "Library::LibrariesListLoaded(Err: {})", e)
                }
            },
            Self::LibrariesLoaded(result) => match result {
                Ok(payload) => write!(
                    f,
                    "Library::LibrariesLoaded(Ok: libraries={} movie_batches={} series_bundles={})",
                    payload.libraries.len(),
                    payload.movie_batches.len(),
                    payload.series_bundles.len()
                ),
                Err(e) => write!(f, "Library::LibrariesLoaded(Err: {})", e),
            },
            Self::LoadLibraries => write!(f, "Library::LoadLibraries"),
            Self::SelectLibrary(id) => {
                write!(f, "Library::SelectLibrary({:?})", id)
            }
            Self::LibrarySelected(id, result) => match result {
                Ok(files) => write!(
                    f,
                    "Library::LibrarySelected({}, Ok: {} files)",
                    id,
                    files.len()
                ),
                Err(e) => {
                    write!(f, "Library::LibrarySelected({}, Err: {})", id, e)
                }
            },

            // Scanning
            Self::ScanProgressFrame(frame) => write!(
                f,
                "Library::ScanProgressFrame(lib={}, seq={})",
                frame.library_id, frame.sequence
            ),
            Self::FetchActiveScans => write!(f, "Library::FetchActiveScans"),
            Self::ActiveScansUpdated(scans) => {
                write!(f, "Library::ActiveScansUpdated({} scans)", scans.len())
            }
            Self::ScanMonitorCompleted { request_id, .. } => {
                write!(f, "Library::ScanMonitorCompleted({request_id})")
            }
            #[cfg(feature = "demo")]
            Self::FetchDemoStatus => write!(f, "Library::FetchDemoStatus"),
            #[cfg(feature = "demo")]
            Self::DemoStatusLoaded(result) => match result {
                Ok(status) => write!(
                    f,
                    "Library::DemoStatusLoaded(Ok: {} libraries)",
                    status.libraries.len()
                ),
                Err(err) => {
                    write!(f, "Library::DemoStatusLoaded(Err: {})", err)
                }
            },
            #[cfg(feature = "demo")]
            Self::ApplyDemoSizing(_) => write!(f, "Library::ApplyDemoSizing"),
            #[cfg(feature = "demo")]
            Self::DemoSizingApplied(result) => match result {
                Ok(status) => write!(
                    f,
                    "Library::DemoSizingApplied(Ok: {} libraries)",
                    status.libraries.len()
                ),
                Err(err) => {
                    write!(f, "Library::DemoSizingApplied(Err: {})", err)
                }
            },

            // Media references
            Self::LibraryMediasLoaded(result) => match result {
                Ok(response) => write!(
                    f,
                    "Library::LibraryMediasLoaded(Ok: {:?})",
                    response.library.name
                ),
                Err(e) => write!(f, "Library::LibraryMediasLoaded(Err: {})", e),
            },

            // Media events from server
            Self::MediaDiscovered(refs) => {
                write!(f, "Library::MediaDiscovered({} items)", refs.len())
            }
            Self::MediaUpdated(media) => match media {
                Media::Movie(m) => {
                    write!(
                        f,
                        "Library::MediaUpdated(Movie: {})",
                        m.title.as_str()
                    )
                }
                Media::Series(s) => {
                    write!(
                        f,
                        "Library::MediaUpdated(Series: {})",
                        s.title.as_str()
                    )
                }
                Media::Season(s) => {
                    write!(
                        f,
                        "Library::MediaUpdated(Season: {})",
                        s.id.as_str()
                    )
                }
                Media::Episode(e) => {
                    write!(
                        f,
                        "Library::MediaUpdated(Series ID: {}, Episode: S{:02}E{:02})",
                        e.series_id,
                        e.season_number.value(),
                        e.episode_number.value()
                    )
                }
            },
            Self::MediaDeleted(id) => {
                write!(f, "Library::MediaDeleted({})", id)
            }
            Self::FetchMovieBatch {
                library_id,
                batch_id,
            } => write!(
                f,
                "Library::FetchMovieReferenceBatch(library_id={}, batch_id={})",
                library_id, batch_id
            ),
            Self::MovieBatchLoaded {
                library_id,
                batch_id,
                result,
            } => match result {
                Ok(bytes) => write!(
                    f,
                    "Library::MovieReferenceBatchLoaded(library_id={}, batch_id={}, bytes={})",
                    library_id,
                    batch_id,
                    bytes.len()
                ),
                Err(err) => write!(
                    f,
                    "Library::MovieReferenceBatchLoaded(library_id={}, batch_id={}, err={})",
                    library_id, batch_id, err
                ),
            },
            Self::FetchSeriesBundle {
                library_id,
                series_id,
            } => write!(
                f,
                "Library::FetchSeriesBundle(library_id={}, series_id={})",
                library_id, series_id
            ),
            Self::SeriesBundleLoaded {
                library_id,
                series_id,
                result,
            } => match result {
                Ok(bytes) => write!(
                    f,
                    "Library::SeriesBundleLoaded(library_id={}, series_id={}, bytes={})",
                    library_id,
                    series_id,
                    bytes.len()
                ),
                Err(err) => write!(
                    f,
                    "Library::SeriesBundleLoaded(library_id={}, series_id={}, err={})",
                    library_id, series_id, err
                ),
            },

            // No-op
            Self::NoOp => write!(f, "Library::NoOp"),
        }
    }
}

/// Cross-domain events that library domain can emit
#[derive(Clone, Debug)]
pub enum LibraryEvent {
    LibraryCreated(ApiLibrary),
    LibraryUpdated(ApiLibrary),
    LibraryDeleted(Uuid),
    LibrarySelected(Uuid),
    ScanStarted(String),   // scan_id
    ScanCompleted(String), // scan_id
    MediaDiscovered(Vec<MediaFile>),
}
