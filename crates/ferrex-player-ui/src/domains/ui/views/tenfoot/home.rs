//! Library-stage Home over the ordinary authorized row service. Logical row
//! positions are separate from the bounded member/image window currently held.
use super::components::measure::{self, LayoutWitness};
use super::components::{self, Poster, action, label};
use crate::{
    common::{
        focus::SpatialDirection,
        input_focus,
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        home_rows::{
            self, ChannelAction, ChannelKey, ChannelSlot,
            actions::{self, Action},
            channel_card,
            runtime::{self, layout as home_layout},
        },
        library_ui::LibraryUiMessage,
        menu::{MenuButton, PosterMenuMessage},
        messages::UiMessage,
        shell_ui::{Scope, UiShellMessage, tenfoot::leaving},
        tabs::{TabId, TabState},
        types::ViewState,
        views::library_surface::{self, SurfaceGeometry},
        widgets::keyboard_action::couch_action,
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::{
    api::types::{
        collections::CollectionId,
        discovery::DiscoveryItem,
        home::{HomeRow, HomeRowKind, HomeRowSource, HomeRowState},
    },
    player_prelude::Priority,
};
use ferrex_player_kit::word;
use iced::{
    Element, Length, Task,
    widget::{Space, column, container, operation::scroll_to, row, scrollable},
};
use std::{collections::HashMap, ops::Range};
use uuid::Uuid;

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
    SeeAll {
        visit: Uuid,
        snapshot: home_layout::SnapshotKey,
        row_key: String,
        collection: CollectionId,
    },
    Info {
        visit: Uuid,
        snapshot: home_layout::SnapshotKey,
        row_key: String,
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
        let mut rows = snapshot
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
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| row.position);
        Some(Self {
            snapshot,
            visit: home_layout::visit(state),
            rows,
            channels: home_rows::runtime::channels::slots(state),
        })
    }
    fn row(&self, key: &str) -> Option<&'a HomeRow> {
        self.rows.iter().copied().find(|row| row.row_key == key)
    }
    fn channel_count(&self, row: &HomeRow) -> usize {
        if row.state == HomeRowState::Unavailable {
            return 0;
        }
        self.channels
            .iter()
            .filter(|slot| slot.row_key() == row.row_key)
            .count()
    }
    fn total(&self, row: &HomeRow) -> usize {
        self.channel_count(row)
            + if layout_row_has_items(row) {
                row.items.len()
            } else {
                0
            }
    }
    // Keep the terminal action outside the server's media/channel order.
    // It has a place in the viewport but no image, counter or poster menu.
    fn slots(&self, row: &HomeRow) -> usize {
        self.total(row) + usize::from(end_collection(row).is_some())
    }
    fn order(&self, row: &HomeRow) -> home_rows::presentation::RowOrder<'_> {
        home_rows::presentation::RowOrder::from_slot(self.channels.iter().find(
            |slot| {
                slot.row_key() == row.row_key
                    && row.state != HomeRowState::Unavailable
            },
        ))
    }
    fn ordinal(&self, focus: &LayoutFocusId) -> Option<usize> {
        match focus {
            LayoutFocusId::Channel { .. } => {
                Some(self.channel_slot(focus)?.display_index())
            }
            LayoutFocusId::Item { occurrence, .. } => Some(
                self.order(self.row(&occurrence.row_key)?)
                    .media_index(occurrence.ordinal),
            ),
            LayoutFocusId::SeeAll { .. } => {
                Some(self.total(self.exact_row(focus)?))
            }
            _ => Some(0),
        }
    }
    fn focus(&self, row: &HomeRow, index: usize, menu: bool) -> LayoutFocusId {
        let total = self.total(row);
        if index >= total
            && let Some(collection) = end_collection(row)
        {
            return LayoutFocusId::SeeAll {
                visit: self.visit,
                snapshot: self.snapshot.key.clone(),
                row_key: row.row_key.clone(),
                collection,
            };
        }
        let index = index.min(total.saturating_sub(1));
        use home_rows::presentation::RowMember;
        let member = self.order(row).member(index);
        if let RowMember::Channel(ordinal) = member
            && let Some(slot) = self
                .channels
                .iter()
                .filter(|slot| slot.row_key() == row.row_key)
                .nth(ordinal)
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
            && let RowMember::Media(ordinal) = member
            && let Some((occurrence, _)) =
                self.snapshot.occurrences(row).nth(ordinal)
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
            LayoutFocusId::SeeAll {
                visit,
                snapshot,
                row_key,
                collection,
            } if *visit == self.visit && *snapshot == self.snapshot.key => self
                .row(row_key)
                .filter(|row| end_collection(row) == Some(*collection)),
            LayoutFocusId::Info {
                visit,
                snapshot,
                row_key,
            }
            | LayoutFocusId::Row {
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

fn layout_row_has_info(row: &HomeRow) -> bool {
    row.reason
        .as_deref()
        .is_some_and(|reason| !reason.trim().is_empty())
}

fn row_header_focus(data: &LayoutHome<'_>, row: &HomeRow) -> LayoutFocusId {
    if layout_row_has_info(row) {
        LayoutFocusId::Info {
            visit: data.visit,
            snapshot: data.snapshot.key.clone(),
            row_key: row.row_key.clone(),
        }
    } else {
        LayoutFocusId::Row {
            visit: data.visit,
            snapshot: data.snapshot.key.clone(),
            row_key: row.row_key.clone(),
        }
    }
}

fn layout_row_can_open(row: &HomeRow) -> bool {
    row.collection_id.is_some()
        && matches!(row.state, HomeRowState::Ready | HomeRowState::Empty)
}

fn end_collection(row: &HomeRow) -> Option<CollectionId> {
    row.collection_id.filter(|_| {
        row.kind != HomeRowKind::Channels && layout_row_has_items(row)
    })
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

fn layout_row_has_targets(data: &LayoutHome<'_>, row: &HomeRow) -> bool {
    data.total(row) > 0
}

fn layout_notice(state: &State) -> Option<(&'static str, bool)> {
    if !ContentTaskAuthority::capture(state).is_some_and(|authority| {
        authority.is_current(state) && authority.snapshot.is_some()
    }) {
        return Some(("Home access is unavailable.", false));
    }
    if home_layout::snapshot(state).is_some() {
        // A refresh never adds a shelf above the titles.
        return None;
    }
    if runtime::controller(state).layout.error.is_some() {
        Some(("Home could not be loaded.", true))
    } else {
        Some(("Loading Home rows…", false))
    }
}

fn layout_row_height(state: &State, row: &HomeRow, layout: Layout) -> f32 {
    if let Some((key, heights)) =
        &state.domains.ui.state.tenfoot_home.row_heights
        && Some(key) == HomeLayoutKey::capture(state).as_ref()
        && let Some(height) = heights.get(&row.row_key)
    {
        return *height;
    }
    minimum_shelf_height(state, row, layout)
}

fn minimum_shelf_height(state: &State, row: &HomeRow, layout: Layout) -> f32 {
    52.0 * layout.scale
        + if row.kind == HomeRowKind::Channels
            && runtime::channels::slot_count(state, &row.row_key) > 0
        {
            328.0 * layout.scale + 8.0 * layout.scale
        } else if layout_row_has_items(row)
            || runtime::channels::slot_count(state, &row.row_key) > 0
        {
            layout
                .cards(row.kind == HomeRowKind::ContinueWatching)
                .card_height
                + 8.0 * layout.scale
        } else {
            104.0 * layout.scale
        }
}

fn layout_remembered(
    home: &TenFootHomeState,
    data: &LayoutHome<'_>,
    row: &HomeRow,
) -> usize {
    if home.layout_visit == Some(data.visit) {
        if let Some(id) = home.channel_remembered.get(&row.row_key) {
            if let Some(slot) = data.channels.iter().find(|slot| {
                slot.row_key() == row.row_key && slot.channel_id() == *id
            }) {
                return slot.display_index();
            }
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
                LayoutFocusId::Info { .. } if !layout_row_has_info(row) => {
                    return Some(data.focus(
                        row,
                        layout_remembered(home, &data, row),
                        false,
                    ));
                }
                LayoutFocusId::Item {
                    occurrence,
                    menu: true,
                    ..
                } if layout_secondary(state, previous).is_none()
                    && layout_primary(state, previous).is_some() =>
                {
                    // A pending qualified read temporarily disables every
                    // command. Retain its actual caller until a replacement
                    // primary is available; this is not a removed secondary.
                    return Some(data.focus(
                        row,
                        data.order(row).media_index(occurrence.ordinal),
                        false,
                    ));
                }
                LayoutFocusId::Row { .. }
                    if layout_row_has_targets(&data, row)
                        && row.kind != HomeRowKind::Channels
                        && !layout_row_can_open(row) =>
                {
                    return Some(data.focus(
                        row,
                        layout_remembered(home, &data, row),
                        false,
                    ));
                }
                _ => return Some(previous.clone()),
            }
        }
        if let LayoutFocusId::SeeAll {
            visit: old,
            collection,
            row_key,
            ..
        } = previous
            && *old == visit
            && let Some(row) = data.row(row_key)
        {
            let last = data.total(row);
            let same = end_collection(row) == Some(*collection);
            return Some(data.focus(
                row,
                if same { last } else { last.saturating_sub(1) },
                false,
            ));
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
                && (layout_row_can_open(row)
                    || !layout_row_has_targets(&data, row))
            {
                return Some(LayoutFocusId::Row {
                    visit,
                    snapshot: data.snapshot.key.clone(),
                    row_key: row.row_key.clone(),
                });
            }
            let remembered = layout_remembered(home, &data, row);
            let order = data.order(row);
            let fallback = match order.member(remembered) {
                home_rows::presentation::RowMember::Media(index) => index,
                home_rows::presentation::RowMember::Channel(_) => ordinal,
            };
            let index =
                layout_recovered_index(&row.items, media, ordinal, fallback);
            let logical_index = if media.is_some() && !row.items.is_empty() {
                order.media_index(index)
            } else {
                remembered
            };
            let candidate = data.focus(
                row,
                logical_index,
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
                    data.focus(row, logical_index, false)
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
                layout_remembered(home, &data, row),
                false,
            ));
        }
    }
    if layout_notice(state).is_some_and(|(_, retry)| retry) {
        return Some(LayoutFocusId::Retry { visit });
    }
    let row = *data.rows.first()?;
    Some(data.focus(row, layout_remembered(home, &data, row), false))
}

fn resolved_home_focus(state: &State) -> Option<TenFootFocusId> {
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
    let current = home.focus_id.as_ref().map(|focus| {
        let TenFootFocusId::Layout(focus) = focus;
        focus
    });
    layout_resolved_focus(state, current).map(TenFootFocusId::Layout)
}

fn move_home_focus(
    state: &State,
    direction: SpatialDirection,
) -> Option<TenFootFocusId> {
    let home = &state.domains.ui.state.tenfoot_home;
    let current = resolved_home_focus(state)?;
    if let TenFootFocusId::Layout(focus) = &current {
        let data = LayoutHome::from_state(state);
        if let LayoutFocusId::Retry { .. } = focus {
            return match direction {
                SpatialDirection::Up => None,
                SpatialDirection::Down => data.as_ref().and_then(|data| {
                    data.rows.first().map(|row| {
                        TenFootFocusId::Layout(data.focus(
                            row,
                            layout_remembered(home, &data, row),
                            false,
                        ))
                    })
                }),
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
            let index = slot.display_index();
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
                    if *action == ChannelAction::Open
                        && layout_row_has_info(row) =>
                {
                    return Some(TenFootFocusId::Layout(row_header_focus(
                        &data, row,
                    )));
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
                    return Some(TenFootFocusId::Layout(
                        data.focus(
                            row,
                            data.order(row)
                                .media_index(occurrence.ordinal)
                                .saturating_sub(1),
                            *menu,
                        ),
                    ));
                }
                SpatialDirection::Right => {
                    return Some(TenFootFocusId::Layout(
                        data.focus(
                            row,
                            data.order(row)
                                .media_index(occurrence.ordinal)
                                .saturating_add(1),
                            *menu,
                        ),
                    ));
                }
                SpatialDirection::Down
                    if !menu && layout_secondary(state, focus).is_some() =>
                {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        data.order(row).media_index(occurrence.ordinal),
                        true,
                    )));
                }
                SpatialDirection::Up if *menu => {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        data.order(row).media_index(occurrence.ordinal),
                        false,
                    )));
                }
                SpatialDirection::Up
                    if layout_row_can_open(row) || layout_row_has_info(row) =>
                {
                    return Some(TenFootFocusId::Layout(row_header_focus(
                        &data, row,
                    )));
                }
                _ => {}
            }
        }
        if matches!(focus, LayoutFocusId::SeeAll { .. }) {
            match direction {
                SpatialDirection::Left => {
                    return Some(TenFootFocusId::Layout(data.focus(
                        row,
                        data.total(row).saturating_sub(1),
                        false,
                    )));
                }
                SpatialDirection::Right => return Some(current),
                SpatialDirection::Up => {
                    return Some(TenFootFocusId::Layout(row_header_focus(
                        &data, row,
                    )));
                }
                SpatialDirection::Down => {}
            }
        }
        if matches!(focus, LayoutFocusId::Info { .. })
            && direction == SpatialDirection::Right
            && layout_row_can_open(row)
        {
            return Some(TenFootFocusId::Layout(LayoutFocusId::Row {
                visit: data.visit,
                snapshot: data.snapshot.key.clone(),
                row_key: row.row_key.clone(),
            }));
        }
        if matches!(focus, LayoutFocusId::Row { .. })
            && direction == SpatialDirection::Left
            && layout_row_has_info(row)
        {
            return Some(TenFootFocusId::Layout(row_header_focus(&data, row)));
        }
        if matches!(
            focus,
            LayoutFocusId::Row { .. } | LayoutFocusId::Info { .. }
        ) && direction == SpatialDirection::Down
            && layout_row_has_targets(&data, row)
        {
            return Some(TenFootFocusId::Layout(data.focus(
                row,
                layout_remembered(home, &data, row),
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
            SpatialDirection::Down => return None,
            _ => return Some(current),
        }?;
        let row = data.rows[next];
        return Some(TenFootFocusId::Layout(data.focus(
            row,
            layout_remembered(home, &data, row),
            false,
        )));
    }
    None
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TenFootFocusId {
    Layout(LayoutFocusId),
}
#[derive(Debug, Clone)]
struct TenFootPosterMenuOrigin {
    focus: TenFootFocusId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeLayoutKey {
    visit: Uuid,
    snapshot: home_layout::SnapshotKey,
    width: u32,
    height: u32,
    scale: u32,
    continue_channels: Vec<Uuid>,
    row_info: Option<LayoutFocusId>,
}
impl HomeLayoutKey {
    fn capture(state: &State) -> Option<Self> {
        Some(Self {
            visit: home_layout::visit(state),
            snapshot: home_layout::snapshot(state)?.key.clone(),
            width: state.window_size.width.to_bits(),
            height: state.window_size.height.to_bits(),
            scale: state.domains.ui.state.size_provider.scale.to_bits(),
            row_info: state.domains.ui.state.tenfoot_home.row_info.clone(),
            continue_channels: home_layout::snapshot(state)?
                .wire()
                .continue_channel_ids
                .clone(),
        })
    }
}
#[derive(Debug, Clone)]
pub struct TenFootHomeState {
    pub focus_id: Option<TenFootFocusId>,
    pub scrollable_id: iced::widget::Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
    poster_menu_origin: Option<TenFootPosterMenuOrigin>,
    row_info: Option<LayoutFocusId>,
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
    /// Native row sizes for this exact snapshot and viewport; no focus or
    /// scroll authority is stored here.
    row_heights: Option<(HomeLayoutKey, HashMap<String, f32>)>,
}
impl Default for TenFootHomeState {
    fn default() -> Self {
        Self {
            focus_id: None,
            scrollable_id: iced::widget::Id::unique(),
            scroll_y: 0.0,
            viewport_height: 0.0,
            poster_menu_origin: None,
            row_info: None,
            selected_menu_button: MenuButton::Play,
            layout_visit: None,
            layout_windows: HashMap::new(),
            layout_remembered: HashMap::new(),
            layout_row_ordinal: 0,
            channel_remembered: HashMap::new(),
            channel_offsets: HashMap::new(),
            channel_construction: None,
            row_heights: None,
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
    pub fn reset_poster_menu_selection(&mut self, initial: MenuButton) {
        self.selected_menu_button = initial;
    }
    fn move_poster_menu_selection(
        &mut self,
        direction: SpatialDirection,
        unavailable: crate::domains::ui::menu::Unavailable,
    ) {
        let mut button = self.selected_menu_button;
        for _ in MenuButton::TENFOOT_ACTIONS {
            button = match direction {
                SpatialDirection::Up => button.previous_tenfoot_action(),
                SpatialDirection::Down => button.next_tenfoot_action(),
                _ => return,
            };
            if unavailable.allows(button) {
                self.selected_menu_button = button;
                return;
            }
        }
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
    ToggleRowInfo(LayoutFocusId),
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
    RowMeasured {
        key: HomeLayoutKey,
        row_key: String,
        height: f32,
        witness: LayoutWitness,
    },
    LayoutReady {
        focus: TenFootFocusId,
        witness: LayoutWitness,
    },
    Revealed {
        focus: TenFootFocusId,
        witness: LayoutWitness,
        measurement: input_focus::RevealMeasurement,
    },
}
impl From<TenFootHomeMessage> for UiMessage {
    fn from(message: TenFootHomeMessage) -> Self {
        UiMessage::TenFootHome(message)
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
            let capacity = components::content_height(state);
            let row_budget = if capacity >= 620.0 * scale {
                capacity / 2.0
            } else {
                capacity
            };
            let card_budget = (row_budget - 76.0 * scale).max(1.0);
            let card_height = if wide {
                ((card_width * 0.41).clamp(130.0 * scale, 220.0 * scale)
                    + 168.0 * scale)
                    .min(card_budget)
            } else {
                components::portrait_card_height(card_width, scale)
                    .min(card_budget)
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
            section_gap: 16.0 * scale,
            header: 52.0 * scale,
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
    let focused = home
        .channel_construction
        .as_ref()
        .filter(|slot| slot.row_key() == row.row_key)
        .map(ChannelSlot::display_index)
        .or_else(|| {
            focus
                .as_ref()
                .filter(|focus| {
                    data.exact_row(focus).is_some_and(|candidate| {
                        candidate.row_key == row.row_key
                    })
                })
                .and_then(|focus| data.ordinal(focus))
        });
    bounded_window_start(old, focused, data.slots(row), visible)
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
    let layout = Layout::new(state, super::content_width(state));
    let vertical = vertical(state);
    let mut top = layout.section_gap;
    let mut demands = Vec::new();
    for row in &data.rows {
        let height = layout_row_height(state, row, layout);
        if layout_row_has_items(row)
            && top + height >= vertical.start - height
            && top <= vertical.end + height
        {
            let wide = row.kind == HomeRowKind::ContinueWatching;
            let visible = layout.cards(wide).columns;
            let start = layout_window(state, &data, row, visible);
            let end = start.saturating_add(visible).min(data.total(row));
            let order = data.order(row);
            let visible_row =
                top + height >= vertical.start && top <= vertical.end;
            for (occurrence, _) in data.snapshot.occurrences(row) {
                let display = order.media_index(occurrence.ordinal);
                if display < start.saturating_sub(1) || display > end {
                    continue;
                }
                let priority = if visible_row && (start..end).contains(&display)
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

/// Boundaries include the gap after each shelf so the scroll offset and clip
/// end use the same coordinates as the real scroll content.
fn shelf_edges(
    state: &State,
    layout: Layout,
    data: &LayoutHome<'_>,
) -> Vec<f32> {
    let mut edges = vec![0.0];
    let mut top = layout.section_gap;
    for row in &data.rows {
        top += layout_row_height(state, row, layout) + layout.section_gap;
        edges.push(top);
    }
    edges
}

fn fitted_end(edges: &[f32], start: f32, height: f32) -> Option<f32> {
    edges
        .iter()
        .copied()
        .rev()
        .find(|end| *end > start && *end <= start + height)
}

fn shelf_offset(
    state: &State,
    focus: &LayoutFocusId,
    viewport: f32,
) -> Option<f32> {
    let data = LayoutHome::from_state(state)?;
    let row = data.exact_row(focus)?;
    let index = data
        .rows
        .iter()
        .position(|candidate| candidate.row_key == row.row_key)?;
    let edges = shelf_edges(
        state,
        Layout::new(state, super::content_width(state)),
        &data,
    );
    let (top, bottom) = (edges[index], edges[index + 1]);
    if bottom - top > viewport {
        return None;
    }
    let current = state.domains.ui.state.tenfoot_home.scroll_y;
    if index == 0 && bottom <= viewport {
        return Some(0.0);
    }
    let earliest = edges
        .iter()
        .copied()
        .find(|edge| bottom - edge <= viewport)
        .unwrap_or(top);
    Some(
        edges
            .iter()
            .copied()
            .rev()
            .find(|edge| edge.floor() <= current + 0.5)
            .unwrap_or(0.0)
            .clamp(earliest, top)
            .floor(),
    )
}

pub(crate) fn back_to_top(state: &mut State) -> Task<DomainMessage> {
    home_rows::runtime::channels::cancel_return_focus(state);
    let start = reveal_page_start(state).unwrap_or_else(Task::none);
    let focus = layout_resolved_focus(state, None)
        .map_or_else(Task::none, |first| {
            set_layout_focus(state, first).map(DomainMessage::Ui)
        });
    Task::batch([start, focus])
}

pub(crate) fn reveal_page_start(
    state: &mut State,
) -> Option<Task<DomainMessage>> {
    let home = &mut state.domains.ui.state.tenfoot_home;
    if home.scroll_y <= 0.0 {
        return None;
    }
    home.scroll_y = 0.0;
    let id = home.scrollable_id.clone();
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        tab.focus.scroll_y = 0.0;
    }
    Some(scroll_to(id, scrollable::AbsoluteOffset { x: 0.0, y: 0.0 }))
}

fn set_layout_focus(
    state: &mut State,
    focus: LayoutFocusId,
) -> Task<UiMessage> {
    let layout = Layout::new(state, super::content_width(state));
    let native = (!matches!(focus, LayoutFocusId::Channel { .. }))
        .then(|| TenFootFocusId::Layout(focus.clone()));
    let remember_item = matches!(
        focus,
        LayoutFocusId::Item { .. }
            | LayoutFocusId::Channel { .. }
            | LayoutFocusId::SeeAll { .. }
    );
    let channel = match &focus {
        LayoutFocusId::Channel {
            row_key,
            channel_id,
            ..
        } => Some((row_key.clone(), *channel_id)),
        _ => None,
    };
    let channel_scrollable = LayoutHome::from_state(state).and_then(|data| {
        data.channel_slot(&focus).map(ChannelSlot::scrollable_id)
    });
    let channel_shelf =
        channel.as_ref().is_some_and(|(row, _)| row == "channels");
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
            let ordinal = data.ordinal(&focus)?;
            let row_index = data
                .rows
                .iter()
                .position(|candidate| candidate.row_key == row.row_key)?;
            let top = layout.section_gap
                + data
                    .rows
                    .iter()
                    .take(row_index)
                    .map(|row| {
                        layout_row_height(state, row, layout)
                            + layout.section_gap
                    })
                    .sum::<f32>();
            Some((
                Some(row.row_key.clone()),
                ordinal,
                data.slots(row),
                row_index,
                top,
                layout_row_height(state, row, layout),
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
    let shelf_y = if matches!(focus, LayoutFocusId::Retry { .. }) {
        Some(0.0)
    } else {
        shelf_offset(state, &focus, viewport)
    };
    let home = &mut state.domains.ui.state.tenfoot_home;
    if home.layout_visit != Some(visit) {
        home.layout_visit = Some(visit);
        home.row_info = None;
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
                if channel_shelf {
                    layout.channel_columns
                } else {
                    layout.cards(wide).columns
                },
            );
            if let Some((row, id)) = &channel {
                home.channel_remembered.insert(row.clone(), *id);
            } else {
                home.channel_remembered.remove(&key);
            }
            if channel_shelf && let Some((row, _)) = &channel {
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
    let target = if let Some(y) = shelf_y {
        y
    } else if native.is_some() {
        // Oversized sections use the exact native control bounds.
        home.scroll_y
    } else if top < home.scroll_y + margin {
        (top - margin).max(0.0)
    } else if top + height > home.scroll_y + viewport - margin {
        (top + height + margin - viewport).max(0.0)
    } else {
        home.scroll_y
    };
    let vertical = if (target - home.scroll_y).abs() > 0.5 {
        home.scroll_y = target;
        scroll_to(
            home.scrollable_id.clone(),
            scrollable::AbsoluteOffset { x: 0.0, y: target },
        )
    } else {
        Task::none()
    };
    let receipt = native.zip(LayoutWitness::capture(state)).map_or_else(
        Task::none,
        |(focus, witness)| {
            Task::done(
                TenFootHomeMessage::LayoutReady { focus, witness }.into(),
            )
        },
    );
    Task::batch([horizontal, vertical, receipt])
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
    actions::poster_action(state, *visit, occurrence, action)
}

fn layout_can_turn(state: &State, focus: &LayoutFocusId) -> bool {
    [Action::Details, Action::Connections]
        .into_iter()
        .all(|action| layout_action_message(state, focus, action).is_some())
}

fn layout_primary(state: &State, focus: &LayoutFocusId) -> Option<UiMessage> {
    let data = LayoutHome::from_state(state)?;
    data.exact_row(focus)?;
    layout_action_message(state, focus, Action::Details)
}

/// True opens the poster menu. False is a Details-only action.
fn layout_secondary(state: &State, focus: &LayoutFocusId) -> Option<bool> {
    // Portrait actions live on the backface, reached by the semantic Menu
    // action (controller X). Only wide cards retain a separate action shelf.
    let data = LayoutHome::from_state(state)?;
    if data.exact_row(focus)?.kind != HomeRowKind::ContinueWatching {
        return None;
    }
    // Losing the playback target removes the secondary focus stop.
    // Menu can still turn the poster from the primary title.
    layout_action_message(state, focus, Action::Play)?;
    layout_action_message(state, focus, Action::Details)?;
    Some(layout_action_message(state, focus, Action::Connections).is_some())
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
        LayoutFocusId::Info { .. }
            if action.is_none() && layout_row_has_info(row) =>
        {
            Some(TenFootHomeMessage::ToggleRowInfo(focus.clone()).into())
        }
        LayoutFocusId::Row { .. } | LayoutFocusId::SeeAll { .. }
            if action.is_none() && layout_row_can_open(row) =>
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
    if !layout_can_turn(state, &focus) {
        return Task::none();
    }
    let LayoutFocusId::Item {
        visit, occurrence, ..
    } = &focus
    else {
        return Task::none();
    };
    let key = layout_poster_key(*visit, occurrence);
    let focus_task = set_layout_focus(state, focus.clone());
    state.domains.ui.state.tenfoot_home.poster_menu_origin =
        Some(TenFootPosterMenuOrigin {
            focus: TenFootFocusId::Layout(focus),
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
fn presentation_active(state: &State) -> bool {
    is_tenfoot_home_route(state)
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
        && state.domains.ui.state.poster_menu_open.is_none()
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.search.state.presentation.is_open()
}
fn reveal_id(focus: &TenFootFocusId) -> iced::widget::Id {
    iced::widget::Id::from(format!("home-control-reveal:{focus:?}"))
}
fn context_reveal_id(focus: &TenFootFocusId) -> iced::widget::Id {
    iced::widget::Id::from(format!("home-row-context-reveal:{focus:?}"))
}
pub(crate) fn layout_ready(
    state: &mut State,
    focus: TenFootFocusId,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    if !presentation_active(state)
        || !witness.is_current(state)
        || resolved_home_focus(state).as_ref() != Some(&focus)
        || matches!(
            focus,
            TenFootFocusId::Layout(LayoutFocusId::Channel { .. })
        )
    {
        return DomainUpdateResult::task(Task::none());
    }
    if state.domains.ui.state.tenfoot_home.focus_id.as_ref() != Some(&focus) {
        // Initial native admission or the existing resolver's same-row fallback.
        // Commit that point through the established occurrence/window owner.
        drop(set_focus(state, focus.clone()));
    }
    let scroll = state.domains.ui.state.tenfoot_home.scrollable_id.clone();
    let target = if matches!(
        focus,
        TenFootFocusId::Layout(
            LayoutFocusId::Item { .. }
                | LayoutFocusId::SeeAll { .. }
                | LayoutFocusId::Row { .. }
                | LayoutFocusId::Info { .. }
        )
    ) {
        context_reveal_id(&focus)
    } else {
        reveal_id(&focus)
    };
    DomainUpdateResult::task(Task::batch([
        input_focus::main(focus_name(&focus)),
        input_focus::measure_reveal(state, target, scroll).map(
            move |measurement| {
                DomainMessage::Ui(
                    TenFootHomeMessage::Revealed {
                        focus: focus.clone(),
                        witness: witness.clone(),
                        measurement,
                    }
                    .into(),
                )
            },
        ),
    ]))
}
pub(crate) fn vertical(state: &State) -> Range<f32> {
    let home = &state.domains.ui.state.tenfoot_home;
    // Home fills the shell below its header. A retained on-scroll observation
    // may belong to the previous window size and must not bound new demand.
    let height = components::content_height(state);
    home.scroll_y..home.scroll_y + height
}
pub(crate) fn menu_selection(state: &State) -> MenuButton {
    state.domains.ui.state.tenfoot_home.selected_menu_button
}
pub(crate) fn menu_scroll(
    state: &State,
    poster: &PosterInstanceKey,
) -> Option<iced::widget::Id> {
    let occurrence = layout_occurrence_for_poster(state, poster)?;
    let focus = LayoutFocusId::Item {
        visit: home_layout::visit(state),
        occurrence,
        menu: true,
    };
    layout_can_turn(state, &focus)
        .then(|| state.domains.ui.state.tenfoot_home.scrollable_id.clone())
}
pub(crate) fn at_content_boundary(
    state: &State,
    direction: SpatialDirection,
) -> bool {
    if state.domains.ui.state.tenfoot_home.row_info.is_some()
        || state.domains.ui.state.poster_menu_open.is_some()
    {
        return false;
    }
    let next = move_home_focus(state, direction);
    next.is_none()
        || (direction == SpatialDirection::Left
            && next == resolved_home_focus(state))
}
fn set_focus(state: &mut State, focus: TenFootFocusId) -> Task<UiMessage> {
    let TenFootFocusId::Layout(focus) = focus;
    set_layout_focus(state, focus)
}
fn menu_task(message: PosterMenuMessage) -> Task<DomainMessage> {
    Task::done(DomainMessage::Ui(UiMessage::PosterMenu(message)))
}
fn activate(state: &State, focus: &TenFootFocusId) -> Option<UiMessage> {
    let TenFootFocusId::Layout(focus) = focus;
    activate_layout(state, focus, None)
}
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
    let layout = Layout::new(state, super::content_width(state));
    let visit = data.visit;
    let home = &mut state.domains.ui.state.tenfoot_home;
    // A press records its actual point without running reveal first: the caller
    // must freeze the observed viewport, not a predicted post-scroll position.
    home.layout_visit = Some(visit);
    home.layout_row_ordinal = row_index;
    home.channel_remembered
        .insert(slot.row_key().to_owned(), slot.channel_id());
    home.layout_remembered
        .insert(slot.row_key().to_owned(), slot.display_index());
    let offset = *home.channel_offsets.get(slot.row_key()).unwrap_or(&0.0);
    if slot.row_key() == "channels" {
        home.layout_windows.insert(
            slot.row_key().to_owned(),
            (offset / (180.0 * layout.scale + layout.gap))
                .floor()
                .max(0.0) as usize,
        );
    }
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
    let focus = resolved_home_focus(state)?;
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
    if !matches!(
        row.kind,
        HomeRowKind::Channels | HomeRowKind::ContinueWatching
    ) || row.state == HomeRowState::Unavailable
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
fn open_menu(state: &mut State, focus: TenFootFocusId) -> Task<DomainMessage> {
    let TenFootFocusId::Layout(focus) = focus;
    open_layout_menu(state, focus)
}
fn close_menu(
    state: &mut State,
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
            let TenFootFocusId::Layout(focus) = &origin.focus;
            layout_resolved_focus(state, Some(focus))
                .map(TenFootFocusId::Layout)
        })
        .or_else(|| resolved_home_focus(state));
    let focus_task =
        restored.map_or_else(Task::none, |focus| set_focus(state, focus));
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
    if state
        .domains
        .ui
        .state
        .tenfoot_home
        .row_info
        .as_ref()
        .is_some_and(|focus| {
            LayoutHome::from_state(state).is_none_or(|data| {
                data.exact_row(focus)
                    .is_none_or(|row| !layout_row_has_info(row))
            })
        })
    {
        state.domains.ui.state.tenfoot_home.row_info = None;
        state.domains.ui.state.tenfoot_home.row_heights = None;
    }
    let task = match message {
        TenFootHomeMessage::LayoutReady { focus, witness } => {
            return layout_ready(state, focus, witness);
        }
        TenFootHomeMessage::Revealed {
            focus,
            witness,
            mut measurement,
        } => {
            if !presentation_active(state)
                || !witness.is_current(state)
                || !measurement.is_current(state)
                || resolved_home_focus(state).as_ref() != Some(&focus)
            {
                return DomainUpdateResult::task(Task::none());
            }
            let capacity = components::content_height(state);
            let TenFootFocusId::Layout(target) = &focus;
            if let Some(y) = shelf_offset(state, target, capacity) {
                measurement.y = y;
            } else if matches!(target, LayoutFocusId::Retry { .. }) {
                measurement.y = 0.0;
            }
            let home = &mut state.domains.ui.state.tenfoot_home;
            home.scroll_y = measurement.y;
            home.viewport_height = measurement.viewport_height;
            let scroll = home.scrollable_id.clone();
            if let Some(TabState::Home(tab)) =
                state.tab_manager.get_tab_mut(TabId::Home)
            {
                tab.focus.scroll_y = measurement.y;
                tab.focus.viewport_height = measurement.viewport_height;
            }
            return DomainUpdateResult::task(measurement.apply(state, scroll));
        }
        TenFootHomeMessage::RowMeasured {
            key,
            row_key,
            height,
            witness,
        } => {
            if !witness.is_current(state)
                || HomeLayoutKey::capture(state).as_ref() != Some(&key)
                || !height.is_finite()
                || height <= 0.0
                || LayoutHome::from_state(state)
                    .is_none_or(|data| data.row(&row_key).is_none())
            {
                return DomainUpdateResult::task(Task::none());
            }
            let home = &mut state.domains.ui.state.tenfoot_home;
            if home.row_heights.as_ref().is_none_or(|(old, _)| *old != key) {
                home.row_heights = Some((key, HashMap::new()));
            }
            home.row_heights.as_mut().unwrap().1.insert(row_key, height);
            if let Some(focus) = resolved_home_focus(state) {
                if presentation_active(state)
                    && matches!(
                        focus,
                        TenFootFocusId::Layout(LayoutFocusId::Channel { .. })
                    )
                {
                    return DomainUpdateResult::task(
                        set_focus(state, focus).map(DomainMessage::Ui),
                    );
                }
                return layout_ready(state, focus, witness);
            }
            Task::none()
        }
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
        TenFootHomeMessage::ToggleRowInfo(focus) => {
            if LayoutHome::from_state(state)
                .and_then(|data| data.exact_row(&focus))
                .is_some_and(layout_row_has_info)
                && matches!(focus, LayoutFocusId::Info { .. })
            {
                let close =
                    state.domains.ui.state.tenfoot_home.row_info.as_ref()
                        == Some(&focus);
                let task = set_layout_focus(state, focus.clone());
                let home = &mut state.domains.ui.state.tenfoot_home;
                home.row_info = if close { None } else { Some(focus) };
                home.row_heights = None;
                task.map(DomainMessage::Ui)
            } else {
                Task::none()
            }
        }
        TenFootHomeMessage::Move(direction) => {
            if state.domains.ui.state.tenfoot_home.row_info.is_some() {
                Task::none()
            } else if let Some(key) = &state.domains.ui.state.poster_menu_open {
                let unavailable =
                    state.domains.ui.state.home_rows.actions.unavailable(key);
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_home
                    .move_poster_menu_selection(direction, unavailable);
                Task::none()
            } else {
                move_home_focus(state, direction)
                    .map_or_else(Task::none, |focus| {
                        set_focus(state, focus).map(DomainMessage::Ui)
                    })
            }
        }
        TenFootHomeMessage::Focus(focus) => {
            if state.domains.ui.state.poster_menu_open.is_some() {
                Task::none()
            } else {
                set_focus(state, focus).map(DomainMessage::Ui)
            }
        }
        TenFootHomeMessage::ActivateFocused => {
            if state.domains.ui.state.poster_menu_open.is_none()
                && let Some(TenFootFocusId::Layout(focus)) =
                    resolved_home_focus(state)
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
            if let Some(key) = state.domains.ui.state.poster_menu_open.clone() {
                let selected =
                    state.domains.ui.state.tenfoot_home.selected_menu_button;
                close_menu(state, key, Some(selected))
            } else {
                resolved_home_focus(state)
                    .as_ref()
                    .and_then(|focus| activate(state, focus))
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
                let message = activate(state, &focus);
                let focus_task = set_focus(state, focus);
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
                resolved_home_focus(state)
                    .map_or_else(Task::none, |focus| open_menu(state, focus))
            }
        }
        TenFootHomeMessage::OpenMenu(focus) => {
            if state.domains.ui.state.poster_menu_open.is_some() {
                Task::none()
            } else {
                open_menu(state, focus)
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
                    set_focus(state, focus).map(DomainMessage::Ui),
                    action.map_or_else(Task::none, |action| {
                        Task::done(DomainMessage::Ui(action))
                    }),
                ]));
            }
            Task::none()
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
            if let Some(origin) =
                state.domains.ui.state.tenfoot_home.row_info.take()
            {
                state.domains.ui.state.tenfoot_home.row_heights = None;
                layout_resolved_focus(state, Some(&origin)).map_or_else(
                    Task::none,
                    |focus| {
                        set_layout_focus(state, focus).map(DomainMessage::Ui)
                    },
                )
            } else if let Some(key) =
                state.domains.ui.state.poster_menu_open.clone()
            {
                close_menu(state, key, None)
            } else {
                Task::done(DomainMessage::Ui(leaving(state).into()))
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
pub(crate) fn focus_name(focus: &TenFootFocusId) -> String {
    format!("tenfoot-home-{focus:?}")
}
fn portrait_size(geometry: SurfaceGeometry, scale: f32) -> (f32, f32) {
    let available = (geometry.card_height
        - components::portrait_card_height(1.0, scale))
    .max(1.0);
    let width = geometry.card_width.min(available / 1.5);
    (width, width * 1.5)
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
    let focus = data.focus(row, data.order(row).media_index(index), false);
    let secondary_focus =
        data.focus(row, data.order(row).media_index(index), true);
    let primary_command = layout_primary(state, &focus);
    let play_command = layout_action_message(state, &focus, Action::Play);
    let primary_available = primary_command.is_some();
    let play_available = play_command.is_some();
    let secondary = layout_secondary(state, &focus);
    let menu_available = layout_can_turn(state, &focus);
    let key = layout_poster_key(data.visit, &occurrence);
    let is_focused = focused == Some(&TenFootFocusId::Layout(focus.clone()))
        || focused == Some(&TenFootFocusId::Layout(secondary_focus.clone()));
    let mut commands = row![].spacing(6.0 * layout.scale);
    // During a read, keep the actual action labels and their measured
    // heights. Collapsing the shelf would reveal the top of the poster.
    let actions = &state.domains.ui.state.home_rows.actions;
    if wide
        && (primary_available || actions.pending_action(item, Action::Details))
    {
        let full = TenFootFocusId::Layout(focus.clone());
        let message = primary_command.clone().map(|command| {
            TenFootHomeMessage::LayoutCommand(focus.clone(), Box::new(command))
                .into()
        });
        commands = commands.push(
            container(components::action_slot(
                "Details",
                focus_name(&full),
                message,
                false,
                focused == Some(&full),
                layout.scale,
            ))
            .padding(4.0 * layout.scale)
            .id(reveal_id(&full)),
        );
    }
    if secondary.is_some()
        || (wide && actions.pending_action(item, Action::Play))
    {
        let full = TenFootFocusId::Layout(secondary_focus.clone());
        let menu = secondary.unwrap_or_else(|| {
            actions.pending_action(item, Action::Connections)
        });
        let message = secondary.map(|menu| {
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
            }
        });
        commands = commands.push(
            container(components::action_slot(
                if menu { "Title actions" } else { "Details" },
                focus_name(&full),
                message,
                false,
                focused == Some(&full),
                layout.scale,
            ))
            .padding(4.0 * layout.scale)
            .id(reveal_id(&full)),
        );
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
        components::poster_with_play_and_natural_caption(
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
            (!wide).then(|| {
                (
                    focus_name(&TenFootFocusId::Layout(focus.clone())),
                    is_focused,
                )
            }),
            geometry.card_width,
        )
    };
    let card = if wide {
        let mut reading = column![].spacing(5.0 * layout.scale);
        if let Some(progress) = progress {
            reading = reading.push(
                iced::widget::progress_bar(0.0..=1.0, progress)
                    .style(crate::domains::ui::theme::Progress::style())
                    .girth(4.0 * layout.scale),
            );
        }
        reading = reading.push(commands);
        let Some(authority) =
            home_layout::artwork_authority(state, &occurrence)
        else {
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
        let full = TenFootFocusId::Layout(focus.clone());
        let art: Element<'a, UiMessage> =
            if state.domains.ui.state.poster_menu_open.as_ref() == Some(&key) {
                // A tall portrait can exceed a short, highly scaled viewport. Keep
                // each existing shader action fully revealable without shrinking
                // the browsing posters or changing occurrence/row geometry.
                let row_height = (components::content_height(state)
                    - 8.0 * layout.scale)
                    .max(1.0);
                let width = (geometry.card_width - 8.0 * layout.scale).max(1.0);
                let height = (width * 1.5).min(
                    row_height / crate::infra::constants::menu::BUTTON_HEIGHT,
                );
                container(poster(height / 1.5, height, true))
                    .center_x(geometry.card_width)
                    .into()
            } else {
                let (width, height) = portrait_size(geometry, layout.scale);
                container(poster(width, height, true))
                    .center_x(geometry.card_width)
                    .into()
            };
        container(art)
            .id(reveal_id(&full))
            .width(layout.cards(false).card_width)
            .into()
    };
    if wide {
        let art_height = (geometry.card_width * 0.41)
            .clamp(130.0 * layout.scale, 220.0 * layout.scale);
        let corner = library_surface::view::corner(state);
        let outline = container(Space::new())
            .width(geometry.card_width)
            .height(art_height)
            .style(move |_| container::Style {
                border: iced::Border {
                    color: if is_focused {
                        word::text()
                    } else {
                        iced::Color::TRANSPARENT
                    },
                    width: 3.0 * layout.scale,
                    radius: corner.into(),
                },
                ..Default::default()
            });
        container(iced::widget::stack![card, outline])
            .padding(4.0 * layout.scale)
            .into()
    } else {
        card
    }
}

fn view_channel_card<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    slot: &ChannelSlot,
    focused: Option<&TenFootFocusId>,
    wide_size: Option<iced::Size>,
) -> Element<'a, UiMessage> {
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
    let props = channel_card::Props {
        layout: channel_card::Layout::TenFoot,
        content: channel_card::Content::from_slot(state, slot),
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
        playback: command(ChannelAction::PlayOrResume),
        focus: if focused == Some(&body_focus) {
            channel_card::Focus::Body
        } else if focused == Some(&play_focus) {
            channel_card::Focus::Playback
        } else {
            channel_card::Focus::None
        },
        corner: library_surface::view::corner(state),
    };
    let sizes = &state.domains.ui.state.size_provider;
    let surfaces =
        crate::infra::design_tokens::SurfaceTokens::from_sizes(sizes);
    if let Some(size) = wide_size {
        channel_card::view_continue(
            props,
            home_rows::runtime::channels::collage_artwork(state, slot),
            size,
            sizes,
            surfaces,
        )
    } else {
        channel_card::view(
            props,
            home_rows::channel_artwork_presentation(state, slot),
            sizes,
            surfaces,
        )
    }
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
        .map(ChannelSlot::display_index)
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

/// Compact shared heading for media and channel rows. The reason is disclosed
/// at its actual row; its focus identity retains the visit and snapshot fences.
fn row_heading<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    layout: Layout,
    focused: Option<&TenFootFocusId>,
) -> iced::widget::Column<'a, UiMessage> {
    let mut heading = iced::widget::Row::new()
        .spacing(12.0 * layout.scale)
        .align_y(iced::Alignment::Center);
    if layout_row_has_info(row) {
        let full = TenFootFocusId::Layout(row_header_focus(data, row));
        heading = heading.push(row_icon(
            lucide_icons::Icon::Info,
            format!("About {}", row.title),
            &full,
            TenFootHomeMessage::Activate(full.clone()).into(),
            focused == Some(&full),
            layout.scale,
        ));
    }
    heading = heading
        .push(label(row.title.clone(), 30.0 * layout.scale))
        .push(Space::new().width(Length::Fill));
    if data.total(row) > 0 && row.kind != HomeRowKind::Channels {
        let visible = layout
            .cards(row.kind == HomeRowKind::ContinueWatching)
            .columns;
        let start = layout_window(state, data, row, visible);
        let end = start.saturating_add(visible).min(data.total(row));
        heading = heading.push(
            label(
                if start < end {
                    format!("{}–{} / {}", start + 1, end, data.total(row))
                } else {
                    "See all".to_owned()
                },
                20.0 * layout.scale,
            )
            .color(word::soft()),
        );
    }
    if row.pinned {
        heading = heading
            .push(label("Pinned", 18.0 * layout.scale).color(word::soft()));
    }
    if layout_row_can_open(row) {
        let full = TenFootFocusId::Layout(LayoutFocusId::Row {
            visit: data.visit,
            snapshot: data.snapshot.key.clone(),
            row_key: row.row_key.clone(),
        });
        heading = heading.push(row_icon(
            lucide_icons::Icon::ArrowUpRight,
            format!("Open {} collection", row.title),
            &full,
            TenFootHomeMessage::Activate(full.clone()).into(),
            focused == Some(&full),
            layout.scale,
        ));
    }
    let mut content = column![container(heading).height(52.0 * layout.scale)];
    if state
        .domains
        .ui
        .state
        .tenfoot_home
        .row_info
        .as_ref()
        .is_some_and(|focus| {
            data.exact_row(focus)
                .is_some_and(|current| current.row_key == row.row_key)
        })
        && let Some(reason) = row.reason.as_deref()
    {
        content = content.push(
            container(
                label(reason.to_owned(), 20.0 * layout.scale)
                    .color(word::soft()),
            )
            .padding(
                iced::Padding::ZERO
                    .left(52.0 * layout.scale)
                    .bottom(12.0 * layout.scale),
            )
            .max_width(900.0 * layout.scale),
        );
    }
    content
}

fn row_icon<'a>(
    icon: lucide_icons::Icon,
    name: String,
    focus: &TenFootFocusId,
    message: UiMessage,
    focused: bool,
    scale: f32,
) -> Element<'a, UiMessage> {
    use crate::common::ui_utils::icon_text_with_size;
    use crate::domains::ui::views::components::primitives::hint_tooltip;
    use iced::widget::{button, tooltip};
    let control = button(
        container(icon_text_with_size(icon, 22.0 * scale))
            .center_x(44.0 * scale)
            .center_y(44.0 * scale),
    )
    .padding(0)
    .on_press(message.clone())
    .style(move |_, status| button::Style {
        text_color: word::text(),
        background: matches!(status, button::Status::Hovered)
            .then_some(components::edge().into()),
        border: iced::Border {
            color: if focused {
                word::text()
            } else {
                iced::Color::TRANSPARENT
            },
            width: 3.0 * scale,
            ..Default::default()
        },
        ..Default::default()
    });
    container(hint_tooltip(
        couch_action(control, message, scale, focus_name(focus)),
        label(name, 18.0 * scale),
        tooltip::Position::Bottom,
        scale,
    ))
    .id(reveal_id(focus))
    .into()
}

fn view_channel_row<'a>(
    state: &'a State,
    data: &LayoutHome<'_>,
    row: &HomeRow,
    layout: Layout,
    focused: Option<&TenFootFocusId>,
) -> Element<'a, UiMessage> {
    let slots = data
        .channels
        .iter()
        .filter(|slot| slot.row_key() == row.row_key)
        .collect::<Vec<_>>();
    let content = row_heading(state, data, row, layout, focused);
    if row.state != HomeRowState::Ready || slots.is_empty() {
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
    let ranges =
        channel_construction_ranges(slots.len(), offset, layout, target);
    let mut cards = iced::widget::Row::new().spacing(layout.gap);
    let mut end = 0;
    for range in ranges {
        if range.start > end {
            cards = cards.push(Space::new().width(
                ((range.start - end) as f32 * stride - layout.gap).max(0.0),
            ));
        }
        for slot in &slots[range.clone()] {
            cards =
                cards.push(view_channel_card(state, data, slot, focused, None));
        }
        end = range.end;
    }
    if end < slots.len() {
        cards = cards.push(Space::new().width(
            ((slots.len() - end) as f32 * stride - layout.gap).max(0.0),
        ));
    }
    let witness = (*slots[0]).clone();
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
    let row_focused = focused == Some(&full);
    let content = row_heading(state, data, row, layout, focused);
    let body: Element<'a, UiMessage> = if data.total(row) > 0 {
        let geometry = layout.cards(row.kind == HomeRowKind::ContinueWatching);
        let start = layout_window(state, data, row, geometry.columns);
        let end = start.saturating_add(geometry.columns).min(data.slots(row));
        let order = data.order(row);
        let slots = data
            .channels
            .iter()
            .filter(|slot| slot.row_key() == row.row_key)
            .collect::<Vec<_>>();
        let cards = iced::widget::row((start..end).map(|index| {
            use home_rows::presentation::RowMember;
            if index == data.total(row) {
                let id = TenFootFocusId::Layout(data.focus(row, index, false));
                let active = focused == Some(&id);
                let wide = row.kind == HomeRowKind::ContinueWatching;
                let (width, height) = if wide {
                    (
                        geometry.card_width,
                        (geometry.card_width * 0.41)
                            .clamp(130.0 * layout.scale, 220.0 * layout.scale),
                    )
                } else {
                    // Home posters reserve the frame inside the available
                    // height. Match the artwork and the outside focus ring.
                    let (_, slot) = portrait_size(geometry, layout.scale);
                    let height = (slot - 8.0 * layout.scale).max(1.0);
                    (height / 1.5, height)
                };
                let message: UiMessage =
                    TenFootHomeMessage::Activate(id.clone()).into();
                let face =
                    components::see_all(width, height, layout.scale, active);
                let face = if wide {
                    let border = iced::Border {
                        color: if active {
                            word::text()
                        } else {
                            iced::Color::TRANSPARENT
                        },
                        width: 3.0 * layout.scale,
                        radius: library_surface::view::corner(state).into(),
                    };
                    container(face)
                        .style(move |_| container::Style {
                            border,
                            ..Default::default()
                        })
                        .into()
                } else {
                    let corner = components::frame_corner(
                        (width, height).into(),
                        layout.scale,
                    );
                    components::frame(face, active, corner, layout.scale)
                };
                let button = iced::widget::button(face)
                    .padding(0)
                    .on_press(message.clone())
                    .style(|_, _| iced::widget::button::Style::default());
                return container(couch_action(
                    button,
                    message,
                    layout.scale,
                    focus_name(&id),
                ))
                .padding(if wide { 4.0 * layout.scale } else { 0.0 })
                .id(reveal_id(&id))
                .center_x(geometry.card_width)
                .into();
            }
            let ordinal = match order.member(index) {
                RowMember::Media(ordinal) => {
                    return view_layout_card(
                        state, data, row, ordinal, layout, focused,
                    );
                }
                RowMember::Channel(ordinal) => ordinal,
            };
            let slot = slots[ordinal];
            container(view_channel_card(
                state,
                data,
                slot,
                focused,
                (row.kind == HomeRowKind::ContinueWatching).then_some(
                    iced::Size::new(geometry.card_width, geometry.card_height),
                ),
            ))
            .center_x(geometry.card_width)
            .center_y(geometry.card_height)
            .into()
        }))
        .spacing(layout.gap);
        if let Some(witness) = slots.first() {
            let witness = (**witness).clone();
            scrollable(cards)
                .id(witness.scrollable_id())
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
                .height(geometry.card_height + 8.0 * layout.scale)
                .into()
        } else {
            cards.into()
        }
    } else {
        let empty = container(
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
            .color(word::soft()),
        )
        .height(104.0 * layout.scale)
        .style(move |_| container::Style {
            border: iced::Border {
                color: if row_focused {
                    word::text()
                } else {
                    iced::Color::TRANSPARENT
                },
                width: 3.0 * layout.scale,
                ..Default::default()
            },
            ..Default::default()
        });
        if layout_row_can_open(row) {
            empty.into()
        } else {
            empty.id(reveal_id(&full)).into()
        }
    };
    let target = focused
        .filter(|focus| {
            let TenFootFocusId::Layout(focus) = focus;
            data.exact_row(focus)
                .is_some_and(|current| current.row_key == row.row_key)
        })
        .map(|focus| (context_reveal_id(focus), reveal_id(focus)));
    // The action shelf alone leaves the title/artwork above the viewport when
    // returning from later rows. Measure the complete row in this same tree;
    // an oversized row still falls back to its selected native control.
    measure::reveal_group(
        content.push(body).into(),
        target,
        components::content_height(state),
    )
}

pub fn view_tenfoot_home(state: &State) -> Element<'_, UiMessage> {
    let receipt = resolved_home_focus(state)
        .zip(LayoutWitness::capture(state))
        .filter(|(focus, _)| {
            presentation_active(state)
                && !matches!(
                    focus,
                    TenFootFocusId::Layout(LayoutFocusId::Channel { .. })
                )
        });
    let key = receipt.as_ref().map_or_else(
        || "home-layout:inactive".into(),
        |(focus, witness)| {
            format!(
                "home-layout:{focus:?}:{:?}:{}",
                HomeLayoutKey::capture(state),
                witness.key()
            )
        },
    );
    let content =
        measure::observe_height(view_content(state), key, 0.0, move |_| {
            receipt.as_ref().map(|(focus, witness)| {
                TenFootHomeMessage::LayoutReady {
                    focus: focus.clone(),
                    witness: witness.clone(),
                }
                .into()
            })
        });
    super::components::input_scope::content(state, content)
}

fn view_content(state: &State) -> Element<'_, UiMessage> {
    let inner = iced::widget::responsive(move |bounds| {
        let home = &state.domains.ui.state.tenfoot_home;
        let focused = resolved_home_focus(state);
        let layout = Layout::new(state, bounds.width);
        let vertical = vertical(state);
        let capacity = bounds.height;
        let window = LayoutHome::from_state(state)
            .and_then(|data| {
                let edges = shelf_edges(state, layout, &data);
                let start = edges
                    .iter()
                    .copied()
                    .find(|edge| (edge.floor() - home.scroll_y).abs() < 0.5)?;
                fitted_end(&edges, start, capacity - (start - start.floor()))
                    .map(|end| (end - start.floor()).ceil().min(capacity))
            })
            .unwrap_or(capacity);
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
                notice = notice.push(
                    container(action(
                        "Retry",
                        focus_name(&focus),
                        TenFootHomeMessage::Activate(focus.clone()).into(),
                        false,
                        focused.as_ref() == Some(&focus),
                        layout.scale,
                    ))
                    .padding(4.0 * layout.scale)
                    .id(reveal_id(&focus)),
                );
            }
            return container(notice).center(Length::Fill).into();
        }
        if let Some(personalized) = LayoutHome::from_state(state) {
            for row in &personalized.rows {
                let height = layout_row_height(state, row, layout);
                let construct_target = focused.as_ref().is_some_and(|focus| {
                    let TenFootFocusId::Layout(focus) = focus;
                    personalized
                        .exact_row(focus)
                        .is_some_and(|current| current.row_key == row.row_key)
                }) || (channel_construction_ordinal(
                    state,
                    &personalized,
                    row,
                    focused.as_ref(),
                )
                .is_some());
                if !construct_target
                    && (top + height < vertical.start - height
                        || top
                            > vertical.end + height + super::scroll::overscan())
                {
                    rows = rows.push(Space::new().height(height));
                } else {
                    let content = view_layout_row(
                        state,
                        &personalized,
                        row,
                        layout,
                        focused.as_ref(),
                    );
                    let key = HomeLayoutKey::capture(state);
                    let witness = LayoutWitness::capture(state);
                    let row_key = row.row_key.clone();
                    let observed = format!(
                        "home-row:{key:?}:{row_key}:{:?}:{}",
                        home.row_info,
                        witness
                            .as_ref()
                            .map_or_else(String::new, LayoutWitness::key)
                    );
                    rows = rows.push(measure::observe_height(
                        content,
                        observed,
                        minimum_shelf_height(state, row, layout),
                        move |height| {
                            Some(
                                TenFootHomeMessage::RowMeasured {
                                    key: key.clone()?,
                                    row_key: row_key.clone(),
                                    height,
                                    witness: witness.clone()?,
                                }
                                .into(),
                            )
                        },
                    ));
                }
                top += height + layout.section_gap;
            }
        }
        if LayoutHome::from_state(state)
            .is_some_and(|layout| layout.rows.is_empty())
        {
            rows =
                rows.push(label("No Home rows to show.", 26.0 * layout.scale));
        }
        scrollable(super::scroll::layer(
            container(rows)
                .padding(
                    iced::Padding::ZERO.left(layout.inset).right(layout.inset),
                )
                .width(Length::Fill)
                .into(),
        ))
        .id(home.scrollable_id.clone())
        .on_scroll(|viewport| TenFootHomeMessage::Scrolled(viewport).into())
        .width(Length::Fill)
        .height(Length::Fixed(window))
        .into()
    })
    .into();
    let slots = home_rows::runtime::channels::slots(state)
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

    #[test]
    fn poster_menu_visits_only_available_actions_in_both_directions() {
        use crate::domains::ui::menu::Unavailable;
        let unavailable = Unavailable::from_commands(&[
            None,
            Some(UiMessage::NoOp),
            None,
            None,
            Some(UiMessage::NoOp),
        ]);
        let mut home = TenFootHomeState::new();
        home.reset_poster_menu_selection(MenuButton::Details);
        for (direction, expected) in [
            (SpatialDirection::Up, MenuButton::Details),
            (SpatialDirection::Down, MenuButton::Connections),
            (SpatialDirection::Down, MenuButton::Connections),
            (SpatialDirection::Up, MenuButton::Details),
        ] {
            home.move_poster_menu_selection(direction, unavailable);
            assert_eq!(home.selected_menu_button, expected);
        }
    }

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
    async fn home_layout_info_a_back_restores_exact_opener_and_collection_route()
     {
        let mut state = home_layout::tests::fixture().await;
        home_layout::tests::mutate_projection(&mut state, |wire| {
            wire.rows[0].reason = Some("Chosen from your collection".into());
        });
        let (item, info, collection) = {
            let data = LayoutHome::from_state(&state).unwrap();
            let row = data.rows[0];
            (
                data.focus(row, 1, false),
                row_header_focus(&data, row),
                row.collection_id.unwrap(),
            )
        };
        drop(set_layout_focus(&mut state, item.clone()));
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Up),
        ));
        assert_eq!(
            resolved_home_focus(&state),
            Some(TenFootFocusId::Layout(info.clone()))
        );
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::ActivateFocused,
        );
        let UiMessage::TenFootHome(toggle) = home_layout_output(result).await
        else {
            panic!("Info A stays within Home");
        };
        drop(update_tenfoot_home(&mut state, toggle));
        assert_eq!(
            state.domains.ui.state.tenfoot_home.row_info,
            Some(info.clone())
        );
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Right),
        ));
        assert_eq!(
            resolved_home_focus(&state),
            Some(TenFootFocusId::Layout(info.clone()))
        );
        drop(update_tenfoot_home(&mut state, TenFootHomeMessage::Back));
        assert!(state.domains.ui.state.tenfoot_home.row_info.is_none());
        assert_eq!(
            resolved_home_focus(&state),
            Some(TenFootFocusId::Layout(info))
        );
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Down),
        ));
        assert_eq!(
            resolved_home_focus(&state),
            Some(TenFootFocusId::Layout(item))
        );
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Up),
        ));
        drop(update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::Move(SpatialDirection::Right),
        ));
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::ActivateFocused,
        );
        assert!(
            matches!(home_layout_output(result).await, UiMessage::Shell(UiShellMessage::ViewCollection(id)) if id == collection)
        );
    }

    #[tokio::test]
    async fn collection_end_card_is_a_real_destination_outside_the_media_window()
     {
        let mut state = home_layout::tests::fixture().await;
        state.window_size.width = 1280.;
        state.window_size.height = 720.;
        home_layout::tests::mutate_projection(&mut state, |wire| {
            wire.rows[0].items = (0..16)
                .map(|i| {
                    DiscoveryItem::new(
                        MediaID::Movie(MovieID(Uuid::from_u128(400 + i))),
                        format!("Collection item {i}"),
                    )
                })
                .collect();
        });
        let (last, end, collection, key) = {
            let data = LayoutHome::from_state(&state).unwrap();
            let row = data.rows[0];
            assert_eq!(data.slots(row), data.total(row) + 1);
            let last = data.focus(row, data.total(row) - 1, false);
            let end = data.focus(row, data.total(row), false);
            assert!(matches!(end, LayoutFocusId::SeeAll { .. }));
            assert!(!layout_can_turn(&state, &end));
            assert!(layout_secondary(&state, &end).is_none());
            assert!(
                activate_layout(&state, &end, Some(Action::Play)).is_none()
            );
            (last, end, row.collection_id.unwrap(), row.row_key.clone())
        };
        drop(set_layout_focus(&mut state, last.clone()));
        let step = |state: &mut State, direction| {
            drop(update_tenfoot_home(
                state,
                TenFootHomeMessage::Move(direction),
            ));
        };
        step(&mut state, SpatialDirection::Right);
        let target = Some(TenFootFocusId::Layout(end.clone()));
        assert_eq!(resolved_home_focus(&state), target);
        let visible = Layout::new(&state, super::super::content_width(&state))
            .cards(false)
            .columns;
        assert_eq!(
            state.domains.ui.state.tenfoot_home.layout_windows[&key] + visible,
            17
        );
        assert!(
            layout_demands(&state)
                .iter()
                .all(|d| d.occurrence.row_key != key
                    || d.occurrence.ordinal < 16)
        );
        drop(view_tenfoot_home(&state));
        step(&mut state, SpatialDirection::Right);
        assert_eq!(resolved_home_focus(&state), target);
        step(&mut state, SpatialDirection::Up);
        step(&mut state, SpatialDirection::Down);
        assert_eq!(resolved_home_focus(&state), target);
        let result = update_tenfoot_home(
            &mut state,
            TenFootHomeMessage::ActivateFocused,
        );
        let open = home_layout_output(result).await;
        assert!(
            matches!(&open, UiMessage::Shell(UiShellMessage::ViewCollection(id)) if *id == collection)
        );
        let parent = state.domains.ui.state.navigation.caller();
        drop(crate::domains::ui::update::update_ui(&mut state, open));
        assert!(matches!(state.domains.ui.state.view,
            ViewState::CollectionDetail { collection_id } if collection_id == collection));
        drop(crate::domains::ui::update::update_ui(
            &mut state,
            UiMessage::Shell(UiShellMessage::NavigateBack),
        ));
        assert_eq!(state.domains.ui.state.navigation.caller(), parent);
        assert_eq!(resolved_home_focus(&state), target);
        step(&mut state, SpatialDirection::Left);
        assert_eq!(
            resolved_home_focus(&state),
            Some(TenFootFocusId::Layout(last.clone()))
        );
        home_layout::tests::mutate_projection(&mut state, |wire| {
            wire.rows[0].collection_id = None;
        });
        assert!(activate_layout(&state, &end, None).is_none());
        step(&mut state, SpatialDirection::Right);
        assert_eq!(
            resolved_home_focus(&state),
            Some(TenFootFocusId::Layout(last))
        );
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
                None,
                "portrait has no shelf stop even when its real menu is available"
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
            resolved_home_focus(&state),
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
        // Capture the real Play overlay command. The card primary opens Details,
        // whose target is unchanged when only the supplied episode changes.
        let rendered = layout_action_message(&state, &focus, Action::Play)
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
        let fresh = layout_action_message(&state, &focus, Action::Play)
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
}
