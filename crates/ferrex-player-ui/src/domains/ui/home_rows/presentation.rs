//! Presentation/action identity stays available when art or summaries are absent.
use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use crate::infra::shader_widgets::poster::PosterInstanceKey;
use ferrex_core::api::types::home::{
    HomeResponse, HomeRowKind, HomeRowSource, HomeRowState,
};
use ferrex_core::api::types::{
    catalog_indices::CatalogIndexEntry,
    discovery::{DiscoveryPlaybackHint, DiscoveryWatchSummary},
};
use ferrex_model::{LibraryId, MediaID, SeriesID};
use std::sync::Arc;
use uuid::Uuid;

/// Immutable current-authority source projection, never the saved configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChannelSelection {
    pub snapshot: super::runtime::layout::SnapshotKey,
    pub epoch: Uuid,
    pub row_key: String,
    pub ids: Vec<Uuid>,
    pub state: HomeRowState,
    pub hidden: bool,
    pub pinned: bool,
    pub position: u32,
}
impl ChannelSelection {
    pub fn from_wire(
        snapshot: super::runtime::layout::SnapshotKey,
        wire: &HomeResponse,
    ) -> Option<Arc<Self>> {
        if wire.schema_version != 2 {
            return None;
        }
        let row = wire.rows.iter().find(|row| {
            row.kind == HomeRowKind::Channels && row.row_key == "channels"
        })?;
        let Some(HomeRowSource::Channels {
            version: 1,
            channel_ids,
        }) = &row.source
        else {
            return None;
        };
        Some(Arc::new(Self {
            snapshot,
            epoch: Uuid::new_v4(),
            row_key: row.row_key.clone(),
            ids: channel_ids.clone(),
            state: row.state,
            hidden: row.hidden,
            pinned: row.pinned,
            position: row.position,
        }))
    }
}

/// Borrowed canonical row. IDs are the complete authorized order, not saved IDs.
#[derive(Debug, Clone, Copy)]
pub struct ConfiguredChannels<'a> {
    pub(super) selection: &'a ChannelSelection,
}
impl ConfiguredChannels<'_> {
    pub fn ids(&self) -> &[Uuid] {
        &self.selection.ids
    }
    pub fn row_key(&self) -> &str {
        &self.selection.row_key
    }
    pub fn state(&self) -> HomeRowState {
        self.selection.state
    }
    pub fn hidden(&self) -> bool {
        self.selection.hidden
    }
    pub fn pinned(&self) -> bool {
        self.selection.pinned
    }
    pub fn position(&self) -> u32 {
        self.selection.position
    }
    pub fn scrollable_id(&self) -> iced::widget::Id {
        channel_scrollable_id(&self.selection.row_key)
    }
}
pub(super) fn channel_scrollable_id(row: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!("home-channel-row:{row}"))
}

/// Constructed only from a captured source-aware Home projection and current
/// directory kind resolution. Ordinal is presentation, never domain identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSlot {
    pub(super) selection: Arc<ChannelSelection>,
    pub(super) ordinal: usize,
    pub(super) key: Option<ChannelKey>,
    pub(super) kind_epoch: Uuid,
}
impl ChannelSlot {
    pub fn channel_id(&self) -> Uuid {
        self.selection.ids[self.ordinal]
    }
    pub fn row_key(&self) -> &str {
        &self.selection.row_key
    }
    pub fn ordinal(&self) -> usize {
        self.ordinal
    }
    pub fn key(&self) -> Option<ChannelKey> {
        self.key
    }
    pub fn widget_id(&self) -> iced::widget::Id {
        iced::widget::Id::from(format!(
            "home-channel-slot:{}:{}",
            self.row_key(),
            self.channel_id()
        ))
    }
    pub fn action_id(&self, action: ChannelAction) -> Option<iced::widget::Id> {
        let key = self.key?;
        Some(iced::widget::Id::from(format!(
            "home-channel-action:{}:{:?}:{}:{action:?}",
            self.row_key(),
            key.kind,
            key.channel_id
        )))
    }
}

/// Existing Home focus presentation, qualified by its actual source slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelFocus {
    pub(super) slot: ChannelSlot,
    pub action: ChannelAction,
}
impl ChannelFocus {
    pub fn slot(&self) -> &ChannelSlot {
        &self.slot
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelViewport {
    pub(super) row_key: String,
    pub(super) epoch: Uuid,
    pub scrollable_id: iced::widget::Id,
    pub x: f32,
    pub y: f32,
    pub(super) mode: crate::state::InterfaceMode,
    pub(super) scale: f32,
}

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
