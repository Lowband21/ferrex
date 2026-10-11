use crate::common::messages::DomainMessage;
use crate::domains::library::LibrariesLoadState;
use crate::domains::ui::{shell_ui::UiShellMessage, types::ViewState};
use crate::state::State;
use ferrex_player_search::messages::subscriptions::{
    SearchSubscriptionInputs, subscriptions_active,
};
use iced::Subscription;
use iced::event;
use iced::keyboard::{self, Key};

/// Open Search only through an explicit shortcut on a content-browsing route.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if state.domains.ui.state.collection_save.visible
        || crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
    {
        return Subscription::none();
    }
    // Only enable search keyboard listening after libraries have successfully loaded
    // and the current UI route can open search. This prevents the search window
    // from popping up during login while keeping the lower search crate free of
    // Iced event types.
    if !subscriptions_active(SearchSubscriptionInputs {
        libraries_loaded: matches!(
            state.domains.library.state.load_state,
            LibrariesLoadState::Succeeded { .. }
        ),
        search_context: is_search_context(&state.domains.ui.state.view),
        search_mode: state.domains.search.state.mode,
        presentation_open: state.domains.search.state.presentation.is_open(),
        tenfoot: state.interface_mode.is_tenfoot(),
        tenfoot_keyboard_open: state
            .domains
            .search
            .state
            .tenfoot_keyboard
            .is_open(),
    }) {
        return Subscription::none();
    }

    event::listen_with(desktop_search_key_handler)
}

fn desktop_search_key_handler(
    event: iced::Event,
    status: iced::event::Status,
    _id: iced::window::Id,
) -> Option<DomainMessage> {
    if status == event::Status::Captured || !is_search_shortcut(&event) {
        return None;
    }
    Some(DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into()))
}

/// Shared with the open Search surface, where Ctrl+F returns focus to its query.
pub(crate) fn is_search_shortcut(event: &iced::Event) -> bool {
    matches!(event, iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: Key::Character(value), modifiers, repeat: false, ..
    }) if value.eq_ignore_ascii_case("f")
        && modifiers.control()
        && !modifiers.alt()
        && !modifiers.logo()
        && !modifiers.shift())
}

fn is_search_context(view: &ViewState) -> bool {
    matches!(
        view,
        ViewState::Library
            | ViewState::Channels
            | ViewState::CollectionDetail { .. }
            | ViewState::MovieDetail { .. }
            | ViewState::SeriesDetail { .. }
            | ViewState::SeasonDetail { .. }
            | ViewState::EpisodeDetail { .. }
    )
}
