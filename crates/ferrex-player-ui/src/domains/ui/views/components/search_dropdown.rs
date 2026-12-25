//! Reuse the same editors for native windows and overlay routes.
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
    scope_with_navigation(state, content, true, false)
}

/// Retain measured result/card scroll, native text selection and IME while the
/// outer ten-foot wrapper and named action widgets own navigation/activation.
pub(crate) fn scroll_only_scope<'a>(
    state: &'a State,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    scope_with_navigation(state, content, false, false)
}
fn scope_with_navigation<'a>(
    state: &'a State,
    content: Element<'a, Message>,
    navigation: bool,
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
    super::search_input_scope::scope(
        content,
        search.escape_pending,
        search.visible_result_indices(),
        offset,
        search.selected_index,
        cards,
        search
            .results
            .iter()
            .filter(|result| {
                !result.is_episode_match && search.visible_result(result)
            })
            .flat_map(|result| {
                [
                    format!("search-reading:{}", result.group_id),
                    format!("search-episodes:{}", result.group_id),
                ]
            })
            .collect(),
        search.media_tab,
        navigation,
        viewport,
    )
}

pub fn view_search_window(state: &State) -> Element<'_, Message> {
    scope_with_navigation(
        state,
        super::search_workspace::view(state, true),
        true,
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
