//! Presentation/action identity stays available when art or summaries are absent.
use crate::domains::ui::views::library_surface::ViewMode;
use ferrex_core::api::types::home::{
    HomeChannelSlot, HomeResponse, HomeRowKind, HomeRowSource, HomeRowState,
};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

/// One choice for rendering, artwork demand and menu eligibility. Channel
/// slots have their own card even when they share the Continue row.
pub(super) fn desktop_media_mode(kind: HomeRowKind) -> ViewMode {
    if kind == HomeRowKind::ContinueWatching {
        ViewMode::Wide
    } else {
        ViewMode::Posters
    }
}

/// Immutable current-authority source projection, never the saved configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChannelSelection {
    pub snapshot: super::runtime::layout::SnapshotKey,
    pub epoch: Uuid,
    pub row_key: String,
    pub ids: Vec<Uuid>,
    /// Only the mixed Resume row has placements among other items.
    pub placements: Vec<usize>,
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
            placements: Vec::new(),
            state: row.state,
            hidden: row.hidden,
            pinned: row.pinned,
            position: row.position,
        }))
    }
}

/// One accepted Home read can place the same channel in independent rows.
/// The read/action cache is shared; row selection remains part of every slot.
#[derive(Debug, Clone)]
pub(super) struct ChannelProjection {
    pub epoch: Uuid,
    pub rows: Vec<Arc<ChannelSelection>>,
    pub slots: HashMap<Uuid, HomeChannelSlot>,
}
impl ChannelProjection {
    pub fn from_wire(
        snapshot: super::runtime::layout::SnapshotKey,
        wire: &HomeResponse,
        include_continue: bool,
    ) -> Option<Arc<Self>> {
        let mut rows = ChannelSelection::from_wire(snapshot.clone(), wire)
            .into_iter()
            .collect::<Vec<_>>();
        if include_continue
            && wire.schema_version == 2
            && !wire.continue_channel_ids.is_empty()
        {
            if let Some(row) = wire
                .rows
                .iter()
                .find(|row| row.kind == HomeRowKind::ContinueWatching)
            {
                rows.push(Arc::new(ChannelSelection {
                    snapshot,
                    epoch: Uuid::new_v4(),
                    row_key: row.row_key.clone(),
                    ids: wire.continue_channel_ids.clone(),
                    placements: wire
                        .channel_slots
                        .iter()
                        .filter_map(|slot| {
                            slot.continue_index.map(|i| i as usize)
                        })
                        .collect(),
                    state: HomeRowState::Ready,
                    hidden: row.hidden,
                    pinned: row.pinned,
                    position: row.position,
                }));
            }
        }
        (!rows.is_empty()).then(|| {
            Arc::new(Self {
                epoch: Uuid::new_v4(),
                rows,
                slots: wire
                    .channel_slots
                    .iter()
                    .map(|slot| (slot.channel_id, slot.clone()))
                    .collect(),
            })
        })
    }
    pub fn visible(&self) -> bool {
        self.rows.iter().any(|row| {
            !row.hidden
                && row.state == HomeRowState::Ready
                && !row.ids.is_empty()
        })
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
    /// Visual location. The underlying channel and media ordinals remain
    /// unchanged when cards of the other kind enter or leave this row.
    pub fn display_index(&self) -> usize {
        self.selection
            .placements
            .get(self.ordinal)
            .copied()
            .unwrap_or(self.ordinal)
    }
    pub fn scrollable_id(&self) -> iced::widget::Id {
        channel_scrollable_id(self.row_key())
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
    pub fn from_slot(slot: &HomeChannelSlot) -> Self {
        use ferrex_core::api::types::channels::HomeChannelKindV1;
        Self {
            channel_id: slot.channel_id,
            kind: match slot.kind {
                HomeChannelKindV1::Finite => ChannelKind::Finite,
                HomeChannelKindV1::Personal => ChannelKind::Personal,
            },
        }
    }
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
    pub has_position: bool,
    pub progress: Option<f32>,
    pub current: Option<&'a ferrex_player_api::channels::ChannelSummaryItemV1>,
    pub next: Option<&'a ferrex_player_api::channels::ChannelSummaryItemV1>,
    pub future_empty: bool,
    pub source_count: u16,
    pub preview_stale: bool,
    pub server_state: ferrex_player_api::channels::ChannelSummaryServerStateV1,
}

/// Bidirectional mapping for one row. Channels and media keep independent
/// source ordinals for playback, authorization and focus restoration.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RowOrder<'a> {
    positions: &'a [usize],
    channels: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowMember {
    Channel(usize),
    Media(usize),
}

impl<'a> RowOrder<'a> {
    pub(crate) fn from_slot(first: Option<&'a ChannelSlot>) -> Self {
        first.map_or(
            Self {
                positions: &[],
                channels: 0,
            },
            |slot| Self {
                positions: &slot.selection.placements,
                channels: slot.selection.ids.len(),
            },
        )
    }
    pub(crate) fn member(self, index: usize) -> RowMember {
        if self.positions.is_empty() {
            return if index < self.channels {
                RowMember::Channel(index)
            } else {
                RowMember::Media(index - self.channels)
            };
        }
        match self.positions.binary_search(&index) {
            Ok(ordinal) => RowMember::Channel(ordinal),
            Err(before) => RowMember::Media(index - before),
        }
    }
    pub(crate) fn media_index(self, ordinal: usize) -> usize {
        if self.positions.is_empty() {
            return ordinal + self.channels;
        }
        let mut index = ordinal;
        for &position in self.positions {
            if position > index {
                break;
            }
            index += 1;
        }
        index
    }
}

/// Existing Series caption shared with the ordinary poster composition.
pub fn series_caption(available: Option<u16>, total: Option<u16>) -> String {
    match (available, total) {
        (Some(available), Some(total)) => {
            format!("{available} of {total} seasons")
        }
        (_, total) => format!("{} seasons", total.unwrap_or(0)),
    }
}
