//! The canonical session index rendered for distance; no second history store.
use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        messages::UiMessage,
        search_sessions::{Focus, Message, Route},
        types::ViewState,
    },
    state::State,
};
use iced::{
    Alignment, Element, Length,
    widget::{column, container, row, scrollable},
};

// Same page contract as the existing session controller and focus order.
const PAGE_SIZE: usize = 20;

pub(super) fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(UiMessage::SearchSession(message))
}

pub fn is_full(state: &State) -> bool {
    matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::History)
    )
}

pub fn view(state: &State) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let sessions = &state.domains.ui.state.search_sessions;
    let full = is_full(state);
    let start = if full {
        (sessions.page * PAGE_SIZE).min(sessions.rows.len())
    } else {
        0
    };
    let end =
        (start + if full { PAGE_SIZE } else { 5 }).min(sessions.rows.len());
    let mut content = column![controls::label(
        state,
        if full {
            "Exploration history"
        } else {
            "Recent explorations"
        },
        30.0,
        false
    )]
    .spacing(sizes.scale(14.0));
    if sessions.loading {
        content = content.push(controls::label(
            state,
            "Loading history…",
            24.0,
            true,
        ));
    }
    if let Some(error) = &sessions.error {
        content = content.push(controls::label(state, error, 24.0, true));
    }
    if sessions.rows.is_empty() && !sessions.loading {
        content =
            content.push(controls::label(state, "No history yet", 24.0, true));
    }
    for entry in &sessions.rows[start..end] {
        let date = chrono::DateTime::from_timestamp_millis(entry.timestamp())
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%b %-d · %-I:%M %p")
                    .to_string()
            })
            .unwrap_or_default();
        let open = Focus::Open(entry.id);
        let delete = Focus::Delete(entry.id);
        let entry_content = column![
            controls::action(
                state,
                open.id(),
                entry.label().into_owned(),
                Some(message(Message::Resume(entry.id))),
                false
            ),
            controls::label(
                state,
                format!(
                    "{} · {date}",
                    if entry.discover { "Discover" } else { "Search" }
                ),
                20.0,
                true
            ),
        ]
        .spacing(sizes.scale(6.0));
        content = content.push(
            row![
                container(entry_content).width(Length::Fill),
                controls::action(
                    state,
                    delete.id(),
                    "Delete",
                    Some(message(Message::Delete(entry.id))),
                    false
                ),
            ]
            .spacing(sizes.scale(16.0))
            .align_y(Alignment::Center),
        );
    }
    if full {
        let pages = sessions.rows.len().div_ceil(PAGE_SIZE).max(1);
        content = content.push(
            row![
                controls::action(
                    state,
                    Focus::Previous.id(),
                    "Previous",
                    (sessions.page > 0).then(|| message(Message::Page(
                        sessions.page.saturating_sub(1)
                    ))),
                    false
                ),
                controls::label(
                    state,
                    format!("{} / {pages}", sessions.page + 1),
                    22.0,
                    true
                ),
                controls::action(
                    state,
                    Focus::Next.id(),
                    "Next",
                    (sessions.page + 1 < pages)
                        .then(|| message(Message::Page(sessions.page + 1))),
                    false
                ),
            ]
            .spacing(sizes.scale(20.0))
            .align_y(Alignment::Center)
            .wrap(),
        );
    }
    scrollable(
        container(content)
            .padding(sizes.scale(16.0))
            .width(Length::Fill),
    )
    .id("history-scroll")
    .height(Length::Fill)
    .into()
}

pub fn confirmation(state: &State) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let content = column![
        controls::label(
            state,
            "Clear this device’s exploration history?",
            32.0,
            false
        ),
        controls::label(state, "Saved collections stay.", 24.0, true),
        row![
            controls::action(
                state,
                Focus::Cancel.id(),
                "Cancel",
                Some(message(Message::CancelClear)),
                false
            ),
            controls::action(
                state,
                Focus::Confirm.id(),
                "Clear history",
                Some(message(Message::Clear)),
                false
            ),
        ]
        .spacing(sizes.scale(20.0))
        .wrap(),
    ]
    .spacing(sizes.scale(24.0));
    container(content)
        .padding(sizes.scale(32.0))
        .max_width(sizes.scale(900.0))
        .style(|_| container::Style {
            background: Some(controls::PANEL.into()),
            ..Default::default()
        })
        .into()
}
