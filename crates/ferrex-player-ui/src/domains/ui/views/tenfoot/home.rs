//! Library-stage Home over the ordinary authorized row service. Logical row
//! positions are separate from the bounded member/image window currently held.
use super::components::{self, Poster, action, frame, label};
use crate::{
    common::{
        focus::SpatialDirection,
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        home_rows::{
            self, ChannelAction, ChannelKey, ChannelSlot,
            actions::{self, Action},
            channel_card,
            demand::{self, Demand, RowKey, RowViewport},
            presentation::Member,
            runtime::{self, RowSpec, layout as home_layout},
        },
        library_ui::LibraryUiMessage,
        menu::{MenuButton, PosterMenuMessage},
        messages::UiMessage,
        shell_ui::{Scope, UiShellMessage},
        tabs::{TabId, TabState},
        types::ViewState,
        views::{
            library_surface::{
                self, ItemKey, LibraryCard, MediaKey, SurfaceGeometry,
            },
            virtual_carousel::types::CarouselKey,
        },
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::{
    api::types::{
        discovery::DiscoveryItem,
        home::{HomeRow, HomeRowKind, HomeRowSource, HomeRowState},
    },
    player_prelude::Priority,
};
use iced::{
    Element, Length, Task,
    widget::{Space, column, container, operation::scroll_to, row, scrollable},
};
use std::{collections::HashMap, ops::Range};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TenFootRailId(pub RowKey);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LayoutFocusId {
    Channel {
        visit: Uuid,
        row_key: String,
        channel_id: Uuid,
        key: Option<ChannelKey>,
        action: ChannelAction,
    },
    Item {
        visit: Uuid,
        occurrence: home_layout::OccurrenceKey,
        menu: bool,
    },
    Row {
        visit: Uuid,
        snapshot: home_layout::SnapshotKey,
        row_key: String,
    },
    Retry {
        visit: Uuid,
    },
}

/// Presentation demand only. The shared runtime admits actual image requests.
#[derive(Debug, Clone)]
pub(crate) struct LayoutDemand {
    pub visit: Uuid,
    pub occurrence: home_layout::OccurrenceKey,
    pub geometry: SurfaceGeometry,
    pub wide: bool,
    pub priority: Priority,
}

struct LayoutHome<'a> {
    snapshot: &'a home_layout::Snapshot,
    visit: Uuid,
    rows: Vec<&'a HomeRow>,
    channels: Vec<ChannelSlot>,
}
impl<'a> LayoutHome<'a> {
    fn from_state(state: &'a State) -> Option<Self> {
        let snapshot = home_layout::snapshot(state)?;
        let configured = home_rows::configured_channels(state);
        Some(Self {
            snapshot,
            visit: home_layout::visit(state),
            rows: snapshot
                .wire()
                .rows
                .iter()
                .filter(|row| {
                    !row.hidden
                        && (row.kind != HomeRowKind::Channels
                            || configured.as_ref().is_some_and(|source| {
                                source.row_key() == row.row_key
                            }))
                })
                .collect(),
            channels: home_rows::configured_channel_slots(state),
        })
    }
    fn row(&self, key: &str) -> Option<&'a HomeRow> {
        self.rows.iter().copied().find(|row| row.row_key == key)
    }
    fn focus(&self, row: &HomeRow, index: usize, menu: bool) -> LayoutFocusId {
        if row.kind == HomeRowKind::Channels
            && row.state == HomeRowState::Ready
            && let Some(slot) = self
                .channels
                .iter()
                .filter(|slot| slot.row_key() == row.row_key)
                .nth(index.min(self.channels.len().saturating_sub(1)))
        {
            return self.channel_focus(
                slot,
                if menu {
                    ChannelAction::PlayOrResume
                } else {
                    ChannelAction::Open
                },
            );
        }
        if layout_row_has_items(row)
            && let Some((occurrence, _)) = self
                .snapshot
                .occurrences(row)
                .nth(index.min(row.items.len().saturating_sub(1)))
        {
            return LayoutFocusId::Item {
                visit: self.visit,
                occurrence,
                menu,
            };
        }
        LayoutFocusId::Row {
            visit: self.visit,
            snapshot: self.snapshot.key.clone(),
            row_key: row.row_key.clone(),
        }
    }
    fn exact_row(&self, focus: &LayoutFocusId) -> Option<&'a HomeRow> {
        match focus {
            LayoutFocusId::Channel { visit, row_key, .. }
                if *visit == self.visit =>
            {
                self.channel_slot(focus)?;
                self.row(row_key)
            }
            LayoutFocusId::Item {
                visit, occurrence, ..
            } if *visit == self.visit
                && occurrence.snapshot == self.snapshot.key =>
            {
                let row = self.row(&occurrence.row_key)?;
                (layout_row_has_items(row)
                    && row.items.get(occurrence.ordinal).is_some_and(|item| {
                        item.media_id == occurrence.media_id
                    }))
                .then_some(row)
            }
            LayoutFocusId::Row {
                visit,
                snapshot,
                row_key,
            } if *visit == self.visit && *snapshot == self.snapshot.key => {
                self.row(row_key)
            }
            _ => None,
        }
    }

    fn channel_focus(
        &self,
        slot: &ChannelSlot,
        action: ChannelAction,
    ) -> LayoutFocusId {
        LayoutFocusId::Channel {
            visit: self.visit,
            row_key: slot.row_key().to_owned(),
            channel_id: slot.channel_id(),
            key: slot.key(),
            action,
        }
    }

    fn channel_slot(&self, focus: &LayoutFocusId) -> Option<&ChannelSlot> {
        let LayoutFocusId::Channel {
            visit,
            row_key,
            channel_id,
            key,
            ..
        } = focus
        else {
            return None;
        };
        (*visit == self.visit).then_some(())?;
        self.channels.iter().find(|slot| {
            slot.row_key() == row_key
                && slot.channel_id() == *channel_id
                && slot.key() == *key
        })
    }
}

fn layout_row_has_items(row: &HomeRow) -> bool {
    row.state == HomeRowState::Ready && !row.items.is_empty()
}

fn layout_row_can_open(row: &HomeRow) -> bool {
    row.collection_id.is_some()
        && matches!(row.state, HomeRowState::Ready | HomeRowState::Empty)
}

fn channel_row_ids(row: &HomeRow) -> &[Uuid] {
    match &row.source {
        Some(HomeRowSource::Channels {
            version: 1,
            channel_ids,
        }) if row.kind == HomeRowKind::Channels => channel_ids,
        _ => &[],
    }
}

fn layout_row_has_targets(row: &HomeRow) -> bool {
    layout_row_has_items(row)
        || (row.state == HomeRowState::Ready
            && !channel_row_ids(row).is_empty())
}

fn layout_notice(state: &State) -> Option<(&'static str, bool)> {
    if !ContentTaskAuthority::capture(state).is_some_and(|authority| {
        authority.is_current(state) && authority.snapshot.is_some()
    }) {
        return Some(("Home access is unavailable.", false));
    }
    if runtime::controller(state).layout.error.is_some() {
        Some(("Home could not be loaded.", true))
    } else if home_layout::loading(state) {
        Some((
            if home_layout::snapshot(state).is_some() {
                "Refreshing Home rows…"
            } else {
                "Loading Home rows…"
            },
            false,
        ))
    } else if home_layout::snapshot(state).is_none() {
        Some(("Loading Home rows…", false))
    } else {
        None
    }
}

fn layout_row_height(row: &HomeRow, layout: Layout) -> f32 {
    64.0 * layout.scale
        + if row
            .reason
            .as_deref()
            .is_some_and(|reason| !reason.trim().is_empty())
        {
            30.0 * layout.scale
        } else {
            0.0
        }
        + if row.kind == HomeRowKind::Channels && layout_row_has_targets(row) {
            328.0 * layout.scale + 8.0 * layout.scale
        } else if layout_row_has_items(row) {
            layout
                .cards(row.kind == HomeRowKind::ContinueWatching)
                .card_height
                + 8.0 * layout.scale
        } else {
            104.0 * layout.scale
        }
}

fn layout_prefix_height(state: &State, layout: Layout) -> f32 {
    let banner = layout_notice(state)
        .map_or(0.0, |_| 64.0 * layout.scale + layout.section_gap);
    banner
        + LayoutHome::from_state(state).map_or(0.0, |data| {
            data.rows
                .iter()
                .map(|row| layout_row_height(row, layout) + layout.section_gap)
                .sum::<f32>()
        })
}

fn layout_remembered(
    home: &TenFootHomeState,
    visit: Uuid,
    row: &HomeRow,
) -> usize {
    if home.layout_visit == Some(visit) {
        if row.kind == HomeRowKind::Channels {
            return home
                .channel_remembered
                .get(&row.row_key)
                .and_then(|id| {
                    channel_row_ids(row)
                        .iter()
                        .position(|current| current == id)
                })
                .unwrap_or(0);
        }
        *home.layout_remembered.get(&row.row_key).unwrap_or(&0)
    } else {
        0
    }
}

fn layout_recovered_index(
    items: &[DiscoveryItem],
    media: Option<ferrex_core::player_prelude::MediaID>,
    ordinal: usize,
    remembered: usize,
) -> usize {
    media
        .and_then(|media| {
            items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.media_id == media)
                .min_by_key(|(index, _)| index.abs_diff(ordinal))
                .map(|(index, _)| index)
        })
        .unwrap_or(remembered)
        .min(items.len().saturating_sub(1))
}

fn layout_resolved_focus(
    state: &State,
    previous: Option<&LayoutFocusId>,
) -> Option<LayoutFocusId> {
    let visit = home_layout::visit(state);
    if matches!(previous, Some(LayoutFocusId::Retry { visit: old }) if *old == visit)
        && layout_notice(state).is_some_and(|(_, retry)| retry)
    {
        return Some(LayoutFocusId::Retry { visit });
    }
    let Some(data) = LayoutHome::from_state(state) else {
        return layout_notice(state)
            .is_some_and(|(_, retry)| retry)
            .then_some(LayoutFocusId::Retry { visit });
    };
    let home = &state.domains.ui.state.tenfoot_home;
    if let Some(previous) = previous {
        if let LayoutFocusId::Channel {
            visit: old,
            row_key,
            channel_id,
            key,
            action,
        } = previous
            && *old == visit
            && let Some(row) = data.row(row_key)
        {
            if let Some(slot) = data.channels.iter().find(|slot| {
                slot.row_key() == row_key
                    && slot.channel_id() == *channel_id
                    && (key.is_none() || slot.key() == *key)
            }) {
                let action = if *action == ChannelAction::PlayOrResume
                    && home_rows::channel_slot_action(state, slot, *action)
                        .is_none()
                {
                    ChannelAction::Open
                } else {
                    *action
                };
                return Some(data.channel_focus(slot, action));
            }
            // A removed/retyped channel recovers to its row, not its old ordinal.
            return Some(LayoutFocusId::Row {
                visit,
                snapshot: data.snapshot.key.clone(),
                row_key: row.row_key.clone(),
            });
        }
        if let Some(row) = data.exact_row(previous) {
            match previous {
                LayoutFocusId::Item {
                    occurrence,
                    menu: true,
                    ..
                } if layout_secondary(state, previous).is_none() => {
                    return Some(data.focus(row, occurrence.ordinal, false));
                }
                LayoutFocusId::Row { .. }
                    if layout_row_has_targets(row)
                        && row.kind != HomeRowKind::Channels
                        && !layout_row_can_open(row) =>
                {
                    return Some(data.focus(
                        row,
                        layout_remembered(home, visit, row),
                        false,
                    ));
                }
                _ => return Some(previous.clone()),
            }
        }
        let old = match previous {
            LayoutFocusId::Item {
                visit: old,
                occurrence,
                menu,
            } if *old == visit => Some((
                occurrence.row_key.as_str(),
                occurrence.ordinal,
                Some(occurrence.media_id),
                *menu,
            )),
            LayoutFocusId::Row {
                visit: old,
                row_key,
                ..
            } if *old == visit => Some((row_key.as_str(), 0, None, false)),
            _ => None,
        };
        if let Some((key, ordinal, media, menu)) = old
            && let Some(row) = data.row(key)
        {
            if matches!(previous, LayoutFocusId::Row { .. })
                && (layout_row_can_open(row) || !layout_row_has_targets(row))
            {
                return Some(LayoutFocusId::Row {
                    visit,
                    snapshot: data.snapshot.key.clone(),
                    row_key: row.row_key.clone(),
                });
            }
            let index = layout_recovered_index(
                &row.items,
                media,
                ordinal,
                layout_remembered(home, visit, row),
            );
            let candidate = data.focus(
                row,
                index,
                menu && media.is_some_and(|media| {
                    row.items
                        .get(index)
                        .is_some_and(|item| item.media_id == media)
                }),
            );
            return Some(
                if matches!(candidate, LayoutFocusId::Item { menu: true, .. })
                    && layout_secondary(state, &candidate).is_none()
                {
                    data.focus(row, index, false)
                } else {
                    candidate
                },
            );
        }
        if old.is_some() && !data.rows.is_empty() {
            let row =
                data.rows[home.layout_row_ordinal.min(data.rows.len() - 1)];
            return Some(data.focus(
                row,
                layout_remembered(home, visit, row),
                false,
            ));
        }
    }
    if layout_notice(state).is_some_and(|(_, retry)| retry) {
        return Some(LayoutFocusId::Retry { visit });
    }
    let row = *data.rows.first()?;
    Some(data.focus(row, layout_remembered(home, visit, row), false))
}

fn resolved_home_focus(
    state: &State,
    data: &HomeData,
) -> Option<TenFootFocusId> {
    let home = &state.domains.ui.state.tenfoot_home;
    if home.focus_id.is_none()
        && let Some(saved) = home_rows::channel_focus(state)
        && let Some(layout) = LayoutHome::from_state(state)
        && let Some(slot) = layout.channels.iter().find(|slot| {
            slot.row_key() == saved.slot().row_key()
                && slot.channel_id() == saved.slot().channel_id()
                && slot.key() == saved.slot().key()
        })
    {
        return Some(TenFootFocusId::Layout(
            layout.channel_focus(slot, saved.action),
        ));
    }
    if let Some(TenFootFocusId::Layout(focus)) = &home.focus_id {
        return layout_resolved_focus(state, Some(focus))
            .map(TenFootFocusId::Layout)
            .or_else(|| home.resolved_focus(data));
    }
    if let Some(focus) = &home.focus_id {
        if focus.row_card().is_some_and(|(row, _, _)| {
            row.carousel == CarouselKey::Custom("ContinueWatching")
        }) && let Some(layout) = LayoutHome::from_state(state)
            && let Some(row) = layout
                .rows
                .iter()
                .copied()
                .find(|row| row.kind == HomeRowKind::ContinueWatching)
        {
            let media = focus.row_card().and_then(|(_, card, _)| {
                if let TenFootCardId::Media(key) = card {
                    Some(key.media_id)
                } else {
                    None
                }
            });
            let index = media
                .and_then(|media| {
                    row.items.iter().position(|item| item.media_id == media)
                })
                .unwrap_or(0);
            return Some(TenFootFocusId::Layout(
                layout.focus(row, index, false),
            ));
        }
        if focus
            .row_card()
            .is_some_and(|(key, _, _)| data.rail(key).is_some())
            || matches!(focus, TenFootFocusId::Retry(_))
        {
            return home.resolved_focus(data);
        }
    }
    layout_resolved_focus(state, None)
        .map(TenFootFocusId::Layout)
        .or_else(|| home.resolved_focus(data))
}

fn move_home_focus(
    state: &State,
    legacy: &HomeData,
    direction: SpatialDirection,
) -> Option<TenFootFocusId> {
    let home = &state.domains.ui.state.tenfoot_home;
    let current = resolved_home_focus(state, legacy)?;
    let legacy_first = || {
        legacy
            .rails
            .iter()
            .find(|rail| rail.navigable())
            .map(|rail| {
                rail.entry_focus(
                    *home.remembered.get(&rail.spec.key).unwrap_or(&0),
                )
            })
    };
    if let TenFootFocusId::Layout(focus) = &current {
        let data = LayoutHome::from_state(state);
        if let LayoutFocusId::Retry { .. } = focus {
            return match direction {
                SpatialDirection::Up => None,
                SpatialDirection::Down => data
                    .as_ref()
                    .and_then(|data| {
                        data.rows.first().map(|row| {
                            TenFootFocusId::Layout(data.focus(
                                row,
                                layout_remembered(home, data.visit, row),
                                false,
                            ))
                        })
                    })
                    .or_else(legacy_first),
                _ => Some(current),
            };
        }
        let data = data?;
        let row = data.exact_row(focus)?;
        let row_index = data
            .rows
            .iter()
            .position(|candidate| candidate.row_key == row.row_key)?;
        if let LayoutFocusId::Channel { action, .. } = focus {
            let slot = data.channel_slot(focus)?;
            let index = slot.ordinal();
            match direction {
                SpatialDirection::Left | SpatialDirection::Right => {
                    let next = if direction == SpatialDirection::Left {
                        index.saturating_sub(1)
                    } else {
                        index.saturating_add(1)
                    };
                    let mut next_focus = data.focus(
                        row,
                        next,
                        *action == ChannelAction::PlayOrResume,
                    );
                    if let Some(next_slot) = data.channel_slot(&next_focus)
                        && *action == ChannelAction::PlayOrResume
                        && home_rows::channel_slot_action(
                            state, next_slot, *action,
                        )
                        .is_none()
                    {
                        next_focus =
                            data.channel_focus(next_slot, ChannelAction::Open);
                    }
                    return Some(TenFootFocusId::Layout(next_focus));
                }
                SpatialDirection::Down
                    if *action == ChannelAction::Open
                        && home_rows::channel_slot_action(
                            state,
                            slot,
                            ChannelAction::PlayOrResume,
                        )
                        .is_some() =>
                {
                    return Some(TenFootFocusId::Layout(
                        data.channel_focus(slot, ChannelAction::PlayOrResume),
                    ));
                }
                SpatialDirection::Up
                    if *action == ChannelAction::PlayOrResume =>
                {
                    return Some(TenFootFocusId::Layout(
                        data.channel_focus(slot, ChannelAction::Open),
                    ));
                }
                _ => {}
            }
        }
        if let LayoutFocusId::Item {
            occurrence, menu, ..
        } = focus
        {
            match direction {
                SpatialDirection::Left => {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        occurrence.ordinal.saturating_sub(1),
                        *menu,
                    )));
                }
                SpatialDirection::Right => {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        occurrence.ordinal.saturating_add(1),
                        *menu,
                    )));
                }
                SpatialDirection::Down
                    if !menu && layout_secondary(state, focus).is_some() =>
                {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        occurrence.ordinal,
                        true,
                    )));
                }
                SpatialDirection::Up if *menu => {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        occurrence.ordinal,
                        false,
                    )));
                }
                SpatialDirection::Up if layout_row_can_open(row) => {
                    return Some(TenFootFocusId::Layout(LayoutFocusId::Row {
                        visit: data.visit,
                        snapshot: data.snapshot.key.clone(),
                        row_key: row.row_key.clone(),
                    }));
                }
                _ => {}
            }
        }
        if matches!(focus, LayoutFocusId::Row { .. })
            && direction == SpatialDirection::Down
            && layout_row_has_targets(row)
        {
            return Some(TenFootFocusId::Layout(data.focus(
                row,
                layout_remembered(home, data.visit, row),
                false,
            )));
        }
        let next = match direction {
            SpatialDirection::Up if row_index > 0 => Some(row_index - 1),
            SpatialDirection::Down if row_index + 1 < data.rows.len() => {
                Some(row_index + 1)
            }
            SpatialDirection::Up => {
                return layout_notice(state)
                    .is_some_and(|(_, retry)| retry)
                    .then_some(TenFootFocusId::Layout(LayoutFocusId::Retry {
                        visit: data.visit,
                    }));
            }
            SpatialDirection::Down => return legacy_first(),
            _ => return Some(current),
        }?;
        let row = data.rows[next];
        return Some(TenFootFocusId::Layout(data.focus(
            row,
            layout_remembered(home, data.visit, row),
            false,
        )));
    }
    let mut presentation = home.clone();
    presentation.focus_id = Some(current);
    legacy.move_focus(&presentation, direction).or_else(|| {
        (direction == SpatialDirection::Up)
            .then(|| {
                LayoutHome::from_state(state).and_then(|data| {
                    data.rows.last().map(|row| {
                        TenFootFocusId::Layout(data.focus(
                            row,
                            layout_remembered(home, data.visit, row),
                            false,
                        ))
                    })
                })
            })
            .flatten()
            .or_else(|| {
                (direction == SpatialDirection::Up
                    && layout_notice(state).is_some_and(|(_, retry)| retry))
                .then_some(TenFootFocusId::Layout(LayoutFocusId::Retry {
                    visit: home_layout::visit(state),
                }))
            })
    })
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TenFootCardId {
    Media(MediaKey),
    /// Only an unhydrated position uses an index. An admitted member replaces it
    /// with its qualified typed identity without moving the selected position.
    Pending(usize),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TenFootFocusId {
    Layout(LayoutFocusId),
    RailCard {
        rail: TenFootRailId,
        card: TenFootCardId,
    },
    RailMenu {
        rail: TenFootRailId,
        card: TenFootCardId,
    },
    Retry(Option<RowKey>),
}
impl TenFootFocusId {
    fn row_card(&self) -> Option<(&RowKey, &TenFootCardId, bool)> {
        match self {
            Self::RailCard { rail, card } => Some((&rail.0, card, false)),
            Self::RailMenu { rail, card } => Some((&rail.0, card, true)),
            Self::Layout(_) | Self::Retry(_) => None,
        }
    }
    fn card(row: RowKey, card: TenFootCardId, menu: bool) -> Self {
        if menu {
            Self::RailMenu {
                rail: TenFootRailId(row),
                card,
            }
        } else {
            Self::RailCard {
                rail: TenFootRailId(row),
                card,
            }
        }
    }
}
#[derive(Debug, Clone)]
struct TenFootPosterMenuOrigin {
    focus: TenFootFocusId,
    index: usize,
}
#[derive(Debug, Clone)]
pub struct TenFootHomeState {
    pub focus_id: Option<TenFootFocusId>,
    pub scrollable_id: iced::widget::Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
    rail_windows: HashMap<RowKey, usize>,
    remembered: HashMap<RowKey, usize>,
    poster_menu_origin: Option<TenFootPosterMenuOrigin>,
    selected_menu_button: MenuButton,
    layout_visit: Option<Uuid>,
    layout_windows: HashMap<String, usize>,
    layout_remembered: HashMap<String, usize>,
    layout_row_ordinal: usize,
    channel_remembered: HashMap<String, Uuid>,
    channel_offsets: HashMap<String, f32>,
    /// One current-slot construction hint from the shared return owner. It
    /// grants neither semantic focus nor visible summary/artwork demand.
    channel_construction: Option<ChannelSlot>,
}
impl Default for TenFootHomeState {
    fn default() -> Self {
        Self {
            focus_id: None,
            scrollable_id: iced::widget::Id::unique(),
            scroll_y: 0.0,
            viewport_height: 0.0,
            rail_windows: HashMap::new(),
            remembered: HashMap::new(),
            poster_menu_origin: None,
            selected_menu_button: MenuButton::Play,
            layout_visit: None,
            layout_windows: HashMap::new(),
            layout_remembered: HashMap::new(),
            layout_row_ordinal: 0,
            channel_remembered: HashMap::new(),
            channel_offsets: HashMap::new(),
            channel_construction: None,
        }
    }
}
impl TenFootHomeState {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn clear_poster_menu_state(&mut self) {
        self.poster_menu_origin = None;
        self.selected_menu_button = MenuButton::Play;
    }
    pub fn reset_poster_menu_selection(&mut self) {
        self.selected_menu_button = MenuButton::Play;
    }
    fn move_poster_menu_selection(&mut self, direction: SpatialDirection) {
        self.selected_menu_button = match direction {
            SpatialDirection::Up => {
                self.selected_menu_button.previous_tenfoot_action()
            }
            SpatialDirection::Down => {
                self.selected_menu_button.next_tenfoot_action()
            }
            _ => self.selected_menu_button,
        };
    }
    pub fn rail_window_start(
        &self,
        rail: TenFootRailId,
        total: usize,
        visible: usize,
    ) -> usize {
        bounded_window_start(
            *self.rail_windows.get(&rail.0).unwrap_or(&0),
            None,
            total,
            visible,
        )
    }
    fn index(&self, rail: &HomeRail, card: &TenFootCardId) -> usize {
        let fallback = *self.remembered.get(&rail.spec.key).unwrap_or(&0);
        match card {
            TenFootCardId::Pending(index) => *index,
            TenFootCardId::Media(media) => rail
                .members
                .iter()
                .find_map(|(index, member)| {
                    (media.library_id == member.card.library_id
                        && media.media_id == member.card.media_id)
                        .then_some(*index)
                })
                .unwrap_or(fallback),
        }
        .min(rail.total.unwrap_or(1).saturating_sub(1))
    }
    fn resolved_focus(&self, data: &HomeData) -> Option<TenFootFocusId> {
        if let Some(focus) = &self.focus_id {
            if let Some((key, card, menu)) = focus.row_card() {
                if let Some(rail) = data.rail(key).filter(|r| r.navigable()) {
                    return Some(
                        if rail.retry && rail.total.is_none_or(|n| n == 0) {
                            rail.entry_focus(0)
                        } else {
                            rail.focus(self.index(rail, card), menu)
                        },
                    );
                }
                if let Some(rail) = data.rails.iter().find(|r| {
                    r.spec.key.carousel == key.carousel && r.navigable()
                }) {
                    return Some(
                        if rail.retry && rail.total.is_none_or(|n| n == 0) {
                            rail.entry_focus(0)
                        } else {
                            rail.focus(
                                *self.remembered.get(key).unwrap_or(&0),
                                menu,
                            )
                        },
                    );
                }
            } else if let TenFootFocusId::Retry(key) = focus {
                if key
                    .as_ref()
                    .is_some_and(|key| data.rail(key).is_some_and(|r| r.retry))
                {
                    return Some(focus.clone());
                }
            }
        }
        data.rails.iter().find(|r| r.navigable()).map(|r| {
            r.entry_focus(*self.remembered.get(&r.spec.key).unwrap_or(&0))
        })
    }
}
#[derive(Debug, Clone)]
pub enum TenFootHomeMessage {
    Move(SpatialDirection),
    ActivateFocused,
    Activate(TenFootFocusId),
    Focus(TenFootFocusId),
    OpenFocusedMenu,
    OpenMenu(TenFootFocusId),
    Play(TenFootFocusId),
    LayoutCommand(LayoutFocusId, Box<UiMessage>),
    ChannelCommand {
        slot: ChannelSlot,
        action: ChannelAction,
        command: Box<UiMessage>,
    },
    ChannelsScrolled {
        slot: ChannelSlot,
        viewport: scrollable::Viewport,
    },
    Search,
    Back,
    Scrolled(scrollable::Viewport),
}
impl From<TenFootHomeMessage> for UiMessage {
    fn from(message: TenFootHomeMessage) -> Self {
        UiMessage::TenFootHome(message)
    }
}
#[derive(Debug, Clone)]
struct HomeRail {
    spec: RowSpec,
    title: String,
    total: Option<usize>,
    members: Vec<(usize, Member)>,
    retry: bool,
}
impl HomeRail {
    fn navigable(&self) -> bool {
        self.retry || self.total != Some(0)
    }
    fn entry_focus(&self, index: usize) -> TenFootFocusId {
        if self.retry && self.total.is_none_or(|total| total == 0) {
            TenFootFocusId::Retry(Some(self.spec.key.clone()))
        } else {
            self.focus(index, false)
        }
    }
    fn member(&self, index: usize) -> Option<&Member> {
        self.members
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, m)| m)
    }
    fn focus(&self, index: usize, menu: bool) -> TenFootFocusId {
        let index = index.min(self.total.unwrap_or(1).saturating_sub(1));
        let card = self.member(index).map_or(
            TenFootCardId::Pending(index),
            |member| {
                TenFootCardId::Media(MediaKey {
                    library_id: member.card.library_id,
                    media_id: member.card.media_id,
                })
            },
        );
        TenFootFocusId::card(self.spec.key.clone(), card, menu)
    }
    fn wide(&self) -> bool {
        self.spec.key.carousel == CarouselKey::Custom("ContinueWatching")
    }
}
#[derive(Debug, Clone, Default)]
struct HomeData {
    rails: Vec<HomeRail>,
}
impl HomeData {
    fn from_state(state: &State) -> Self {
        if library_surface::card_summaries::home_support(state) != Some(true) {
            return Self::default();
        }
        let controller = runtime::controller(state);
        Self {
            rails: runtime::specs(state)
                .into_iter()
                .filter(|spec| {
                    spec.key.carousel != CarouselKey::Custom("ContinueWatching")
                })
                .map(|spec| {
                    let total = controller.rows.count(&spec.key).total();
                    let members = controller
                        .rows
                        .loaded(&spec.key)
                        .map(|loaded| {
                            loaded
                                .window
                                .range
                                .clone()
                                .filter_map(|index| {
                                    runtime::member(state, &spec.key, index)
                                        .cloned()
                                        .map(|member| (index, member))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let title = match &spec.key.carousel {
                        CarouselKey::LibraryMovies(id)
                        | CarouselKey::LibrarySeries(id) => state
                            .domains
                            .library
                            .state
                            .libraries
                            .iter()
                            .find(|library| library.id.0 == *id)
                            .map(|library| library.name.clone())
                            .unwrap_or_else(|| spec.title.into()),
                        _ => spec.title.into(),
                    };
                    HomeRail {
                        retry: controller.rows.retry_required(&spec.key),
                        spec,
                        title,
                        total,
                        members,
                    }
                })
                .collect(),
        }
    }
    fn rail(&self, key: &RowKey) -> Option<&HomeRail> {
        self.rails.iter().find(|r| r.spec.key == *key)
    }
    fn position<'a>(
        &'a self,
        home: &TenFootHomeState,
        focus: &TenFootFocusId,
    ) -> Option<(&'a HomeRail, usize, bool)> {
        let (key, card, menu) = focus.row_card()?;
        let rail = self.rail(key)?;
        Some((rail, home.index(rail, card), menu))
    }
    fn move_focus(
        &self,
        home: &TenFootHomeState,
        direction: SpatialDirection,
    ) -> Option<TenFootFocusId> {
        let current = home.resolved_focus(self)?;
        let Some((rail, index, menu)) = self.position(home, &current) else {
            if let TenFootFocusId::Retry(Some(key)) = &current {
                let index =
                    self.rails.iter().position(|rail| rail.spec.key == *key)?;
                let next = match direction {
                    SpatialDirection::Down
                        if self.rails[index].total.is_some_and(|n| n > 0) =>
                    {
                        let rail = &self.rails[index];
                        return Some(rail.focus(
                            *home.remembered.get(&rail.spec.key).unwrap_or(&0),
                            false,
                        ));
                    }
                    SpatialDirection::Up => self
                        .rails
                        .iter()
                        .take(index)
                        .rev()
                        .find(|rail| rail.navigable()),
                    SpatialDirection::Down => self
                        .rails
                        .iter()
                        .skip(index + 1)
                        .find(|rail| rail.navigable()),
                    _ => return Some(current),
                }?;
                return Some(next.entry_focus(
                    *home.remembered.get(&next.spec.key).unwrap_or(&0),
                ));
            }
            return self
                .rails
                .iter()
                .find(|r| r.navigable())
                .map(|r| r.entry_focus(0));
        };
        let row_index = self
            .rails
            .iter()
            .position(|r| r.spec.key == rail.spec.key)?;
        match direction {
            SpatialDirection::Left => {
                Some(rail.focus(index.saturating_sub(1), menu))
            }
            SpatialDirection::Right => {
                Some(rail.focus(index.saturating_add(1), menu))
            }
            SpatialDirection::Down if !menu && rail.member(index).is_some() => {
                Some(rail.focus(index, true))
            }
            SpatialDirection::Up if menu => Some(rail.focus(index, false)),
            SpatialDirection::Up if rail.retry => {
                Some(TenFootFocusId::Retry(Some(rail.spec.key.clone())))
            }
            SpatialDirection::Down => self
                .rails
                .iter()
                .skip(row_index + 1)
                .find(|r| r.navigable())
                .map(|r| {
                    r.entry_focus(
                        *home.remembered.get(&r.spec.key).unwrap_or(&index),
                    )
                }),
            SpatialDirection::Up => self
                .rails
                .iter()
                .take(row_index)
                .rev()
                .find(|r| r.navigable())
                .map(|r| {
                    r.entry_focus(
                        *home.remembered.get(&r.spec.key).unwrap_or(&index),
                    )
                }),
        }
    }
}
#[derive(Debug, Clone, Copy)]
struct Layout {
    scale: f32,
    inset: f32,
    gap: f32,
    section_gap: f32,
    header: f32,
    poster: SurfaceGeometry,
    wide: SurfaceGeometry,
    channel_columns: usize,
}
impl Layout {
    fn new(state: &State, width: f32) -> Self {
        let scale = state.domains.ui.state.size_provider.scale;
        let inset = (width * 0.035).clamp(24.0 * scale, 72.0 * scale);
        let gap = 20.0 * scale;
        let available = (width - 2.0 * inset).max(1.0);
        let geometry = |minimum: f32, wide: bool| {
            let columns = ((available + gap) / (minimum * scale + gap))
                .floor()
                .max(1.0) as usize;
            let card_width = ((available
                - gap * columns.saturating_sub(1) as f32)
                / columns as f32)
                .max(1.0);
            let card_height = if wide {
                (card_width * 0.41).clamp(130.0 * scale, 220.0 * scale)
                    + 220.0 * scale
            } else {
                components::portrait_card_height(card_width, scale)
            };
            SurfaceGeometry {
                columns,
                card_width,
                card_height,
                row_height: card_height + gap,
                gap,
            }
        };
        Self {
            scale,
            inset,
            gap,
            section_gap: 28.0 * scale,
            header: 48.0 * scale,
            poster: geometry(176.0, false),
            wide: geometry(440.0, true),
            channel_columns: ((available + gap) / (180.0 * scale + gap))
                .floor()
                .max(1.0) as usize,
        }
    }
    fn cards(&self, wide: bool) -> SurfaceGeometry {
        if wide { self.wide } else { self.poster }
    }
    fn height(&self, total: Option<usize>, wide: bool) -> f32 {
        self.header
            + if total.is_some_and(|n| n > 0) {
                self.cards(wide).card_height + 8.0 * self.scale
            } else {
                104.0 * self.scale
            }
    }
}
fn row_window(
    home: &TenFootHomeState,
    rail: &HomeRail,
    visible: usize,
) -> usize {
    let focused = home
        .focus_id
        .as_ref()
        .and_then(TenFootFocusId::row_card)
        .filter(|(key, _, _)| **key == rail.spec.key)
        .map(|(_, card, _)| home.index(rail, card));
    bounded_window_start(
        *home.rail_windows.get(&rail.spec.key).unwrap_or(&0),
        focused,
        rail.total.unwrap_or(0),
        visible,
    )
}

pub(crate) fn layout_poster_key(
    visit: Uuid,
    occurrence: &home_layout::OccurrenceKey,
) -> PosterInstanceKey {
    home_layout::poster_key(visit, occurrence)
}

pub(crate) fn layout_occurrence_for_poster(
    state: &State,
    poster: &PosterInstanceKey,
) -> Option<home_layout::OccurrenceKey> {
    if !is_tenfoot_home_route(state) {
        return None;
    }
    let data = LayoutHome::from_state(state)?;
    data.rows
        .iter()
        .copied()
        .filter(|row| layout_row_has_items(row))
        .flat_map(|row| data.snapshot.occurrences(row))
        .find_map(|(key, _)| {
            (layout_poster_key(data.visit, &key) == *poster).then_some(key)
        })
}

fn layout_window(
    state: &State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    visible: usize,
) -> usize {
    let home = &state.domains.ui.state.tenfoot_home;
    let old = if home.layout_visit == Some(data.visit) {
        *home.layout_windows.get(&row.row_key).unwrap_or(&0)
    } else {
        0
    };
    let focus = if let Some(TenFootFocusId::Layout(focus)) = &home.focus_id {
        layout_resolved_focus(state, Some(focus))
    } else {
        None
    };
    let focused = match focus {
        Some(LayoutFocusId::Item { occurrence, .. })
            if occurrence.row_key == row.row_key =>
        {
            Some(occurrence.ordinal)
        }
        _ => None,
    };
    bounded_window_start(old, focused, row.items.len(), visible)
}

fn layout_card_geometry(layout: Layout, wide: bool) -> SurfaceGeometry {
    let mut geometry = layout.cards(wide);
    geometry.card_width = (geometry.card_width - 8.0 * layout.scale).max(1.0);
    geometry.card_height = (geometry.card_height - 8.0 * layout.scale).max(1.0);
    geometry
}

pub(crate) fn layout_demands(state: &State) -> Vec<LayoutDemand> {
    if !is_tenfoot_home_route(state) {
        return Vec::new();
    }
    let Some(data) = LayoutHome::from_state(state) else {
        return Vec::new();
    };
    let layout = Layout::new(state, state.window_size.width);
    let vertical = vertical(state);
    let mut top = layout.section_gap
        + layout_notice(state)
            .map_or(0.0, |_| 64.0 * layout.scale + layout.section_gap);
    let mut demands = Vec::new();
    for row in &data.rows {
        let height = layout_row_height(row, layout);
        if layout_row_has_items(row)
            && top + height >= vertical.start - height
            && top <= vertical.end + height
        {
            let wide = row.kind == HomeRowKind::ContinueWatching;
            let visible = layout.cards(wide).columns;
            let start = layout_window(state, &data, row, visible);
            let end = start.saturating_add(visible).min(row.items.len());
            let visible_row =
                top + height >= vertical.start && top <= vertical.end;
            for (occurrence, _) in data
                .snapshot
                .occurrences(row)
                .skip(start.saturating_sub(1))
                .take(
                    end.saturating_add(1).min(row.items.len())
                        - start.saturating_sub(1),
                )
            {
                let priority = if visible_row
                    && (start..end).contains(&occurrence.ordinal)
                {
                    Priority::Visible
                } else {
                    Priority::Preload
                };
                demands.push(LayoutDemand {
                    visit: data.visit,
                    occurrence,
                    wide,
                    geometry: layout_card_geometry(layout, wide),
                    priority,
                });
            }
        }
        top += height + layout.section_gap;
    }
    demands
}

fn set_layout_focus(
    state: &mut State,
    focus: LayoutFocusId,
) -> Task<UiMessage> {
    let layout = Layout::new(state, state.window_size.width);
    let remember_item = matches!(
        focus,
        LayoutFocusId::Item { .. } | LayoutFocusId::Channel { .. }
    );
    let channel = match &focus {
        LayoutFocusId::Channel {
            row_key,
            channel_id,
            ..
        } => Some((row_key.clone(), *channel_id)),
        _ => None,
    };
    let channel_scrollable = home_rows::configured_channels(state)
        .map(|source| source.scrollable_id());
    let visit = home_layout::visit(state);
    let position = match &focus {
        LayoutFocusId::Retry { visit: old }
            if *old == visit
                && layout_notice(state).is_some_and(|(_, retry)| retry) =>
        {
            Some((
                None,
                0,
                0,
                0,
                layout.section_gap,
                64.0 * layout.scale,
                false,
            ))
        }
        _ => LayoutHome::from_state(state).and_then(|data| {
            let row = data.exact_row(&focus)?;
            let ordinal = match &focus {
                LayoutFocusId::Item { occurrence, .. } => occurrence.ordinal,
                LayoutFocusId::Channel { .. } => {
                    data.channel_slot(&focus)?.ordinal()
                }
                _ => 0,
            };
            let row_index = data
                .rows
                .iter()
                .position(|candidate| candidate.row_key == row.row_key)?;
            let top = layout.section_gap
                + layout_notice(state)
                    .map_or(0.0, |_| 64.0 * layout.scale + layout.section_gap)
                + data
                    .rows
                    .iter()
                    .take(row_index)
                    .map(|row| {
                        layout_row_height(row, layout) + layout.section_gap
                    })
                    .sum::<f32>();
            Some((
                Some(row.row_key.clone()),
                ordinal,
                if row.kind == HomeRowKind::Channels {
                    channel_row_ids(row).len()
                } else {
                    row.items.len()
                },
                row_index,
                top,
                layout_row_height(row, layout),
                row.kind == HomeRowKind::ContinueWatching,
            ))
        }),
    };
    let Some((row_key, ordinal, total, row_index, top, height, wide)) =
        position
    else {
        return Task::none();
    };
    let viewport = components::content_height(state).max(1.0);
    let home = &mut state.domains.ui.state.tenfoot_home;
    if home.layout_visit != Some(visit) {
        home.layout_visit = Some(visit);
        home.layout_windows.clear();
        home.layout_remembered.clear();
        home.channel_remembered.clear();
        home.channel_offsets.clear();
    }
    home.focus_id = Some(TenFootFocusId::Layout(focus));
    home.channel_construction = None;
    let mut horizontal = Task::none();
    if let Some(key) = row_key {
        home.layout_row_ordinal = row_index;
        if remember_item {
            home.layout_remembered.insert(key.clone(), ordinal);
            let start = bounded_window_start(
                *home.layout_windows.get(&key).unwrap_or(&0),
                Some(ordinal),
                total,
                if channel.is_some() {
                    layout.channel_columns
                } else {
                    layout.cards(wide).columns
                },
            );
            if let Some((row, id)) = &channel {
                home.channel_remembered.insert(row.clone(), *id);
                let x = start as f32 * (180.0 * layout.scale + layout.gap);
                let previous = *home.channel_offsets.get(row).unwrap_or(&0.0);
                // Retain an already-visible actual offset; reveal only when the
                // focused logical slot is outside the current row viewport.
                let left = ordinal as f32 * (180.0 * layout.scale + layout.gap);
                let right = left + 180.0 * layout.scale;
                let width = layout.channel_columns as f32
                    * (180.0 * layout.scale + layout.gap)
                    - layout.gap;
                if left < previous || right > previous + width {
                    home.channel_offsets.insert(row.clone(), x);
                    if let Some(id) = channel_scrollable.clone() {
                        horizontal = scroll_to(
                            id,
                            scrollable::AbsoluteOffset { x, y: 0.0 },
                        );
                    }
                }
            }
            home.layout_windows.insert(key, start);
        }
    }
    let margin = 16.0 * layout.scale;
    let target = if top < home.scroll_y + margin {
        (top - margin).max(0.0)
    } else if top + height > home.scroll_y + viewport - margin {
        (top + height + margin - viewport).max(0.0)
    } else {
        home.scroll_y
    };
    if (target - home.scroll_y).abs() > 0.5 {
        home.scroll_y = target;
        Task::batch([
            horizontal,
            scroll_to(
                home.scrollable_id.clone(),
                scrollable::AbsoluteOffset { x: 0.0, y: target },
            ),
        ])
    } else {
        horizontal
    }
}

pub(crate) fn reveal_layout_occurrence(
    state: &mut State,
    key: &home_layout::OccurrenceKey,
) -> Task<UiMessage> {
    if home_layout::occurrence(state, key).is_none() {
        return Task::none();
    }
    set_layout_focus(
        state,
        LayoutFocusId::Item {
            visit: home_layout::visit(state),
            occurrence: key.clone(),
            menu: false,
        },
    )
}

fn layout_action_message(
    state: &State,
    focus: &LayoutFocusId,
    action: Action,
) -> Option<UiMessage> {
    let data = LayoutHome::from_state(state)?;
    data.exact_row(focus)?;
    let LayoutFocusId::Item {
        visit, occurrence, ..
    } = focus
    else {
        return None;
    };
    actions::layout_message(
        state,
        *visit,
        occurrence.clone(),
        layout_poster_key(*visit, occurrence),
        action,
    )
}

fn layout_full_menu(state: &State, focus: &LayoutFocusId) -> bool {
    [Action::Details, Action::Play, Action::Save]
        .into_iter()
        .all(|action| layout_action_message(state, focus, action).is_some())
}

fn layout_primary(state: &State, focus: &LayoutFocusId) -> Option<UiMessage> {
    let data = LayoutHome::from_state(state)?;
    let row = data.exact_row(focus)?;
    if row.kind == HomeRowKind::ContinueWatching
        && let Some(play) = layout_action_message(state, focus, Action::Play)
    {
        return Some(play);
    }
    layout_action_message(state, focus, Action::Details)
}

/// true opens the existing complete flip menu; false is a Details-only action.
fn layout_secondary(state: &State, focus: &LayoutFocusId) -> Option<bool> {
    if layout_full_menu(state, focus) {
        return Some(true);
    }
    let data = LayoutHome::from_state(state)?;
    let row = data.exact_row(focus)?;
    (row.kind == HomeRowKind::ContinueWatching
        && layout_action_message(state, focus, Action::Play).is_some()
        && layout_action_message(state, focus, Action::Details).is_some())
    .then_some(false)
}

fn activate_layout(
    state: &State,
    focus: &LayoutFocusId,
    action: Option<Action>,
) -> Option<UiMessage> {
    let visit = home_layout::visit(state);
    if matches!(focus, LayoutFocusId::Retry { visit: old } if *old == visit)
        && layout_notice(state).is_some_and(|(_, retry)| retry)
    {
        return Some(
            LibraryUiMessage::HomeRows(runtime::Message::RetryLayout).into(),
        );
    }
    let data = LayoutHome::from_state(state)?;
    let row = data.exact_row(focus)?;
    match focus {
        LayoutFocusId::Item { menu: true, .. } if action.is_none() => {
            match layout_secondary(state, focus)? {
                true => Some(
                    TenFootHomeMessage::OpenMenu(TenFootFocusId::Layout(
                        focus.clone(),
                    ))
                    .into(),
                ),
                false => layout_action_message(state, focus, Action::Details),
            }
        }
        LayoutFocusId::Item { .. } => action.map_or_else(
            || layout_primary(state, focus),
            |action| layout_action_message(state, focus, action),
        ),
        LayoutFocusId::Row { .. }
            if action.is_none()
                && matches!(
                    row.state,
                    HomeRowState::Ready | HomeRowState::Empty
                ) =>
        {
            row.collection_id
                .map(|id| UiShellMessage::ViewCollection(id).into())
        }
        _ => None,
    }
}

fn open_layout_menu(
    state: &mut State,
    focus: LayoutFocusId,
) -> Task<DomainMessage> {
    if !layout_full_menu(state, &focus) {
        return Task::none();
    }
    let LayoutFocusId::Item {
        visit, occurrence, ..
    } = &focus
    else {
        return Task::none();
    };
    let key = layout_poster_key(*visit, occurrence);
    let index = occurrence.ordinal;
    let focus_task = set_layout_focus(state, focus.clone());
    state.domains.ui.state.tenfoot_home.poster_menu_origin =
        Some(TenFootPosterMenuOrigin {
            focus: TenFootFocusId::Layout(focus),
            index,
        });
    Task::batch([
        focus_task.map(DomainMessage::Ui),
        menu_task(PosterMenuMessage::Open(key)),
    ])
}
pub fn is_tenfoot_home_route(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && state.is_authenticated
        && matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::Home
}
/// Shared runtime hook. Request planning uses the same geometry and windows as
/// rendering. A later typed channel row can compose beside these media rows;
/// it must never be represented by a counterfeit Movie/Series Member.
pub(crate) fn demands(state: &State, specs: &[RowSpec]) -> Vec<Demand> {
    let layout = Layout::new(state, state.window_size.width);
    let home = &state.domains.ui.state.tenfoot_home;
    let data = HomeData::from_state(state);
    let mut top = layout.section_gap + layout_prefix_height(state, layout);
    demand::plan(
        specs
            .iter()
            .filter(|spec| {
                spec.key.carousel != CarouselKey::Custom("ContinueWatching")
            })
            .map(|spec| {
                let count = runtime::controller(state).rows.count(&spec.key);
                let wide = spec.key.carousel
                    == CarouselKey::Custom("ContinueWatching");
                let cards = layout.cards(wide);
                let height = layout.height(count.total(), wide);
                let start = data
                    .rail(&spec.key)
                    .map_or(0, |rail| row_window(home, rail, cards.columns));
                let row = RowViewport {
                    row: spec.key.clone(),
                    top,
                    height,
                    count,
                    visible: start..start.saturating_add(cards.columns),
                    overscan_before: 1,
                    overscan_after: 1,
                };
                top += height + layout.section_gap;
                row
            }),
        vertical(state),
    )
}
pub(crate) fn vertical(state: &State) -> Range<f32> {
    let home = &state.domains.ui.state.tenfoot_home;
    // Home fills the shell below its header. A retained on-scroll observation
    // may belong to the previous window size and must not bound new demand.
    let height = components::content_height(state);
    home.scroll_y..home.scroll_y + height
}
pub fn at_header_boundary(state: &State, direction: SpatialDirection) -> bool {
    direction == SpatialDirection::Up
        && state.domains.ui.state.poster_menu_open.is_none()
        && move_home_focus(state, &HomeData::from_state(state), direction)
            .is_none()
}
fn set_focus(
    state: &mut State,
    data: &HomeData,
    focus: TenFootFocusId,
) -> Task<UiMessage> {
    if let TenFootFocusId::Layout(focus) = &focus {
        return set_layout_focus(state, focus.clone());
    }
    let layout = Layout::new(state, state.window_size.width);
    let prefix_height = layout_prefix_height(state, layout);
    let position = data
        .position(&state.domains.ui.state.tenfoot_home, &focus)
        .map(|(rail, index, _)| {
            (
                rail.spec.key.clone(),
                index,
                rail.total.unwrap_or(1),
                rail.wide(),
            )
        })
        .or_else(|| {
            let TenFootFocusId::Retry(Some(key)) = &focus else {
                return None;
            };
            let rail = data.rail(key)?;
            Some((key.clone(), 0, rail.total.unwrap_or(1), rail.wide()))
        });
    let fallback_height = components::content_height(state);
    let home = &mut state.domains.ui.state.tenfoot_home;
    home.focus_id = Some(focus);
    home.channel_construction = None;
    let Some((key, index, total, wide)) = position else {
        return Task::none();
    };
    home.remembered.insert(key.clone(), index);
    let start = bounded_window_start(
        *home.rail_windows.get(&key).unwrap_or(&0),
        Some(index),
        total,
        layout.cards(wide).columns,
    );
    home.rail_windows.insert(key.clone(), start);
    let mut top = layout.section_gap + prefix_height;
    for rail in &data.rails {
        let height = layout.height(rail.total, rail.wide());
        if rail.spec.key == key {
            let viewport = fallback_height.max(1.0);
            let margin = 16.0 * layout.scale;
            let target = if top < home.scroll_y + margin {
                (top - margin).max(0.0)
            } else if top + height > home.scroll_y + viewport - margin {
                (top + height + margin - viewport).max(0.0)
            } else {
                home.scroll_y
            };
            if (target - home.scroll_y).abs() > 0.5 {
                home.scroll_y = target;
                return scroll_to(
                    home.scrollable_id.clone(),
                    scrollable::AbsoluteOffset { x: 0.0, y: target },
                );
            }
            break;
        }
        top += height + layout.section_gap;
    }
    Task::none()
}
fn menu_task(message: PosterMenuMessage) -> Task<DomainMessage> {
    Task::done(DomainMessage::Ui(UiMessage::PosterMenu(message)))
}
fn poster_key(
    state: &State,
    rail: &HomeRail,
    member: &Member,
) -> PosterInstanceKey {
    member.poster_key(
        runtime::controller(state).rows.visit(),
        rail.spec.key.carousel.clone(),
        &rail.spec.key.query,
    )
}
fn activate(
    state: &State,
    data: &HomeData,
    focus: &TenFootFocusId,
) -> Option<UiMessage> {
    if let TenFootFocusId::Layout(focus) = focus {
        return activate_layout(state, focus, None);
    }
    if let TenFootFocusId::Retry(key) = focus {
        return Some(
            LibraryUiMessage::HomeRows(runtime::Message::Retry(key.clone()))
                .into(),
        );
    }
    let (rail, index, menu) =
        data.position(&state.domains.ui.state.tenfoot_home, focus)?;
    let member = rail.member(index)?;
    if focus.row_card()?.1
        != &TenFootCardId::Media(MediaKey {
            library_id: member.card.library_id,
            media_id: member.card.media_id,
        })
    {
        return None;
    }
    if menu {
        Some(TenFootHomeMessage::OpenMenu(focus.clone()).into())
    } else {
        Some(actions::message(
            poster_key(state, rail, member),
            if rail.wide() {
                Action::Play
            } else {
                Action::Details
            },
        ))
    }
}

/// Record the qualified leaf point before synchronously entering the canonical
/// actor. Its async preparation therefore cannot capture a later Home selection.
fn channel_press(
    state: &mut State,
    slot: ChannelSlot,
    action: ChannelAction,
    command: UiMessage,
) -> DomainUpdateResult {
    if state.domains.ui.state.poster_menu_open.is_some()
        || home_rows::channel_slot_action(state, &slot, action).is_none()
        || !matches!(
            &command,
            UiMessage::Library(LibraryUiMessage::HomeRows(
                runtime::Message::Channels(
                    home_rows::runtime::channels::Message::Action(_)
                )
            ))
        )
    {
        return DomainUpdateResult::task(Task::none());
    }
    if !remember_channel_point(state, &slot, action) {
        return DomainUpdateResult::task(Task::none());
    }
    let content = crate::domains::ui::shell_ui::tenfoot::update(
        state,
        crate::domains::ui::shell_ui::tenfoot::Message::FocusContent,
    );
    let mut result = crate::domains::ui::update::update_ui(state, command);
    result.task = Task::batch([content.task, result.task]);
    result.events.extend(content.events);
    result
}

fn remember_channel_point(
    state: &mut State,
    slot: &ChannelSlot,
    action: ChannelAction,
) -> bool {
    let Some(data) = LayoutHome::from_state(state) else {
        return false;
    };
    let focus = data.channel_focus(slot, action);
    if data.channel_slot(&focus) != Some(slot) {
        return false;
    }
    let Some(row_index) = data
        .rows
        .iter()
        .position(|row| row.row_key == slot.row_key())
    else {
        return false;
    };
    let layout = Layout::new(state, state.window_size.width);
    let visit = data.visit;
    let home = &mut state.domains.ui.state.tenfoot_home;
    // A press records its actual point without running reveal first: the caller
    // must freeze the observed viewport, not a predicted post-scroll position.
    home.layout_visit = Some(visit);
    home.layout_row_ordinal = row_index;
    home.channel_remembered
        .insert(slot.row_key().to_owned(), slot.channel_id());
    home.layout_remembered
        .insert(slot.row_key().to_owned(), slot.ordinal());
    let offset = *home.channel_offsets.get(slot.row_key()).unwrap_or(&0.0);
    home.layout_windows.insert(
        slot.row_key().to_owned(),
        (offset / (180.0 * layout.scale + layout.gap))
            .floor()
            .max(0.0) as usize,
    );
    home.focus_id = Some(TenFootFocusId::Layout(focus));
    home.channel_construction = None;
    true
}

fn activate_channel(
    state: &mut State,
    focus: &LayoutFocusId,
) -> DomainUpdateResult {
    let Some(data) = LayoutHome::from_state(state) else {
        return DomainUpdateResult::task(Task::none());
    };
    let Some(slot) = data.channel_slot(focus).cloned() else {
        return DomainUpdateResult::task(Task::none());
    };
    let LayoutFocusId::Channel { action, .. } = focus else {
        return DomainUpdateResult::task(Task::none());
    };
    let Some(command) = home_rows::channel_slot_action(state, &slot, *action)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    channel_press(state, slot, *action, command)
}

/// Current qualified semantic point for Foundation's native focus/return glue.
/// This read never admits an action or manufactures an original caller.
pub(crate) fn focused_channel_action(
    state: &State,
) -> Option<(ChannelSlot, ChannelAction)> {
    if !is_tenfoot_home_route(state) {
        return None;
    }
    let data = LayoutHome::from_state(state)?;
    let focus = resolved_home_focus(state, &HomeData::from_state(state))?;
    let TenFootFocusId::Layout(focus @ LayoutFocusId::Channel { .. }) = focus
    else {
        return None;
    };
    let LayoutFocusId::Channel { action, .. } = &focus else {
        return None;
    };
    Some((data.channel_slot(&focus)?.clone(), *action))
}

/// Make the requalified return target constructible before the native owner
/// measures/reveals it. This changes no viewport, focus, caller or demand.
pub(crate) fn prepare_channel_construction(
    state: &mut State,
    slot: &ChannelSlot,
) -> bool {
    if !is_tenfoot_home_route(state)
        || slot.key().is_none()
        || home_rows::channel_slot_status(state, slot).is_none()
    {
        return false;
    }
    let Some(data) = LayoutHome::from_state(state) else {
        return false;
    };
    let Some(row) = data.row(slot.row_key()) else {
        return false;
    };
    if row.kind != HomeRowKind::Channels
        || row.state != HomeRowState::Ready
        || !data.channels.iter().any(|current| current == slot)
    {
        return false;
    }
    state.domains.ui.state.tenfoot_home.channel_construction =
        Some(slot.clone());
    true
}

/// The shared return owner calls this through its existing request fences when
/// the pending restore is cancelled or its semantic point has been committed.
pub(crate) fn clear_channel_construction(state: &mut State) {
    state.domains.ui.state.tenfoot_home.channel_construction = None;
}

/// Foundation's return owner supplies a requalified slot. A removed/retyped
/// identity is refused instead of borrowing the old ordinal's new occupant.
pub(crate) fn restore_channel_focus(
    state: &mut State,
    slot: &ChannelSlot,
    action: ChannelAction,
) -> Task<UiMessage> {
    if !is_tenfoot_home_route(state) || slot.key().is_none() {
        return Task::none();
    }
    let Some(data) = LayoutHome::from_state(state) else {
        return Task::none();
    };
    let Some(current) = data
        .channels
        .iter()
        .find(|current| {
            current.row_key() == slot.row_key()
                && current.channel_id() == slot.channel_id()
                && current.key() == slot.key()
        })
        .cloned()
    else {
        return Task::none();
    };
    let action = if action == ChannelAction::PlayOrResume
        && home_rows::channel_slot_action(state, &current, action).is_none()
    {
        ChannelAction::Open
    } else {
        action
    };
    // Foundation owns measured reveal and its completion ordering. Restoring
    // the semantic point must not schedule a second competing axis reveal.
    remember_channel_point(state, &current, action);
    Task::none()
}
fn open_menu(
    state: &mut State,
    data: &HomeData,
    focus: TenFootFocusId,
) -> Task<DomainMessage> {
    if let TenFootFocusId::Layout(focus) = &focus {
        return open_layout_menu(state, focus.clone());
    }
    let Some((rail, index, _)) =
        data.position(&state.domains.ui.state.tenfoot_home, &focus)
    else {
        return Task::none();
    };
    let Some(member) = rail.member(index) else {
        return Task::none();
    };
    if focus.row_card().is_none_or(|(_, card, _)| {
        *card
            != TenFootCardId::Media(MediaKey {
                library_id: member.card.library_id,
                media_id: member.card.media_id,
            })
    }) {
        return Task::none();
    }
    let key = poster_key(state, rail, member);
    let focus_task = set_focus(state, data, focus.clone());
    state.domains.ui.state.tenfoot_home.poster_menu_origin =
        Some(TenFootPosterMenuOrigin { focus, index });
    Task::batch([
        focus_task.map(DomainMessage::Ui),
        menu_task(PosterMenuMessage::Open(key)),
    ])
}
fn close_menu(
    state: &mut State,
    data: &HomeData,
    key: PosterInstanceKey,
    selected: Option<MenuButton>,
) -> Task<DomainMessage> {
    let origin = state
        .domains
        .ui
        .state
        .tenfoot_home
        .poster_menu_origin
        .clone();
    let restored = origin
        .as_ref()
        .and_then(|origin| {
            if let TenFootFocusId::Layout(focus) = &origin.focus {
                return layout_resolved_focus(state, Some(focus))
                    .map(TenFootFocusId::Layout);
            }
            let (row, card, menu) = origin.focus.row_card()?;
            let rail = data.rail(row)?;
            let index = state.domains.ui.state.tenfoot_home.index(rail, card);
            Some(rail.focus(
                if rail.member(index).is_some() {
                    index
                } else {
                    origin.index
                },
                menu,
            ))
        })
        .or_else(|| resolved_home_focus(state, data));
    let focus_task =
        restored.map_or_else(Task::none, |focus| set_focus(state, data, focus));
    state
        .domains
        .ui
        .state
        .tenfoot_home
        .clear_poster_menu_state();
    let menu = match selected {
        Some(button) => PosterMenuMessage::ButtonClicked(key, button),
        None => PosterMenuMessage::Close(key),
    };
    Task::batch([focus_task.map(DomainMessage::Ui), menu_task(menu)])
}
pub fn update_tenfoot_home(
    state: &mut State,
    message: TenFootHomeMessage,
) -> DomainUpdateResult {
    if !is_tenfoot_home_route(state) {
        return DomainUpdateResult::task(Task::none());
    }
    let data = HomeData::from_state(state);
    let task = match message {
        TenFootHomeMessage::ChannelCommand {
            slot,
            action,
            command,
        } => {
            return channel_press(state, slot, action, *command);
        }
        TenFootHomeMessage::ChannelsScrolled { slot, viewport } => {
            if home_rows::channel_slot_status(state, &slot).is_some() {
                let x = viewport.absolute_offset().x;
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_home
                    .channel_offsets
                    .insert(slot.row_key().to_owned(), x);
            }
            Task::none()
        }
        TenFootHomeMessage::Move(direction) => {
            if state.domains.ui.state.poster_menu_open.is_some() {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_home
                    .move_poster_menu_selection(direction);
                Task::none()
            } else {
                move_home_focus(state, &data, direction).map_or_else(
                    Task::none,
                    |focus| {
                        set_focus(state, &data, focus).map(DomainMessage::Ui)
                    },
                )
            }
        }
        TenFootHomeMessage::Focus(focus) => {
            if state.domains.ui.state.poster_menu_open.is_some() {
                Task::none()
            } else {
                set_focus(state, &data, focus).map(DomainMessage::Ui)
            }
        }
        TenFootHomeMessage::ActivateFocused => {
            if state.domains.ui.state.poster_menu_open.is_none()
                && let Some(TenFootFocusId::Layout(focus)) =
                    resolved_home_focus(state, &data)
            {
                if matches!(focus, LayoutFocusId::Channel { .. }) {
                    return activate_channel(state, &focus);
                }
                return DomainUpdateResult::task(
                    activate_layout(state, &focus, None)
                        .map_or_else(Task::none, |message| {
                            Task::done(DomainMessage::Ui(message))
                        }),
                );
            }
            if library_surface::card_summaries::home_support(state)
                != Some(true)
                && !state
                    .domains
                    .ui
                    .state
                    .tenfoot_home
                    .poster_menu_origin
                    .as_ref()
                    .is_some_and(|origin| {
                        matches!(origin.focus, TenFootFocusId::Layout(_))
                    })
            {
                if library_surface::card_summaries::home_support(state)
                    == Some(false)
                    || library_surface::card_summaries::capability_error(state)
                        .is_some()
                {
                    return DomainUpdateResult::task(Task::done(
                        DomainMessage::Ui(
                            LibraryUiMessage::HomeRows(
                                runtime::Message::Retry(None),
                            )
                            .into(),
                        ),
                    ));
                }
                return DomainUpdateResult::task(Task::none());
            }
            if let Some(key) = state.domains.ui.state.poster_menu_open.clone() {
                let selected =
                    state.domains.ui.state.tenfoot_home.selected_menu_button;
                close_menu(state, &data, key, Some(selected))
            } else {
                resolved_home_focus(state, &data)
                    .as_ref()
                    .and_then(|focus| activate(state, &data, focus))
                    .map_or_else(Task::none, |message| {
                        Task::done(DomainMessage::Ui(message))
                    })
            }
        }
        TenFootHomeMessage::Activate(focus) => {
            if let TenFootFocusId::Layout(
                channel @ LayoutFocusId::Channel { .. },
            ) = &focus
            {
                return activate_channel(state, channel);
            }
            if state.domains.ui.state.poster_menu_open.is_some() {
                Task::none()
            } else {
                let message = activate(state, &data, &focus);
                let focus_task = set_focus(state, &data, focus);
                Task::batch([
                    focus_task.map(DomainMessage::Ui),
                    message.map_or_else(Task::none, |message| {
                        Task::done(DomainMessage::Ui(message))
                    }),
                ])
            }
        }
        TenFootHomeMessage::OpenFocusedMenu => {
            if state.domains.ui.state.poster_menu_open.is_some() {
                Task::none()
            } else {
                resolved_home_focus(state, &data)
                    .map_or_else(Task::none, |focus| {
                        open_menu(state, &data, focus)
                    })
            }
        }
        TenFootHomeMessage::OpenMenu(focus) => {
            if state.domains.ui.state.poster_menu_open.is_some() {
                Task::none()
            } else {
                open_menu(state, &data, focus)
            }
        }
        TenFootHomeMessage::Play(focus) => {
            if let TenFootFocusId::Layout(
                channel @ LayoutFocusId::Channel { .. },
            ) = &focus
            {
                let mut channel = channel.clone();
                if let LayoutFocusId::Channel { action, .. } = &mut channel {
                    *action = ChannelAction::PlayOrResume;
                }
                return activate_channel(state, &channel);
            }
            if let TenFootFocusId::Layout(layout_focus) = &focus {
                let action =
                    activate_layout(state, layout_focus, Some(Action::Play));
                return DomainUpdateResult::task(Task::batch([
                    set_focus(state, &data, focus).map(DomainMessage::Ui),
                    action.map_or_else(Task::none, |action| {
                        Task::done(DomainMessage::Ui(action))
                    }),
                ]));
            }
            let action = data
                .position(&state.domains.ui.state.tenfoot_home, &focus)
                .and_then(|(rail, index, _)| {
                    let member = rail.member(index)?;
                    let (_, card, _) = focus.row_card()?;
                    (*card
                        == TenFootCardId::Media(MediaKey {
                            library_id: member.card.library_id,
                            media_id: member.card.media_id,
                        }))
                    .then(|| {
                        actions::message(
                            poster_key(state, rail, member),
                            Action::Play,
                        )
                    })
                });
            let focus_task = set_focus(state, &data, focus);
            Task::batch([
                focus_task.map(DomainMessage::Ui),
                action.map_or_else(Task::none, |action| {
                    Task::done(DomainMessage::Ui(action))
                }),
            ])
        }
        TenFootHomeMessage::LayoutCommand(focus, command) => {
            if let LayoutFocusId::Channel { action, .. } = &focus {
                let Some(slot) = LayoutHome::from_state(state)
                    .and_then(|data| data.channel_slot(&focus).cloned())
                else {
                    return DomainUpdateResult::task(Task::none());
                };
                return channel_press(state, slot, *action, *command);
            }
            if LayoutHome::from_state(state)
                .is_none_or(|data| data.exact_row(&focus).is_none())
            {
                Task::none()
            } else {
                Task::batch([
                    set_layout_focus(state, focus).map(DomainMessage::Ui),
                    Task::done(DomainMessage::Ui(*command)),
                ])
            }
        }
        TenFootHomeMessage::Search => Task::done(DomainMessage::Ui(
            UiShellMessage::OpenSearchOverlay.into(),
        )),
        TenFootHomeMessage::Back => {
            if let Some(key) = state.domains.ui.state.poster_menu_open.clone() {
                close_menu(state, &data, key, None)
            } else {
                Task::done(DomainMessage::Ui(
                    UiShellMessage::NavigateBack.into(),
                ))
            }
        }
        TenFootHomeMessage::Scrolled(viewport) => {
            let home = &mut state.domains.ui.state.tenfoot_home;
            home.scroll_y = viewport.absolute_offset().y;
            home.viewport_height = viewport.bounds().height;
            if let Some(TabState::Home(tab)) =
                state.tab_manager.get_tab_mut(TabId::Home)
            {
                tab.focus.scroll_y = viewport.absolute_offset().y;
                tab.focus.viewport_height = viewport.bounds().height;
            }
            Task::none()
        }
    };
    DomainUpdateResult::task(task)
}
fn focus_name(focus: &TenFootFocusId) -> String {
    format!("tenfoot-home-{focus:?}")
}
fn progress_actions<'a>(
    state: &'a State,
    rail: &HomeRail,
    member: &Member,
    focus: TenFootFocusId,
    menu_focus: TenFootFocusId,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let primary = if rail.wide() {
        match member.playback.as_ref().map(|p| p.hint) { Some(ferrex_core::api::types::discovery::DiscoveryPlaybackHint::Resume) => "Resume", _ => "Play" }
    } else {
        "Details"
    };
    if !rail.wide() {
        return action(
            "Title actions",
            focus_name(&menu_focus),
            TenFootHomeMessage::OpenMenu(menu_focus.clone()).into(),
            false,
            focused == Some(&menu_focus),
            scale,
        );
    }
    row![
        action(
            primary,
            focus_name(&focus),
            TenFootHomeMessage::Activate(focus.clone()).into(),
            false,
            focused == Some(&focus),
            scale
        ),
        action(
            "Title actions",
            focus_name(&menu_focus),
            TenFootHomeMessage::OpenMenu(menu_focus.clone()).into(),
            false,
            focused == Some(&menu_focus),
            scale
        )
    ]
    .spacing(6.0 * scale)
    .into()
}
fn view_layout_card<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    index: usize,
    layout: Layout,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    let wide = row.kind == HomeRowKind::ContinueWatching;
    let geometry = layout_card_geometry(layout, wide);
    let Some((occurrence, item)) = data.snapshot.occurrences(row).nth(index)
    else {
        return Space::new()
            .width(layout.cards(wide).card_width)
            .height(layout.cards(wide).card_height)
            .into();
    };
    let focus = data.focus(row, index, false);
    let secondary_focus = data.focus(row, index, true);
    let primary_command = layout_primary(state, &focus);
    let play_command = layout_action_message(state, &focus, Action::Play);
    let primary_available = primary_command.is_some();
    let play_available = play_command.is_some();
    let secondary = layout_secondary(state, &focus);
    let menu_available = layout_full_menu(state, &focus);
    let key = layout_poster_key(data.visit, &occurrence);
    let is_focused = focused == Some(&TenFootFocusId::Layout(focus.clone()))
        || focused == Some(&TenFootFocusId::Layout(secondary_focus.clone()));
    let mut commands = row![].spacing(6.0 * layout.scale);
    if primary_available {
        let title = if wide && play_available {
            match item.playback.map(|playback| playback.hint) {
                Some(ferrex_core::api::types::discovery::DiscoveryPlaybackHint::Resume) => "Resume",
                Some(ferrex_core::api::types::discovery::DiscoveryPlaybackHint::NextEpisode) => "Next episode",
                _ => "Play",
            }
        } else {
            "Details"
        };
        let full = TenFootFocusId::Layout(focus.clone());
        commands = commands.push(action(
            title,
            focus_name(&full),
            TenFootHomeMessage::LayoutCommand(
                focus.clone(),
                Box::new(primary_command.clone().expect("admitted primary")),
            )
            .into(),
            false,
            focused == Some(&full),
            layout.scale,
        ));
    }
    if let Some(menu) = secondary {
        let full = TenFootFocusId::Layout(secondary_focus.clone());
        commands = commands.push(action(
            if menu { "Title actions" } else { "Details" },
            focus_name(&full),
            if menu {
                TenFootHomeMessage::OpenMenu(full.clone()).into()
            } else {
                TenFootHomeMessage::LayoutCommand(
                    secondary_focus.clone(),
                    Box::new(
                        layout_action_message(
                            state,
                            &secondary_focus,
                            Action::Details,
                        )
                        .expect("admitted secondary"),
                    ),
                )
                .into()
            },
            false,
            focused == Some(&full),
            layout.scale,
        ));
    }
    let primary = if primary_available {
        TenFootHomeMessage::LayoutCommand(
            focus.clone(),
            Box::new(primary_command.expect("admitted primary")),
        )
    } else {
        TenFootHomeMessage::Focus(TenFootFocusId::Layout(focus.clone()))
    };
    let progress = item
        .watch
        .as_ref()
        .and_then(|watch| watch.progress)
        .filter(|progress| progress.is_finite())
        .map(|progress| progress.clamp(0.0, 1.0));
    let metadata = item.subtitle.clone().unwrap_or_else(|| {
        item.release_year
            .map(|year| year.to_string())
            .unwrap_or_default()
    });
    let poster = |width, height, native_caption| {
        components::poster_with_play(
            state,
            Poster {
                media: item.media_id,
                iid: item.poster_iid,
                title: item.title.clone(),
                metadata: metadata.clone(),
                progress,
                key: key.clone(),
                width,
                height,
                skip_request: true,
                primary: primary.clone().into(),
                play: play_command
                    .clone()
                    .map_or_else(
                        || {
                            TenFootHomeMessage::Focus(TenFootFocusId::Layout(
                                focus.clone(),
                            ))
                        },
                        |command| {
                            TenFootHomeMessage::LayoutCommand(
                                focus.clone(),
                                Box::new(command),
                            )
                        },
                    )
                    .into(),
                selected_menu: Some(
                    state.domains.ui.state.tenfoot_home.selected_menu_button,
                ),
                context_menu: menu_available,
                native_caption,
            },
            play_available,
        )
    };
    let card = if wide {
        let mut reading = column![].spacing(5.0 * layout.scale);
        if let Some(progress) = progress {
            reading = reading.push(
                iced::widget::progress_bar(0.0..=1.0, progress)
                    .girth(4.0 * layout.scale),
            );
        }
        reading = reading.push(commands);
        let Some(authority) = home_layout::authority(state, &occurrence) else {
            return Space::new()
                .width(layout.cards(wide).card_width)
                .height(layout.cards(wide).card_height)
                .into();
        };
        let card = library_surface::view::wide_discovery_card(
            state,
            &authority,
            &key.item_identity
                .clone()
                .expect("qualified layout occurrence"),
            item,
            geometry,
            Priority::Visible,
            reading.into(),
        );
        if state.domains.ui.state.poster_menu_open.as_ref() == Some(&key) {
            iced::widget::stack![
                card,
                container(poster(
                    152.0 * layout.scale,
                    228.0 * layout.scale,
                    false
                ))
                .center_x(geometry.card_width)
                .center_y(geometry.card_height)
            ]
            .into()
        } else {
            card
        }
    } else {
        column![
            poster(geometry.card_width, geometry.card_width * 1.5, true),
            container(commands)
                .height(components::poster_actions_height(layout.scale))
        ]
        .spacing(4.0 * layout.scale)
        .width(geometry.card_width)
        .height(geometry.card_height)
        .into()
    };
    frame(card, is_focused, layout.scale)
}

fn channel_programme<'a>(
    state: &'a State,
    slot: &ChannelSlot,
    item: Option<&'a ferrex_player_api::channels::ChannelSummaryItemV1>,
    empty: &'static str,
) -> channel_card::Programme<'a> {
    let Some(item) = item else {
        return channel_card::Programme::Status(empty);
    };
    let metadata = home_rows::channel_programme_metadata(state, slot, item);
    if metadata.unavailable {
        return channel_card::Programme::Status("Unavailable");
    }
    channel_card::Programme::Item(channel_card::Item {
        title: &item.title,
        series: metadata.series,
        episode_code: metadata.episode_code,
    })
}

fn view_channel_card<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    slot: &ChannelSlot,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    let card = home_rows::channel_slot_card(state, slot);
    let loading = matches!(
        home_rows::channel_slot_status(state, slot),
        Some(
            home_rows::ChannelCardStatus::Idle
                | home_rows::ChannelCardStatus::Loading
        )
    );
    let empty = if loading { "Loading…" } else { "Unavailable" };
    let current = card.map_or(channel_card::Programme::Status(empty), |card| {
        channel_programme(state, slot, card.current, "No current item")
    });
    let next = card.map_or(channel_card::Programme::Status(empty), |card| {
        channel_programme(
            state,
            slot,
            card.next,
            if card.source_count == 0 {
                "No sources"
            } else if card.preview_stale {
                "Preview needs refresh"
            } else {
                "No upcoming item"
            },
        )
    });
    let command = |action| -> Option<UiMessage> {
        home_rows::channel_slot_action(state, slot, action).map(|command| {
            TenFootHomeMessage::ChannelCommand {
                slot: slot.clone(),
                action,
                command: Box::new(command),
            }
            .into()
        })
    };
    let body_focus =
        TenFootFocusId::Layout(data.channel_focus(slot, ChannelAction::Open));
    let play_focus = TenFootFocusId::Layout(
        data.channel_focus(slot, ChannelAction::PlayOrResume),
    );
    let inactive_id = |role| {
        iced::widget::Id::from(format!(
            "home-channel-inert:{}:{}:{role}",
            slot.row_key(),
            slot.channel_id()
        ))
    };
    channel_card::view(
        channel_card::Props {
            layout: channel_card::Layout::TenFoot,
            title: card.map_or(
                if loading {
                    "Loading channel…"
                } else {
                    "Channel unavailable"
                },
                |card| card.title,
            ),
            current,
            next,
            artwork: home_rows::channel_artwork_presentation(state, slot),
            ids: channel_card::Ids {
                slot: slot.widget_id(),
                body: slot
                    .action_id(ChannelAction::Open)
                    .unwrap_or_else(|| inactive_id("open")),
                playback: slot
                    .action_id(ChannelAction::PlayOrResume)
                    .unwrap_or_else(|| inactive_id("play")),
            },
            open: command(ChannelAction::Open),
            playback: command(ChannelAction::PlayOrResume).map(|on_press| {
                channel_card::Playback {
                    label: if card.is_some_and(|card| card.current.is_some()) {
                        channel_card::PlaybackLabel::Resume
                    } else {
                        channel_card::PlaybackLabel::Play
                    },
                    on_press,
                }
            }),
            focus: if focused == Some(&body_focus) {
                channel_card::Focus::Body
            } else if focused == Some(&play_focus) {
                channel_card::Focus::Playback
            } else {
                channel_card::Focus::None
            },
        },
        &state.domains.ui.state.size_provider,
        crate::infra::design_tokens::SurfaceTokens::from_sizes(
            &state.domains.ui.state.size_provider,
        ),
    )
}

fn channel_construction_ordinal(
    state: &State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    focused: Option<&TenFootFocusId>,
) -> Option<usize> {
    let prepared = state
        .domains
        .ui
        .state
        .tenfoot_home
        .channel_construction
        .as_ref()
        .filter(|hint| home_rows::channel_slot_status(state, hint).is_some())
        .and_then(|hint| data.channels.iter().find(|slot| *slot == hint));
    prepared
        .or_else(|| {
            let TenFootFocusId::Layout(focus @ LayoutFocusId::Channel { .. }) =
                focused?
            else {
                return None;
            };
            data.channel_slot(focus)
        })
        .filter(|slot| slot.row_key() == row.row_key)
        .map(ChannelSlot::ordinal)
}

/// At most two bounded ranges: the actual viewport's construction window and
/// one qualified target. Large gaps remain spacers, never constructed cards.
fn channel_construction_ranges(
    total: usize,
    offset: f32,
    layout: Layout,
    target: Option<usize>,
) -> Vec<Range<usize>> {
    if total == 0 {
        return Vec::new();
    }
    let count = layout.channel_columns.saturating_add(3);
    let stride = 180.0 * layout.scale + layout.gap;
    let start = ((offset / stride).floor().max(0.0) as usize)
        .saturating_sub(1)
        .min(total.saturating_sub(1));
    let mut ranges = vec![start..start.saturating_add(count).min(total)];
    if let Some(target) = target.filter(|target| *target < total)
        && !ranges[0].contains(&target)
    {
        let start = target
            .saturating_sub(layout.channel_columns / 2)
            .min(total.saturating_sub(count));
        ranges.push(start..start.saturating_add(count).min(total));
        ranges.sort_by_key(|range| range.start);
        if ranges[1].start <= ranges[0].end {
            let end = ranges[0].end.max(ranges[1].end);
            ranges[0].end = end;
            ranges.truncate(1);
        }
    }
    ranges
}

fn view_channel_row<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    layout: Layout,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    let mut content = column![
        container(label(row.title.clone(), 30.0 * layout.scale))
            .height(64.0 * layout.scale)
    ];
    if let Some(reason) = row
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
    {
        content = content.push(
            container(
                label(reason.to_owned(), 20.0 * layout.scale)
                    .color(components::MUTED),
            )
            .height(30.0 * layout.scale)
            .clip(true),
        );
    }
    if row.state != HomeRowState::Ready || data.channels.is_empty() {
        return content
            .push(
                container(label(
                    match row.state {
                        HomeRowState::Unavailable => "Channels unavailable",
                        HomeRowState::Empty => "No channels to show",
                        _ if channel_row_ids(row).is_empty() => {
                            "No channels to show"
                        }
                        _ => "Loading channels…",
                    },
                    24.0 * layout.scale,
                ))
                .height(104.0 * layout.scale),
            )
            .height(layout_row_height(row, layout))
            .into();
    }
    let Some(source) = home_rows::configured_channels(state) else {
        return content.into();
    };
    let stride = 180.0 * layout.scale + layout.gap;
    let offset = *state
        .domains
        .ui
        .state
        .tenfoot_home
        .channel_offsets
        .get(&row.row_key)
        .unwrap_or(&0.0);
    let target = channel_construction_ordinal(state, data, row, focused);
    let ranges = channel_construction_ranges(
        data.channels.len(),
        offset,
        layout,
        target,
    );
    let mut cards = iced::widget::Row::new().spacing(layout.gap);
    let mut end = 0;
    for range in ranges {
        if range.start > end {
            cards = cards.push(Space::new().width(
                ((range.start - end) as f32 * stride - layout.gap).max(0.0),
            ));
        }
        for slot in &data.channels[range.clone()] {
            cards = cards.push(view_channel_card(state, data, slot, focused));
        }
        end = range.end;
    }
    if end < data.channels.len() {
        cards = cards.push(Space::new().width(
            ((data.channels.len() - end) as f32 * stride - layout.gap).max(0.0),
        ));
    }
    let witness = data.channels[0].clone();
    content
        .push(
            scrollable(cards)
                .id(source.scrollable_id())
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::default()
                        .width(4.0 * layout.scale)
                        .scroller_width(4.0 * layout.scale),
                ))
                .on_scroll(move |viewport| {
                    TenFootHomeMessage::ChannelsScrolled {
                        slot: witness.clone(),
                        viewport,
                    }
                    .into()
                })
                .width(Length::Fill)
                .height(336.0 * layout.scale),
        )
        .height(layout_row_height(row, layout))
        .into()
}

fn view_layout_row<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    layout: Layout,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    if row.kind == HomeRowKind::Channels {
        return view_channel_row(state, data, row, layout, focused);
    }
    let row_focus = LayoutFocusId::Row {
        visit: data.visit,
        snapshot: data.snapshot.key.clone(),
        row_key: row.row_key.clone(),
    };
    let full = TenFootFocusId::Layout(row_focus);
    let mut heading = row![
        label(row.title.clone(), 30.0 * layout.scale),
        Space::new().width(Length::Fill)
    ]
    .align_y(iced::Alignment::Center);
    if layout_row_has_items(row) {
        let visible = layout
            .cards(row.kind == HomeRowKind::ContinueWatching)
            .columns;
        let start = layout_window(state, data, row, visible);
        let end = start.saturating_add(visible).min(row.items.len());
        heading = heading.push(
            label(
                format!("{}–{} / {}", start + 1, end, row.items.len()),
                20.0 * layout.scale,
            )
            .color(components::MUTED),
        );
    }
    if row.pinned {
        heading = heading.push(
            label("Pinned", 18.0 * layout.scale).color(components::MUTED),
        );
    }
    let row_focused = focused == Some(&full);
    if layout_row_can_open(row) {
        heading = heading.push(action(
            "Open collection",
            focus_name(&full),
            TenFootHomeMessage::Activate(full.clone()).into(),
            false,
            focused == Some(&full),
            layout.scale,
        ));
    }
    let mut content = column![container(heading).height(64.0 * layout.scale)];
    if let Some(reason) = row
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty())
    {
        content = content.push(
            container(
                label(reason.to_owned(), 20.0 * layout.scale)
                    .color(components::MUTED),
            )
            .height(30.0 * layout.scale)
            .clip(true),
        );
    }
    let body: Element<'a, UiMessage> = if layout_row_has_items(row) {
        let geometry = layout.cards(row.kind == HomeRowKind::ContinueWatching);
        let start = layout_window(state, data, row, geometry.columns);
        let end = start.saturating_add(geometry.columns).min(row.items.len());
        let cards = iced::widget::row((start..end).map(|index| {
            view_layout_card(state, data, row, index, layout, focused)
        }))
        .spacing(layout.gap);
        cards.into()
    } else {
        container(
            label(
                match row.state {
                    HomeRowState::Unavailable => "This row is unavailable.",
                    HomeRowState::Hidden => "This row is hidden.",
                    _ if row.kind == HomeRowKind::ContinueWatching => {
                        "Nothing to continue yet."
                    }
                    _ => "No titles in this row.",
                },
                24.0 * layout.scale,
            )
            .color(components::MUTED),
        )
        .height(104.0 * layout.scale)
        .style(move |_| container::Style {
            border: iced::Border {
                color: if row_focused {
                    components::PRIMARY
                } else {
                    iced::Color::TRANSPARENT
                },
                width: 3.0 * layout.scale,
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
    };
    content
        .push(body)
        .height(layout_row_height(row, layout))
        .into()
}

fn media_card<'a>(
    state: &'a State,
    rail: &HomeRail,
    index: usize,
    mut geometry: SurfaceGeometry,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    // The focus outline is outside the shared card, reserving its sharp edge
    // without expanding a row beyond the geometry used by viewport demand.
    geometry.card_width = (geometry.card_width - 8.0 * scale).max(1.0);
    geometry.card_height = (geometry.card_height - 8.0 * scale).max(1.0);
    let focus = rail.focus(index, false);
    let menu_focus = rail.focus(index, true);
    let is_focused = focused == Some(&focus) || focused == Some(&menu_focus);
    let Some(member) = rail.member(index) else {
        return frame(
            container(
                label("Loading title…", 22.0 * scale).color(components::MUTED),
            )
            .center_x(geometry.card_width)
            .center_y(geometry.card_height)
            .style(|_| container::Style {
                background: Some(components::INK.into()),
                ..Default::default()
            })
            .into(),
            is_focused,
            scale,
        );
    };
    let key = poster_key(state, rail, member);
    let summary = library_surface::card_summaries::lookup(
        state,
        member.card.media_id,
        Some(member.card.library_id),
    )
    .and_then(|c| c.summary);
    let title = summary.as_ref().map_or_else(
        || "Title information unavailable".into(),
        |s| s.title.clone(),
    );
    let metadata = summary.as_ref().map_or_else(String::new, |s| {
        if matches!(
            member.card.media_id,
            ferrex_core::player_prelude::MediaID::Series(_)
        ) {
            crate::domains::ui::home_rows::presentation::series_caption(
                s.available_seasons,
                s.number_of_seasons,
            )
        } else {
            s.year.map_or_else(String::new, |year| year.to_string())
        }
    });
    let iid = summary.as_ref().and_then(|s| s.poster_iid);
    let progress = member.watch.and_then(|watch| watch.progress);
    let primary: UiMessage = TenFootHomeMessage::Activate(focus.clone()).into();
    let play: UiMessage = TenFootHomeMessage::Play(focus.clone()).into();
    let menu_open =
        state.domains.ui.state.poster_menu_open.as_ref() == Some(&key);
    let make_poster = |width, height| {
        components::poster(
            state,
            Poster {
                media: member.card.media_id,
                iid,
                title: title.clone(),
                metadata: metadata.clone(),
                progress,
                key: key.clone(),
                width,
                height,
                skip_request: true,
                primary: primary.clone(),
                play: play.clone(),
                selected_menu: Some(
                    state.domains.ui.state.tenfoot_home.selected_menu_button,
                ),
                context_menu: true,
                native_caption: !rail.wide(),
            },
        )
    };
    let actions =
        progress_actions(state, rail, member, focus, menu_focus, focused);
    let content = if rail.wide() {
        let mut reading = column![].spacing(5.0 * scale);
        if let Some(progress) = progress {
            reading = reading.push(
                iced::widget::progress_bar(0.0..=1.0, progress)
                    .girth(4.0 * scale),
            );
        }
        reading = reading.push(actions);
        let card = LibraryCard {
            key: ItemKey(
                key.item_identity.clone().expect("Home occurrence identity"),
            ),
            media: Some(MediaKey {
                library_id: member.card.library_id,
                media_id: member.card.media_id,
            }),
            title: title.clone(),
            metadata: metadata.clone(),
            synopsis: None,
            backdrop: summary.as_ref().and_then(|s| s.backdrop_iid),
        };
        let wide = library_surface::view::wide_card_with_poster_priority(
            state,
            card,
            geometry,
            iid,
            Priority::Visible,
            reading.into(),
        );
        if menu_open {
            iced::widget::stack![
                wide,
                container(make_poster(152.0 * scale, 228.0 * scale))
                    .center_x(geometry.card_width)
                    .center_y(geometry.card_height)
            ]
            .into()
        } else {
            wide
        }
    } else {
        column![
            make_poster(geometry.card_width, geometry.card_width * 1.5),
            container(actions).height(components::poster_actions_height(scale))
        ]
        .spacing(4.0 * scale)
        .width(geometry.card_width)
        .height(geometry.card_height)
        .into()
    };
    frame(content, is_focused, scale)
}
pub fn view_tenfoot_home(state: &State) -> Element<'_, UiMessage> {
    let inner = iced::widget::responsive(move |bounds| {
        let data = HomeData::from_state(state);
        let home = &state.domains.ui.state.tenfoot_home;
        let focused = resolved_home_focus(state, &data);
        let layout = Layout::new(state, bounds.width);
        let vertical = vertical(state);
        let mut top = layout.section_gap;
        let mut rows = column![].spacing(layout.section_gap).padding(
            iced::Padding::ZERO
                .top(layout.section_gap)
                .bottom(layout.section_gap),
        );
        if let Some((message, retry)) = layout_notice(state) {
            let mut notice = row![
                container(label(message, 24.0 * layout.scale))
                    .width(Length::Fill)
                    .clip(true)
            ]
            .align_y(iced::Alignment::Center);
            if retry {
                let focus = TenFootFocusId::Layout(LayoutFocusId::Retry {
                    visit: home_layout::visit(state),
                });
                notice = notice.push(action(
                    "Retry",
                    focus_name(&focus),
                    TenFootHomeMessage::Activate(focus.clone()).into(),
                    false,
                    focused.as_ref() == Some(&focus),
                    layout.scale,
                ));
            }
            rows = rows.push(container(notice).height(64.0 * layout.scale));
            top += 64.0 * layout.scale + layout.section_gap;
        }
        if let Some(personalized) = LayoutHome::from_state(state) {
            for row in &personalized.rows {
                let height = layout_row_height(row, layout);
                let construct_target = row.kind == HomeRowKind::Channels
                    && channel_construction_ordinal(
                        state,
                        &personalized,
                        row,
                        focused.as_ref(),
                    )
                    .is_some();
                if !construct_target
                    && (top + height < vertical.start - height
                        || top > vertical.end + height)
                {
                    rows = rows.push(Space::new().height(height));
                } else {
                    rows = rows.push(view_layout_row(
                        state,
                        &personalized,
                        row,
                        layout,
                        focused.as_ref(),
                    ));
                }
                top += height + layout.section_gap;
            }
        }
        if library_surface::card_summaries::home_support(state) != Some(true) {
            let support = library_surface::card_summaries::home_support(state);
            let error =
                library_surface::card_summaries::capability_error(state);
            let message = error.unwrap_or(if support == Some(false) {
                "Library rows are unavailable on this server."
            } else {
                "Loading library rows…"
            });
            let mut notice =
                column![label(message.to_owned(), 24.0 * layout.scale)]
                    .spacing(12.0 * layout.scale);
            if error.is_some() || support == Some(false) {
                let focus = TenFootFocusId::Retry(None);
                notice = notice.push(action(
                    "Check again",
                    focus_name(&focus),
                    TenFootHomeMessage::Activate(focus.clone()).into(),
                    false,
                    focused.as_ref() == Some(&focus),
                    layout.scale,
                ));
            }
            rows = rows.push(notice);
        } else if data.rails.is_empty()
            && LayoutHome::from_state(state)
                .is_none_or(|layout| layout.rows.is_empty())
            && home_layout::snapshot(state).is_some()
        {
            rows =
                rows.push(label("No Home rows to show.", 26.0 * layout.scale));
        }
        for rail in &data.rails {
            let height = layout.height(rail.total, rail.wide());
            if top + height < vertical.start - height
                || top > vertical.end + height
            {
                rows = rows.push(Space::new().height(height));
                top += height + layout.section_gap;
                continue;
            }
            let geometry = layout.cards(rail.wide());
            let mut heading = row![
                label(rail.title.clone(), 30.0 * layout.scale),
                Space::new().width(Length::Fill)
            ]
            .align_y(iced::Alignment::Center);
            if rail.retry {
                let focus = TenFootFocusId::Retry(Some(rail.spec.key.clone()));
                heading = heading.push(action(
                    "Retry row",
                    focus_name(&focus),
                    TenFootHomeMessage::Activate(focus.clone()).into(),
                    false,
                    focused.as_ref() == Some(&focus),
                    layout.scale,
                ));
            }
            let content: Element<'_, UiMessage> = if let Some(total) =
                rail.total.filter(|n| *n > 0)
            {
                let start = row_window(home, rail, geometry.columns);
                let end = (start + geometry.columns).min(total);
                let cards = row((start..end).map(|index| {
                    media_card(state, rail, index, geometry, focused.as_ref())
                }))
                .spacing(layout.gap);
                heading = heading.push(
                    label(
                        format!("{}–{} / {total}", start + 1, end),
                        20.0 * layout.scale,
                    )
                    .color(components::MUTED),
                );
                cards.into()
            } else {
                container(
                    label(
                        if rail.retry {
                            "Titles could not be loaded."
                        } else if rail.total == Some(0) {
                            "No titles in this row."
                        } else {
                            "Loading titles…"
                        },
                        24.0 * layout.scale,
                    )
                    .color(components::MUTED),
                )
                .height(104.0 * layout.scale)
                .into()
            };
            rows = rows.push(
                column![container(heading).height(layout.header), content]
                    .height(height),
            );
            top += height + layout.section_gap;
        }
        scrollable(
            container(rows)
                .padding(
                    iced::Padding::ZERO.left(layout.inset).right(layout.inset),
                )
                .width(Length::Fill),
        )
        .id(home.scrollable_id.clone())
        .on_scroll(|viewport| TenFootHomeMessage::Scrolled(viewport).into())
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    })
    .into();
    let slots = home_rows::configured_channel_slots(state)
        .into_iter()
        .map(|slot| {
            let id = slot.widget_id();
            (slot, id)
        })
        .collect();
    home_rows::observe_channel_slots(state, slots, inner)
}
/// A moving viewport never restricts the logical navigation range.
pub fn bounded_window_start(
    current: usize,
    focused: Option<usize>,
    total: usize,
    visible: usize,
) -> usize {
    let visible = visible.max(1);
    let mut start = current.min(total.saturating_sub(visible));
    if let Some(index) = focused.map(|index| index.min(total.saturating_sub(1)))
    {
        if index < start {
            start = index;
        } else if index >= start + visible {
            start = index + 1 - visible;
        }
    }
    start.min(total.saturating_sub(visible))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::{
        api::types::{
            catalog_indices::CatalogIndexEntry, home_rows::HomeRowKey,
        },
        player_prelude::{LibraryId, MediaID, MovieID, SeriesID},
    };
    use uuid::Uuid;

    async fn home_layout_output(result: DomainUpdateResult) -> UiMessage {
        use futures::StreamExt;
        let mut stream = iced_runtime::task::into_stream(result.task)
            .expect("leaf command produces its actual task output");
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Ui(message)) =
                action
            {
                return message;
            }
        }
        panic!("leaf command did not emit a UI action");
    }

    fn dispatch_layout_output(state: &mut State, message: UiMessage) {
        let UiMessage::Library(LibraryUiMessage::HomeAction(action)) = message
        else {
            panic!("leaf must use the qualified canonical Home actor");
        };
        assert!(matches!(action, actions::Message::StartLayout(_)));
        // Enter the actual owner synchronously, without executing the subsequent
        // selected-reference network task or any playback/mutation operation.
        drop(actions::update(state, action));
    }

    #[tokio::test]
    async fn home_layout_header_roundtrip_keeps_offscreen_item_window_and_admits_leaf_action()
     {
        let mut state = home_layout::tests::fixture().await;
        state.window_size.width = 1_280.0;
        state.window_size.height = 720.0;
        home_layout::tests::mutate_projection(&mut state, |wire| {
            let row = &mut wire.rows[0];
            row.items = (0..16)
                .map(|index| {
                    DiscoveryItem::new(
                        MediaID::Movie(MovieID(Uuid::from_u128(200 + index))),
                        format!("Collection item {index}"),
                    )
                })
                .collect();
        });
        let (selected, row_key, ordinal) = {
            let data = LayoutHome::from_state(&state).unwrap();
            let row = data.rows[0];
            let ordinal = row.items.len() - 2;
            let focus = data.focus(row, ordinal, false);
            assert!(
                layout_primary(&state, &focus).is_some(),
                "real factory admits this displayed item"
            );
            (focus, row.row_key.clone(), ordinal)
        };
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Focus(TenFootFocusId::Layout(selected.clone())),
        ));
        let window =
            state.domains.ui.state.tenfoot_home.layout_windows[&row_key];
        assert!(
            window > 0,
            "selected item actually moves the horizontal window"
        );
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Up),
        ));
        assert!(matches!(&state.domains.ui.state.tenfoot_home.focus_id,
            Some(TenFootFocusId::Layout(LayoutFocusId::Row { row_key: selected_row, .. })) if *selected_row == row_key));
        assert_eq!(
            state.domains.ui.state.tenfoot_home.layout_remembered[&row_key],
            ordinal
        );
        assert_eq!(
            state.domains.ui.state.tenfoot_home.layout_windows[&row_key],
            window
        );
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Down),
        ));
        assert_eq!(
            state.domains.ui.state.tenfoot_home.focus_id,
            Some(TenFootFocusId::Layout(selected))
        );
        assert_eq!(
            state.domains.ui.state.tenfoot_home.layout_windows[&row_key],
            window
        );
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::ActivateFocused,
        );
        let command = home_layout_output(result).await;
        dispatch_layout_output(&mut state, command);
        assert!(
            state.domains.ui.state.home_rows.actions.has_pending_read(),
            "OK through the leaf must enter the real owner, not refuse every poster key"
        );
    }

    #[tokio::test]
    async fn home_layout_refresh_without_secondary_recovers_primary_and_ok_is_admitted()
     {
        let mut state = home_layout::tests::fixture().await;
        let visit = home_layout::visit(&state);
        let menu_focus = {
            let data = LayoutHome::from_state(&state).unwrap();
            let row = data.rows[0];
            let focus = data.focus(row, row.items.len() - 1, true);
            assert_eq!(
                layout_secondary(&state, &focus),
                Some(true),
                "the original supplied Series action has a complete real menu"
            );
            focus
        };
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Focus(TenFootFocusId::Layout(
                menu_focus.clone(),
            )),
        ));
        home_layout::tests::mutate_projection(&mut state, |wire| {
            wire.layout_revision += 1;
            let item = wire.rows[0].items.last_mut().unwrap();
            item.playback = None;
            item.watch = None;
        });
        assert_eq!(home_layout::visit(&state), visit);
        let primary = {
            let data = LayoutHome::from_state(&state).unwrap();
            let row = data.rows[0];
            data.focus(row, row.items.len() - 1, false)
        };
        assert_ne!(primary, menu_focus);
        assert_eq!(layout_secondary(&state, &primary), None);
        assert_eq!(
            resolved_home_focus(&state, &HomeData::from_state(&state)),
            Some(TenFootFocusId::Layout(primary))
        );
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::ActivateFocused,
        );
        let command = home_layout_output(result).await;
        dispatch_layout_output(&mut state, command);
        assert!(
            state.domains.ui.state.home_rows.actions.has_pending_read(),
            "recovered OK must execute its admitted primary instead of targeting an absent secondary"
        );
    }

    #[tokio::test]
    async fn home_layout_delayed_pointer_keeps_rendered_target_and_fresh_click_is_admitted()
     {
        use ferrex_core::api::types::discovery::DiscoveryMediaType;
        let mut state = home_layout::tests::fixture().await;
        home_layout::tests::mutate_projection(&mut state, |wire| {
            wire.rows[0].kind = HomeRowKind::ContinueWatching;
            wire.rows[0].collection_id = None;
        });
        let focus = {
            let data = LayoutHome::from_state(&state).unwrap();
            let row = data.rows[0];
            data.focus(row, row.items.len() - 1, false)
        };
        // This is the same primary-factory message used by the rendered card.
        let rendered = layout_primary(&state, &focus)
            .expect("supplied exact Play target admitted");
        let key = if let LayoutFocusId::Item { occurrence, .. } = &focus {
            occurrence.clone()
        } else {
            panic!("expected actual occurrence");
        };
        let visit = home_layout::visit(&state);
        let generation = home_layout::generation(&state);
        let prior = home_layout::occurrence(&state, &key)
            .unwrap()
            .playback
            .unwrap();
        assert_eq!(prior.target_media_type, DiscoveryMediaType::Episode);
        home_layout::tests::mutate_projection(&mut state, |wire| {
            let playback = wire.rows[0]
                .items
                .last_mut()
                .unwrap()
                .playback
                .as_mut()
                .unwrap();
            playback.target_media_id = Uuid::from_u128(22);
        });
        assert_eq!(home_layout::visit(&state), visit);
        assert_eq!(home_layout::generation(&state), generation);
        assert_eq!(home_layout::snapshot(&state).unwrap().key, key.snapshot);
        assert_eq!(
            home_layout::occurrence(&state, &key).unwrap().media_id,
            key.media_id
        );
        assert_ne!(
            home_layout::occurrence(&state, &key)
                .unwrap()
                .playback
                .unwrap(),
            prior
        );
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::LayoutCommand(
                focus.clone(),
                Box::new(rendered),
            ),
        );
        let command = home_layout_output(result).await;
        dispatch_layout_output(&mut state, command);
        assert!(
            !state.domains.ui.state.home_rows.actions.has_pending_read(),
            "a delayed pointer command must not rebuild against a same-key changed target"
        );
        let fresh = layout_primary(&state, &focus)
            .expect("current target remains available");
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::LayoutCommand(focus, Box::new(fresh)),
        );
        let command = home_layout_output(result).await;
        dispatch_layout_output(&mut state, command);
        assert!(
            state.domains.ui.state.home_rows.actions.has_pending_read(),
            "fresh render-time command must enter the real actor after the stale one is refused"
        );
    }

    #[test]
    fn home_layout_refresh_keeps_typed_duplicate_neighbor_then_clamps_removed_title()
     {
        let movie = MediaID::Movie(MovieID(Uuid::from_u128(42)));
        let series = MediaID::Series(SeriesID(Uuid::from_u128(42)));
        let other = MediaID::Movie(MovieID(Uuid::from_u128(43)));
        let items = vec![
            DiscoveryItem::new(movie, "First occurrence"),
            DiscoveryItem::new(series, "Same UUID, another media kind"),
            DiscoveryItem::new(other, "Another title"),
            DiscoveryItem::new(movie, "Second occurrence"),
        ];
        assert_eq!(layout_recovered_index(&items, Some(movie), 4, 0), 3);
        assert_eq!(layout_recovered_index(&items, Some(series), 4, 0), 1);
        let removed = vec![items[1].clone(), items[2].clone()];
        assert_eq!(layout_recovered_index(&removed, Some(movie), 3, 3), 1);
        assert_eq!(layout_recovered_index(&[], Some(movie), 3, 3), 0);
    }

    #[test]
    fn home_layout_poster_slots_keep_duplicate_type_and_visit_identity() {
        let snapshot = home_layout::SnapshotKey {
            account_id: Uuid::from_u128(1),
            server_id: Uuid::from_u128(2),
            policy_revision: 3,
            corpus_revision: 4,
            layout_revision: 5,
            catalog_revision: "catalog-6".into(),
        };
        let first = home_layout::OccurrenceKey {
            snapshot,
            row_key: "collection-row".into(),
            ordinal: 0,
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(42))),
        };
        let mut duplicate = first.clone();
        duplicate.ordinal = 1;
        let mut another_kind = first.clone();
        another_kind.media_id = MediaID::Series(SeriesID(Uuid::from_u128(42)));
        let visit = Uuid::from_u128(7);
        let keys = [
            layout_poster_key(visit, &first),
            layout_poster_key(visit, &duplicate),
            layout_poster_key(visit, &another_kind),
            layout_poster_key(Uuid::from_u128(8), &first),
        ];
        let mut slots = HashMap::new();
        for (index, key) in keys.iter().enumerate() {
            slots.insert(key.clone(), index);
        }
        assert_eq!(slots.len(), 4);
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(key.media_id, Uuid::from_u128(42));
            assert_eq!(slots.get(key), Some(&index));
        }
    }

    fn rail(total: usize, members: &[(usize, MediaID)]) -> HomeRail {
        HomeRail {
            spec: RowSpec {
                key: RowKey {
                    carousel: CarouselKey::Custom("ContinueWatching"),
                    query: "home-v1".into(),
                },
                title: "Continue Watching",
                wire: HomeRowKey::ContinueWatching,
                query: None,
            },
            title: "Continue Watching".into(),
            total: Some(total),
            retry: false,
            members: members
                .iter()
                .map(|(index, media)| {
                    (
                        *index,
                        Member {
                            card: CatalogIndexEntry {
                                library_id: LibraryId(Uuid::from_u128(1)),
                                media_id: *media,
                            },
                            watch: None,
                            playback: None,
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn logical_navigation_crosses_unloaded_members_then_resolves_typed_identity()
     {
        let movie = MediaID::Movie(MovieID(Uuid::from_u128(2)));
        let initial = rail(100, &[(3, movie)]);
        let data = HomeData {
            rails: vec![initial.clone()],
        };
        let mut home = TenFootHomeState::new();
        home.focus_id = Some(initial.focus(3, false));
        home.remembered.insert(initial.spec.key.clone(), 3);
        let next = data.move_focus(&home, SpatialDirection::Right).unwrap();
        assert_eq!(next, initial.focus(4, false));
        assert!(matches!(
            next.row_card().unwrap().1,
            TenFootCardId::Pending(4)
        ));
        home.focus_id = Some(next);
        home.remembered.insert(initial.spec.key.clone(), 4);
        let arrived =
            rail(100, &[(4, MediaID::Series(SeriesID(Uuid::from_u128(2))))]);
        assert_eq!(
            home.resolved_focus(&HomeData {
                rails: vec![arrived.clone()]
            }),
            Some(arrived.focus(4, false))
        );
        assert_eq!(bounded_window_start(0, Some(31), 100, 4), 28);
    }

    #[test]
    fn refresh_restores_member_identity_and_removal_uses_same_row_neighbor() {
        let a = MediaID::Movie(MovieID(Uuid::from_u128(2)));
        let b = MediaID::Movie(MovieID(Uuid::from_u128(3)));
        let initial = rail(5, &[(3, a)]);
        let mut home = TenFootHomeState::new();
        home.focus_id = Some(initial.focus(3, true));
        home.remembered.insert(initial.spec.key.clone(), 3);
        let reordered = rail(5, &[(1, a), (3, b)]);
        assert_eq!(
            home.resolved_focus(&HomeData {
                rails: vec![reordered.clone()]
            }),
            Some(reordered.focus(1, true))
        );
        let removed = rail(3, &[(2, b)]);
        assert_eq!(
            home.resolved_focus(&HomeData {
                rails: vec![removed.clone()]
            }),
            Some(removed.focus(2, true))
        );
        let data = HomeData {
            rails: vec![removed],
        };
        home.focus_id = Some(data.rails[0].focus(2, false));
        assert_eq!(data.move_focus(&home, SpatialDirection::Up), None);
    }

    #[tokio::test]
    async fn completion_home_retry_is_reachable_with_retained_or_empty_members()
    {
        let movie = MediaID::Movie(MovieID(Uuid::from_u128(2)));
        let mut failed = rail(5, &[(3, movie)]);
        failed.retry = true;
        let data = HomeData {
            rails: vec![failed.clone()],
        };
        let mut home = TenFootHomeState::new();
        home.focus_id = Some(failed.focus(3, false));
        home.remembered.insert(failed.spec.key.clone(), 3);
        let retry = TenFootFocusId::Retry(Some(failed.spec.key.clone()));
        assert_eq!(
            data.move_focus(&home, SpatialDirection::Up),
            Some(retry.clone())
        );
        home.focus_id = Some(retry.clone());
        assert_eq!(
            data.move_focus(&home, SpatialDirection::Down),
            Some(failed.focus(3, false))
        );
        let state = State::new("http://127.0.0.1:9".into());
        assert!(
            matches!(activate(&state, &data, &retry), Some(UiMessage::Library(LibraryUiMessage::HomeRows(runtime::Message::Retry(Some(key))))) if key == failed.spec.key)
        );

        failed.total = Some(0);
        failed.members.clear();
        let empty = HomeData {
            rails: vec![failed],
        };
        home.focus_id = None;
        assert_eq!(home.resolved_focus(&empty), Some(retry));
    }

    #[test]
    fn completion_home_capability_recovery_leaves_the_global_retry_focus() {
        let ready =
            rail(1, &[(0, MediaID::Movie(MovieID(Uuid::from_u128(2))))]);
        let mut home = TenFootHomeState::new();
        home.focus_id = Some(TenFootFocusId::Retry(None));
        assert_eq!(
            home.resolved_focus(&HomeData {
                rails: vec![ready.clone()]
            }),
            Some(ready.focus(0, false))
        );
    }
}
