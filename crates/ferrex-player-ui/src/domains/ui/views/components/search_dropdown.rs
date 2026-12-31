//! Reuse the same editors for native windows and overlay routes.
use super::search_input_scope::{Keys, considered_id};
use crate::{
    common::messages::DomainMessage as Message,
    domains::ui::views::{header, tenfoot},
    state::State,
};
use iced::{
    Element, Length,
    widget::{Space, column},
};

pub fn view_search_overlay(state: &State) -> Option<Element<'_, Message>> {
    if state.interface_mode.is_tenfoot() {
        return Some(tenfoot::search::view(state));
    }

    Some(desktop_scope(
        state,
        column![
            Space::new().height(header::actual_height(state)),
            super::search_workspace::view(state, false),
        ]
        .height(Length::Fill)
        .into(),
    ))
}

pub(crate) fn desktop_scope<'a>(
    state: &'a State,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    let keys = own_keys(state);
    scope_with_navigation(state, content, keys, false)
}

/// Which keys a page of the desktop keeps for itself.
fn own_keys(state: &State) -> Keys {
    if state.domains.ui.state.search_sessions.workspace.builder() {
        Keys::Draft
    } else {
        Keys::Titles
    }
}

/// Retain measured result/card scroll, native text selection and IME while the
/// outer ten-foot wrapper and named action widgets own navigation/activation.
pub(crate) fn scroll_only_scope<'a>(
    state: &'a State,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    scope_with_navigation(state, content, Keys::Rest, false)
}
fn scope_with_navigation<'a>(
    state: &'a State,
    content: Element<'a, Message>,
    keys: Keys,
    detached: bool,
) -> Element<'a, Message> {
    let search = &state.domains.search.state;
    let viewport = detached
        .then(|| crate::domains::ui::search_surface::viewport::identity(state))
        .flatten();
    let (offset, cards) = viewport
        .map(|identity| {
            crate::domains::ui::search_surface::viewport::position(
                state, identity,
            )
        })
        .unwrap_or((search.window_scroll_offset, &search.card_scroll_offsets));
    let considered = match keys {
        Keys::Draft => {
            let draft = &state.domains.ui.state.exploration;
            draft.displayed_considered_results()
        }
        Keys::Titles | Keys::Rest => &[],
    };
    let tabs = crate::domains::ui::catalog::search::tabs(state);
    let extra = tabs.filter(|tabs| tabs.shows_results());
    let offset = extra.map_or(offset, |tabs| tabs.position(state, detached));
    super::search_input_scope::scope(
        content,
        extra.map_or(search.escape_pending, |t| t.cursor.is_some()),
        extra.map_or_else(
            || search.visible_result_indices(),
            |t| (0..t.length).collect(),
        ),
        considered
            .iter()
            .map(|(id, _)| considered_id(*id))
            .collect(),
        offset,
        extra.map_or(search.selected_index, |t| t.cursor),
        cards,
        search
            .results
            .iter()
            .filter(|result| {
                extra.is_none()
                    && !result.is_episode_match
                    && search.visible_result(result)
            })
            .flat_map(|result| {
                [
                    format!("search-reading:{}", result.group_id),
                    format!("search-episodes:{}", result.group_id),
                ]
            })
            .collect(),
        search.media_tab,
        tabs,
        keys,
        viewport,
    )
}

pub fn view_search_window(state: &State) -> Element<'_, Message> {
    scope_with_navigation(
        state,
        super::search_workspace::view(state, true),
        own_keys(state),
        true,
    )
}

pub fn view_search_fullscreen(state: &State) -> Element<'_, Message> {
    if state.interface_mode.is_tenfoot() {
        tenfoot::search::view(state)
    } else {
        view_search_window(state)
    }
}
