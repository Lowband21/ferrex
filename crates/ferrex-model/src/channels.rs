//! Identity retained from an acknowledged channel command through engine delivery.
use crate::MediaID;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ChannelPlaybackTicket<M = MediaID> {
    pub directive_id: Uuid,
    pub channel_id: Uuid,
    pub session_id: Uuid,
    pub occurrence_id: Uuid,
    pub server_generation: u64,
    pub lease_epoch: Option<u64>,
    pub media_id: M,
    pub resume_position_ms: u64,
}

/// Confirmed engine observations only; a requested seek offset is not an observation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ChannelPlaybackObservation<M = MediaID> {
    pub ticket: ChannelPlaybackTicket<M>,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

/// Server-resolved provider identity, shared across libraries and concrete copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum CanonicalProvider {
    Tmdb,
    /// Library-local title, never a remote metadata provider ID.
    Local,
}

impl CanonicalProvider {
    /// Stable name used in viewing and channel keys.
    pub fn code(self) -> &'static str {
        match self {
            Self::Tmdb => "tmdb",
            Self::Local => "local",
        }
    }

    /// Prefer the provider relationship. A missing relationship requires
    /// an explicitly allocated local identity, never a sentinel number.
    pub fn resolve(
        provider: Option<i64>,
        local: Option<i64>,
    ) -> Option<(Self, u64)> {
        match (provider, local) {
            (Some(id), _) if id > 0 => Some((Self::Tmdb, id as u64)),
            (None, Some(id)) if id > 0 => Some((Self::Local, id as u64)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CanonicalSeriesKey {
    pub provider: CanonicalProvider,
    pub series_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum CanonicalMediaKey {
    Movie {
        provider: CanonicalProvider,
        movie_id: u64,
    },
    Episode {
        provider: CanonicalProvider,
        series_id: u64,
        season_number: u16,
        episode_number: u16,
    },
}
impl CanonicalSeriesKey {
    pub fn storage_key(self) -> String {
        format!("v1:{}:series:{}", self.provider.code(), self.series_id)
    }
    pub fn is_valid(self) -> bool {
        self.series_id > 0 && self.series_id <= i64::MAX as u64
    }
}
impl CanonicalMediaKey {
    pub fn storage_key(self) -> String {
        match self {
            Self::Movie { provider, movie_id } => {
                format!("v1:{}:movie:{movie_id}", provider.code())
            }
            Self::Episode {
                series_id,
                season_number,
                episode_number,
                provider,
            } => format!(
                "v1:{}:episode:{series_id}:{season_number}:{episode_number}",
                provider.code()
            ),
        }
    }
    pub fn series_key(self) -> Option<CanonicalSeriesKey> {
        match self {
            Self::Movie { .. } => None,
            Self::Episode {
                provider,
                series_id,
                ..
            } => Some(CanonicalSeriesKey {
                provider,
                series_id,
            }),
        }
    }
    pub fn cursor_key(self) -> String {
        self.series_key()
            .map_or_else(|| self.storage_key(), |s| s.storage_key())
    }
    pub fn is_valid(self) -> bool {
        let id = match self {
            Self::Movie { movie_id, .. } => movie_id,
            Self::Episode { series_id, .. } => series_id,
        };
        id > 0 && id <= i64::MAX as u64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ChannelProgressPolicy {
    Ordinary,
    Independent,
}

/// Required for every personal ticket; never accepted as authority by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ChannelViewingBinding {
    pub version: u16,
    pub turn_id: Uuid,
    pub source_id: Uuid,
    pub viewing_id: Uuid,
    pub canonical_media_key: CanonicalMediaKey,
    pub progress_policy: ChannelProgressPolicy,
    pub cursor_id: Option<Uuid>,
    pub cursor_cycle: Option<u64>,
}

/// Version-2 ticket keeps the finite ticket unchanged and requires its policy binding.
/// With serde this is the existing ticket object plus `viewing_binding`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PersonalChannelPlaybackTicket {
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub ticket: ChannelPlaybackTicket,
    pub viewing_binding: ChannelViewingBinding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PersonalChannelPlaybackObservation {
    pub ticket: PersonalChannelPlaybackTicket,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}
