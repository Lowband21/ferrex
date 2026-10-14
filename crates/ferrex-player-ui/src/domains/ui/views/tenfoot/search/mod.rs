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
            types::ViewState,
            views::tenfoot::discovery,
            windows::focus::SEARCH_WINDOW_INPUT_ID,
        },
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use iced::{
    Alignment, Color, Element, Length, Padding, Size,
    widget::{column, container, opaque, responsive, row, text_input},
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
    let full_history = history::is_full(state);
    let pad = sizes.scale(24.0).min(bounds.width * 0.04);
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
    let has_results = !search.results.is_empty()
        || search.is_searching
        || search.is_discovering
        || search.discovery.is_some()
        || search.error.is_some()
        || discovery::has_work(state)
        || matches!(
            state.domains.ui.state.view,
            ViewState::Search(Route::Results(_))
        );
    let back = controls::action(
        state,
        Focus::Back.id(),
        "Back",
        Some(history::message(Session::Back)),
        false,
    );
    let heading: Element<'_, DomainMessage> = if full_history {
        row![
            back,
            controls::action(
                state,
                Focus::New.id(),
                "New search",
                Some(history::message(Session::Fresh)),
                false
            ),
            controls::action(
                state,
                Focus::Clear.id(),
                "Clear history",
                (!sessions.rows.is_empty())
                    .then(|| history::message(Session::AskClear)),
                false
            )
        ]
        .spacing(sizes.scale(16.0))
        .wrap()
        .into()
    } else {
        let (discover_label, discover_action) =
            discovery::primary_action(state);
        let query = text_input("Titles, people, or an idea…", &search.query)
            .id(SEARCH_WINDOW_INPUT_ID)
            .font(iced::Font::with_name("Inter"))
            .size(sizes.scale_font(28.0))
            .padding(sizes.scale(14.0))
            .on_input(|value| {
                DomainMessage::Search(SearchMessage::UpdateQuery(value))
            })
            .on_submit(DomainMessage::Search(SearchMessage::ExecuteSearch))
            .style(move |theme, status| {
                let mut style = text_input::default(theme, status);
                style.background = surfaces.surface(controls::PANEL).into();
                style.value = surfaces.primary(controls::WHITE);
                style.placeholder = surfaces.secondary(controls::MUTED);
                style.selection = crate::domains::ui::theme::design_accent();
                style
            });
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
                controls::action(
                    state,
                    Focus::Lookup.id(),
                    "Search",
                    (!search.query.trim().is_empty() && !search.is_searching)
                        .then_some(DomainMessage::Search(
                            SearchMessage::ExecuteSearch
                        )),
                    false
                ),
                controls::action(
                    state,
                    Focus::Discover.id(),
                    discover_label,
                    discover_action,
                    false
                ),
                controls::action(
                    state,
                    "tenfoot-search-edit",
                    if search.tenfoot_keyboard.is_open() {
                        "Hide keyboard"
                    } else {
                        "Edit query"
                    },
                    Some(DomainMessage::Search(
                        if search.tenfoot_keyboard.is_open() {
                            SearchMessage::HideTenFootKeyboard
                        } else {
                            SearchMessage::ShowTenFootKeyboard
                        }
                    )),
                    false
                ),
                controls::action(
                    state,
                    Focus::History.id(),
                    "History",
                    Some(history::message(Session::History)),
                    false
                ),
            ]
            .spacing(sizes.scale(12.0))
            .wrap(),
        ]
        .spacing(sizes.scale(14.0))
        .into()
    };
    let work_height = (bounds.height - sizes.scale(172.0) - pad * 2.0).max(1.0);
    let body: Element<'_, DomainMessage> = if full_history {
        history::view(state)
    } else if search.tenfoot_keyboard.is_open() {
        let keyboard = keyboard::view(state);
        if bounds.width >= sizes.scale(1500.0)
            && work_height >= sizes.scale(480.0)
        {
            let width = (bounds.width * 0.44).min(sizes.scale(860.0));
            row![
                container(keyboard).width(width),
                if has_results {
                    results::view(state)
                } else {
                    history::view(state)
                }
            ]
            .spacing(sizes.scale(24.0))
            .height(Length::Fill)
            .into()
        } else {
            column![
                container(
                    iced::widget::scrollable(keyboard)
                        .id("tenfoot-search-keyboard-scroll")
                )
                .max_height(work_height * 0.52),
                if has_results {
                    results::view(state)
                } else {
                    history::view(state)
                },
            ]
            .spacing(sizes.scale(18.0))
            .height(Length::Fill)
            .into()
        }
    } else if has_results {
        results::view(state)
    } else {
        history::view(state)
    };
    let contents: Element<'_, DomainMessage> = container(
        column![heading, body]
            .spacing(sizes.scale(20.0))
            .height(Length::Fill),
    )
    .padding(Padding::from(pad))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(surfaces.background(controls::INK).into()),
        ..Default::default()
    })
    .into();
    contents
}

#[cfg(test)]
mod tests;
