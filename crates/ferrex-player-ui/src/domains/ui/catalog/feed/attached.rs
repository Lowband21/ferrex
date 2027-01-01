//! A placed collection keeps its Home row, geometry and scroll anchor.
//! Its Music and Anime cards use the existing catalog actions and artwork
//! loader. A video recommendation update cannot insert a second row.
use super::*;
use crate::domains::ui::home_rows::runtime::layout;
use ferrex_core::api::types::home::{HomeRow, HomeRowState};

pub(super) fn is_placed(row: &CatalogShelf) -> bool {
    row.key.starts_with("collection_")
}

/// No video recommendation request on a server with just Music and
/// standard libraries. An explicitly placed collection still needs a
/// visit for artwork and navigation, scoped to the current Home layout.
pub(super) fn standalone(
    state: &mut State,
    owner: Uuid,
) -> Task<DomainMessage> {
    let placed = !state.interface_mode.is_tenfoot()
        && layout::visible_rows(state).any(|row| {
            row.state == HomeRowState::Ready
                && row.row_key.starts_with("collection_")
                && !row.catalog_entries().is_empty()
                && row.valid_catalog(40)
        });
    let feed = &mut state.catalog.feed;
    if !placed {
        if !feed.id.is_nil() {
            *feed = Feed::default();
        }
        return Task::none();
    }
    if feed.id.is_nil()
        || feed.owner != owner
        || feed.query.is_some()
        || feed.fetching
        || feed.rows.iter().any(|r| !is_placed(r))
    {
        *feed = Feed {
            id: Uuid::new_v4(),
            owner,
            loaded: Some(Instant::now()),
            ..Default::default()
        };
    } else if feed.paused {
        feed.id = Uuid::new_v4();
        feed.paused = false;
        return art(state);
    }
    Task::none()
}

/// Changes to the Home layout also retire controls that arrived before the
/// next reconciliation pass, even when the replacement has the same title.
pub(super) fn valid_visit(state: &State, row: &CatalogShelf) -> bool {
    !is_placed(row)
        || layout::snapshot(state).is_some_and(|s| {
            Some(s.catalog_visit) == state.catalog.feed.attached_visit
        })
}

pub(super) fn refresh(state: &mut State) -> Task<DomainMessage> {
    let feed = &state.catalog.feed;
    if feed.paused
        || feed.query.is_some()
        || feed.id.is_nil()
        || state.interface_mode.is_tenfoot()
        || subject(state) != Some(None)
    {
        return Task::none();
    }
    let visit = layout::snapshot(state).map(|s| s.catalog_visit);
    if visit == feed.attached_visit {
        return Task::none();
    }
    let Some(surface) = active(state).filter(|s| s.id == feed.owner) else {
        return Task::none();
    };
    let placements: Vec<_> = layout::visible_rows(state)
        .filter_map(|row| {
            let entries = row.catalog_entries();
            if entries.is_empty()
                || row.state != HomeRowState::Ready
                || !row.row_key.starts_with("collection_")
                || !row.valid_catalog(40)
            {
                return None;
            }
            let titles = entries
                .iter()
                .map(|entry| {
                    let summary = &entry.summary;
                    let library = summary.target.library.0.to_string();
                    surface.folders.iter().find(|f| {
                        f.id == library
                            && f.browsable()
                            && !f.is_private
                            && matches!(
                                f.family.as_str(),
                                "music" | "mixed_video"
                            )
                    })?;
                    Some(CatalogTitle::from(summary.clone()))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(CatalogShelf {
                key: row.row_key.clone(),
                label: row.title.clone(),
                titles,
                cards: vec![],
            })
        })
        .collect();
    let feed = &mut state.catalog.feed;
    feed.attached_visit = visit;
    let end = feed
        .rows
        .iter()
        .position(is_placed)
        .unwrap_or(feed.rows.len());
    if feed.rows[end..] == placements {
        return Task::none();
    }
    let replaced = end < feed.rows.len();
    feed.rows.truncate(end);
    feed.rows.extend(placements);
    let mut read = Task::none();
    if replaced {
        // An activation from a previous collection window must not resolve
        // by index to its replacement, including across an ACL refresh.
        let id = Uuid::new_v4();
        feed.id = id;
        feed.pictures = Default::default();
        if feed.fetching {
            read = Task::done(msg(Message::Feed(id, Event::Read)));
        }
    }
    Task::batch([read, art(state)])
}

pub(crate) fn attached_card<'a>(
    state: &'a State,
    section: &HomeRow,
    index: usize,
    carousel: crate::domains::ui::views::virtual_carousel::CarouselKey,
) -> Option<Element<'a, UiMessage>> {
    let feed = &state.catalog.feed;
    if feed.attached_visit != Some(layout::snapshot(state)?.catalog_visit) {
        return None;
    }
    let (_, shelves) = current(state)?;
    let at = shelves
        .iter()
        .position(|s| s.key == section.row_key && is_placed(s))?;
    let title = shelves[at].titles.get(index)?;
    let entry = &section.catalog_entries().get(index)?.summary;
    if title.target.library != entry.target.library.0.to_string()
        || title.target.item != entry.target.item.0.to_string()
    {
        return None;
    }
    shown(state, at, index, Some(carousel))
}
