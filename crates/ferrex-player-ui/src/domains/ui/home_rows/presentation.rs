//! Presentation/action identity stays available when art or summaries are absent.
use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use crate::infra::shader_widgets::poster::PosterInstanceKey;
use ferrex_core::api::types::{
    catalog_indices::CatalogIndexEntry,
    discovery::{DiscoveryPlaybackHint, DiscoveryWatchSummary},
};
use ferrex_model::{LibraryId, MediaID, SeriesID};
use uuid::Uuid;

/// A channel is not a catalogue/media-window member, even when its artwork
/// depicts the currently committed media item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelKind {
    Finite,
    Personal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelKey {
    pub channel_id: Uuid,
    pub kind: ChannelKind,
}
impl ChannelKey {
    pub fn from_summary(
        card: &ferrex_player_api::channels::HomeChannelSummaryV1,
    ) -> Self {
        use ferrex_player_api::channels::ChannelSummaryKindV1;
        Self {
            channel_id: card.channel_id,
            kind: match card.kind {
                ChannelSummaryKindV1::Finite => ChannelKind::Finite,
                ChannelSummaryKindV1::Personal => ChannelKind::Personal,
            },
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelAction {
    Open,
    PlayOrResume,
}

/// Current acknowledged card data. Future preview never replaces a committed
/// item and an empty programme remains an addressable channel.
#[derive(Debug, Clone, Copy)]
pub struct ChannelCard<'a> {
    pub key: ChannelKey,
    pub title: &'a str,
    pub current: Option<&'a ferrex_player_api::channels::ChannelSummaryItemV1>,
    pub next: Option<&'a ferrex_player_api::channels::ChannelSummaryItemV1>,
    pub future_empty: bool,
    pub source_count: u16,
    pub preview_stale: bool,
    pub server_state: ferrex_player_api::channels::ChannelSummaryServerStateV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackTarget {
    pub identity: CatalogIndexEntry,
    /// Explicit parent for a Series-card/Episode-target Continue action.
    pub parent_series_id: Option<SeriesID>,
    pub hint: DiscoveryPlaybackHint,
    pub position_seconds: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub card: CatalogIndexEntry,
    pub watch: Option<DiscoveryWatchSummary>,
    pub playback: Option<PlaybackTarget>,
}

impl Member {
    /// Validate disclosed identities before caching them. Complete reference
    /// admission must also check an Episode's actual parent against this card.
    pub fn is_permitted(&self, libraries: &[LibraryId]) -> bool {
        if !matches!(self.card.media_id, MediaID::Movie(_) | MediaID::Series(_))
            || self.card.media_id.as_uuid().is_nil()
            || !libraries.contains(&self.card.library_id)
        {
            return false;
        }
        if let Some(watch) = self.watch
            && (watch
                .progress
                .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
                || watch
                    .position_seconds
                    .is_some_and(|v| !v.is_finite() || v < 0.0)
                || watch
                    .duration_seconds
                    .is_some_and(|v| !v.is_finite() || v < 0.0))
        {
            return false;
        }
        let Some(target) = &self.playback else {
            return true;
        };
        if target.identity.library_id != self.card.library_id
            || !libraries.contains(&target.identity.library_id)
            || target.identity.media_id.as_uuid().is_nil()
            || target
                .position_seconds
                .is_some_and(|v| !v.is_finite() || v < 0.0)
            || (target.hint == DiscoveryPlaybackHint::Resume
                && target.position_seconds.is_none())
        {
            return false;
        }
        match (self.card.media_id, target.identity.media_id) {
            (MediaID::Movie(card), MediaID::Movie(action)) => {
                card == action
                    && target.parent_series_id.is_none()
                    && target.hint != DiscoveryPlaybackHint::NextEpisode
            }
            (MediaID::Series(card), MediaID::Episode(_)) => {
                target.parent_series_id == Some(card)
            }
            _ => false,
        }
    }

    /// Retain typed identity in the existing instance-key facility. A Movie and
    /// Series with the same UUID in Continue must not share flip/action state.
    pub fn poster_key(
        &self,
        visit: Uuid,
        row: CarouselKey,
        query: &str,
    ) -> PosterInstanceKey {
        let kind = match self.card.media_id {
            MediaID::Movie(_) => "movie",
            MediaID::Series(_) => "series",
            MediaID::Season(_) => "season",
            MediaID::Episode(_) => "episode",
        };
        PosterInstanceKey::new(*self.card.media_id.as_uuid(), Some(row))
            .with_item_identity(Some(format!(
                "home:{visit}:{query}:{kind}:{}:{}",
                self.card.media_id.as_uuid(),
                self.card.library_id.to_uuid()
            )))
    }
}

/// Preserve the native Series caption rules. Title truncation and shader text
/// geometry remain owned by the existing poster renderer.
pub fn series_caption(available: Option<u16>, total: Option<u16>) -> String {
    match (available, total) {
        (Some(available), Some(total)) => {
            format!("{available} of {total} seasons")
        }
        (_, total) => format!("{} seasons", total.unwrap_or(0)),
    }
}
