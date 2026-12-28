//! Distance presentation over the existing Search session and query editor.
pub(super) mod controls;
pub mod history;
pub mod keyboard;
mod results;

use crate::{
    common::messages::DomainMessage,
    domains::{
        search::SearchMessage,
        ui::{
            search_sessions::{self, Focus, Message as Session, Route},
            shell_ui::search_keyboard,
            theme,
            types::ViewState,
            views::{components::primitives::COUCH_LIST, tenfoot::discovery},
            windows::focus::SEARCH_WINDOW_INPUT_ID,
        },
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use ferrex_player_kit::Icon;
use iced::{
    Alignment, Color, Element, Length, Padding, Size,
    widget::{
        column, container, opaque, responsive, row, scrollable, stack,
        text_input,
    },
};

pub fn view(state: &State) -> Element<'_, DomainMessage> {
    let content: Element<'_, DomainMessage> =
        responsive(move |bounds| scene(state, bounds)).into();
    content.map(move |message| {
        search_sessions::bind(
            state.domains.ui.state.search_sessions.active,
            message,
        )
    })
}

fn scene(state: &State, bounds: Size) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let sessions = &state.domains.ui.state.search_sessions;
    let search = &state.domains.search.state;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let short =
        sizes.viewport(bounds.width, bounds.height).design_height < 360.0;
    let full_history = history::is_full(state);
    let pad = sizes
        .scale(if short { 8.0 } else { 24.0 })
        .min(bounds.width * 0.04);
    if sessions.confirm_clear {
        // No active keyboard or history controls exist behind this modal.
        return opaque(
            container(history::confirmation(state))
                .padding(pad)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Color::BLACK.scale_alpha(0.78).into()),
                    ..Default::default()
                }),
        );
    }
    let builder = sessions.workspace.builder();
    let has_results = !search.results.is_empty()
        || (!builder && search.tab_result_count(search.media_tab).is_some())
        || search.is_searching
        || search.is_discovering
        || search.discovery.is_some()
        || search.error.is_some()
        || (builder && discovery::has_work(state))
        || matches!(
            state.domains.ui.state.view,
            ViewState::Search(Route::Results(_))
        );
    let back = controls::helper(
        state,
        Focus::Back.id(),
        Icon::ArrowLeft,
        "Back",
        Some(history::message(Session::Back)),
    );
    let heading: Element<'_, DomainMessage> = if full_history {
        let start = row![
            back,
            controls::action(
                state,
                Focus::New.id(),
                sessions.workspace.new_label(),
                Some(history::message(Session::New)),
                false
            ),
        ]
        .spacing(sizes.scale(16.0))
        .wrap();
        // Above the column that deletes single entries, so that Up from the
        // list leads to a new search and not here.
        let clear = controls::helper(
            state,
            Focus::Clear.id(),
            Icon::Trash2,
            "Clear history",
            sessions
                .can_clear()
                .then(|| history::message(Session::AskClear)),
        );
        let list = sizes.scale(COUCH_LIST + 16.0);
        container(row![container(start).width(Length::Fill), clear])
            .max_width(list)
            .into()
    } else {
        let action = if builder {
            let (label, command) = discovery::primary_action(state);
            controls::action(state, Focus::Discover.id(), label, command, false)
        } else {
            controls::action(
                state,
                Focus::Lookup.id(),
                "Search",
                (!search.query.trim().is_empty() && !search.is_searching)
                    .then_some(DomainMessage::Search(
                        SearchMessage::ExecuteSearch,
                    )),
                false,
            )
        };
        let editable =
            !builder || state.domains.ui.state.exploration.pending().is_none();
        let typing = search.tenfoot_keyboard.is_open();
        let (sign, word) = if typing {
            (Icon::Keyboard, "Hide keyboard")
        } else if builder {
            (Icon::Pencil, "Edit idea")
        } else {
            (Icon::Pencil, "Edit search")
        };
        let keyboard = editable.then(|| {
            if typing {
                search_keyboard::close_message(state)
            } else {
                DomainMessage::Search(SearchMessage::ShowTenFootKeyboard)
            }
        });
        let query = text_input(sessions.workspace.prompt(), &search.query)
            .id(SEARCH_WINDOW_INPUT_ID)
            .font(iced::Font::with_name("Inter"))
            .size(sizes.scale_font(28.0))
            .padding(sizes.scale(14.0))
            .on_input_maybe(editable.then_some(|value| {
                DomainMessage::Search(SearchMessage::UpdateQuery(value))
            }))
            .on_submit_maybe(
                search_sessions::editor_submit(state)
                    .map(DomainMessage::Search),
            )
            .style(theme::resolved_input_style(
                surfaces,
                theme::TextInput::style(),
            ));
        let query = crate::common::editable_input::editable(
            query,
            &search.query,
            iced::widget::Id::from(SEARCH_WINDOW_INPUT_ID),
        );
        column![
            row![back, query]
                .spacing(sizes.scale(18.0))
                .align_y(Alignment::Center),
            row![
                action,
                controls::helper(
                    state,
                    search_keyboard::TOGGLE_ID,
                    sign,
                    word,
                    keyboard
                ),
                controls::helper(
                    state,
                    Focus::History.id(),
                    Icon::History,
                    sessions.workspace.history_title(true),
                    Some(history::message(Session::History))
                ),
            ]
            .spacing(sizes.scale(12.0))
            .wrap(),
        ]
        .spacing(sizes.scale(14.0))
        .into()
    };
    let inspector = builder
        .then(|| discovery::inspector(state, sizes.scale))
        .flatten();
    let body: Element<'_, DomainMessage> = if full_history {
        history::view(state)
    } else if search.tenfoot_keyboard.is_open() && inspector.is_none() {
        responsive(move |work| {
            let keyboard = keyboard::view(state);
            let results = if has_results {
                results::view(state)
            } else {
                history::view(state)
            };
            if work.width >= sizes.scale(1500.0)
                && work.height >= sizes.scale(480.0)
            {
                row![
                    container(keyboard)
                        .width((work.width * 0.44).min(sizes.scale(860.0))),
                    results
                ]
                .spacing(sizes.scale(24.0))
                .height(Length::Fill)
                .into()
            } else {
                super::components::editor::with_keyboard(
                    results,
                    Some(
                        scrollable(keyboard)
                            .id("tenfoot-search-keyboard-scroll")
                            .height(Length::Fill)
                            .into(),
                    ),
                    work,
                    sizes.scale,
                )
            }
        })
        .into()
    } else if has_results {
        results::view(state)
    } else {
        history::view(state)
    };
    let contents: Element<'_, DomainMessage> = container(
        column![
            container(
                scrollable(heading)
                    .id("tenfoot-search-heading-scroll")
                    .height(Length::Shrink)
            )
            .max_height(bounds.height * if short { 0.28 } else { 0.6 }),
            body
        ]
        .spacing(sizes.scale(if short { 8.0 } else { 20.0 }))
        .height(Length::Fill),
    )
    .padding(Padding::from(pad))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(
            surfaces
                .background(ferrex_player_kit::tone::canvas())
                .into(),
        ),
        ..Default::default()
    })
    .into();
    if let Some(inspector) = inspector {
        // Keep the result/query trees and their native scroll/evidence state
        // mounted under the child. Its existing owner guards input and Back.
        let keyboard = search.tenfoot_keyboard.is_open().then(|| {
            scrollable(keyboard::view(state))
                .id("tenfoot-search-keyboard-scroll")
                .height(Length::Fill)
                .into()
        });
        let editor = super::components::editor::with_keyboard(
            inspector,
            keyboard,
            Size::new(
                (bounds.width - 2.0 * pad).max(1.0),
                (bounds.height - 2.0 * pad).max(1.0),
            ),
            sizes.scale,
        );
        let layer = opaque(
            container(
                container(editor)
                    .max_width(sizes.scale(1000.0))
                    .height(Length::Fill),
            )
            .padding(pad)
            .center_x(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Color::BLACK.scale_alpha(0.78).into()),
                ..Default::default()
            }),
        );
        stack![contents, layer].into()
    } else {
        stack![contents].into()
    }
}

#[cfg(test)]
mod tests;
