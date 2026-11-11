//! Player media repository and disk cache primitives.
//!
//! This crate contains the dependency-light media repository extracted from the
//! desktop player monolith. It is safe for player state/domain code to depend on
//! these types directly; UI/image-handle caches remain in `ferrex-player`.

/// Typed read/write accessors for shared repository handles.
pub mod accessor;
/// In-memory media repository indexes and lookup helpers.
pub mod media_repo;
/// Disk cache integration for serialized repository snapshots.
pub mod media_repo_disk_cache;
/// Movie-batch cache/index structures.
pub mod movie_batches;
/// Series-bundle cache/index structures.
pub mod series_bundles;
/// LRU-style yoke cache for archived model payloads.
pub mod yoke_cache;

pub use accessor::*;
pub use ferrex_player_foundation::repository::{
    RepositoryError, RepositoryResult,
};
pub use media_repo::*;
pub use media_repo_disk_cache::*;
pub use movie_batches::*;
pub use series_bundles::*;
pub use yoke_cache::*;

/// A content-access snapshot with the grant its verification gave it (D6).
pub type ContentAccessReceipt = ferrex_presentation::access_lease::AccessReceipt<
    ferrex_core::domain::content_access::ContentAccessSnapshot,
>;

/// A test receipt: a lease for the rest of the snapshot's interval while the
/// wall clock is inside it, otherwise one that has lapsed.
#[cfg(test)]
pub(crate) fn receipt(
    snapshot: &ferrex_core::domain::content_access::ContentAccessSnapshot,
) -> ContentAccessReceipt {
    use ferrex_model::chrono::Utc;
    let now = host_now().mono_us;
    let left = (snapshot.expires_at - Utc::now()).num_microseconds();
    let deadline = match left {
        Some(left) if snapshot.is_current_at(Utc::now()) => now + left as u64,
        _ => now,
    };
    ferrex_presentation::access_lease::AccessReceipt::new(
        snapshot.clone(),
        ferrex_presentation::access_lease::AccessGrant::Lease {
            received_mono_us: now,
            deadline_mono_us: deadline,
        },
    )
}

/// Host time for grant checks: the suspend-inclusive clock and the wall.
pub(crate) fn host_now() -> ferrex_presentation::Now {
    use ferrex_player_foundation::host_clock;
    ferrex_presentation::Now {
        mono_us: host_clock::suspend_inclusive_us(),
        unix_ms: host_clock::unix_ms(),
    }
}

use std::sync::Arc;

use ferrex_core::player_prelude::{
    ArchivedEpisodeReference, ArchivedLibrary, ArchivedMedia,
    ArchivedMovieReference, ArchivedSeasonReference, ArchivedSeries, Media,
    MediaOps, MovieReference, Series,
};
use rkyv::util::AlignedVec;
use yoke::Yoke;

/// Borrow the underlying media reference from either owned or yoke-backed values.
pub trait MaybeYoked {
    /// Reference type returned by the wrapper.
    type InnerRef: MediaOps;

    /// Borrow the underlying media reference.
    fn get(&self) -> &Self::InnerRef;
}

impl MaybeYoked for MediaYoke {
    type InnerRef = ArchivedMedia;

    fn get(&self) -> &Self::InnerRef {
        self.get()
    }
}

impl MaybeYoked for Media {
    type InnerRef = Media;

    fn get(&self) -> &Self::InnerRef {
        self
    }
}

/// Archived library snapshot tied to its backing byte buffer.
pub type LibraryYoke = Yoke<&'static ArchivedLibrary, Arc<AlignedVec>>;
/// Archived media snapshot tied to its backing byte buffer.
pub type MediaYoke = Yoke<&'static ArchivedMedia, Arc<AlignedVec>>;

/// Archived movie-reference vector tied to its backing byte buffer.
pub type MovieVecYoke =
    Yoke<&'static Vec<ArchivedMovieReference>, Arc<AlignedVec>>;

/// Shared archived movie reference.
pub type ArcMovieYoke =
    Arc<Yoke<&'static ArchivedMovieReference, Arc<AlignedVec>>>;
/// Archived movie reference tied to its backing byte buffer.
pub type MovieYoke = Yoke<&'static ArchivedMovieReference, Arc<AlignedVec>>;

/// Shared archived series reference.
pub type ArcSeriesYoke = Arc<Yoke<&'static ArchivedSeries, Arc<AlignedVec>>>;
/// Archived series reference tied to its backing byte buffer.
pub type SeriesYoke = Yoke<&'static ArchivedSeries, Arc<AlignedVec>>;

/// Archived season reference tied to its backing byte buffer.
pub type SeasonYoke = Yoke<&'static ArchivedSeasonReference, Arc<AlignedVec>>;
/// Archived episode reference tied to its backing byte buffer.
pub type EpisodeYoke = Yoke<&'static ArchivedEpisodeReference, Arc<AlignedVec>>;

impl MaybeYoked for MovieYoke {
    type InnerRef = ArchivedMovieReference;

    fn get(&self) -> &Self::InnerRef {
        self.get()
    }
}

impl MaybeYoked for ArcMovieYoke {
    type InnerRef = ArchivedMovieReference;

    fn get(&self) -> &Self::InnerRef {
        self.as_ref().get()
    }
}

impl MaybeYoked for MovieReference {
    type InnerRef = MovieReference;

    fn get(&self) -> &Self::InnerRef {
        self
    }
}

impl MaybeYoked for SeriesYoke {
    type InnerRef = ArchivedSeries;

    fn get(&self) -> &Self::InnerRef {
        self.get()
    }
}

impl MaybeYoked for ArcSeriesYoke {
    type InnerRef = ArchivedSeries;

    fn get(&self) -> &Self::InnerRef {
        self.as_ref().get()
    }
}

impl MaybeYoked for Series {
    type InnerRef = Series;

    fn get(&self) -> &Self::InnerRef {
        self
    }
}
