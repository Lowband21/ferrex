//! Settings owns page Escape only after its child surface yields the event.
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        settings::{SettingsSection, sections::theme::background},
        ui::{
            settings_ui::SettingsUiMessage, shell_ui::UiShellMessage,
            types::ViewState, windows::WindowKind,
        },
    },
    state::State,
};
use iced::{Event, Subscription, Task, event, keyboard, window};

pub(crate) fn owner(state: &State) -> Option<window::Id> {
    (!state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::UserSettings)
        && !state.domains.search.state.presentation.is_open())
    .then(|| state.windows.get(WindowKind::Main))
    .flatten()
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    let Some(owner) = owner(state) else {
        return Subscription::none();
    };
    event::listen_with(ignored_escape_window).with(owner).map(
        |(owner, window)| {
            escape_for_owner(owner, window).unwrap_or(DomainMessage::NoOp)
        },
    )
}

pub(crate) fn ignored_escape_window(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<window::Id> {
    if status != event::Status::Ignored {
        return None;
    }
    matches!(event, Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(keyboard::key::Named::Escape),
        modifiers, repeat: false, ..
    }) if modifiers.is_empty())
    .then_some(window)
}

pub(crate) fn escape_for_owner(
    owner: window::Id,
    window: window::Id,
) -> Option<DomainMessage> {
    (window == owner)
        .then(|| DomainMessage::Ui(SettingsUiMessage::Escape(window).into()))
}

pub(crate) fn update(
    state: &mut State,
    window: window::Id,
) -> DomainUpdateResult {
    if owner(state) != Some(window) {
        return DomainUpdateResult::task(Task::none());
    }
    // Recheck children in case a modal opened after the keyboard event was queued.
    if state.domains.settings.workspace.confirm.is_some()
        || (state.domains.settings.current_section
            == SettingsSection::Libraries
            && state.domains.library.state.library_form_data.is_some()
            && state.domains.library.state.media_root_browser.visible)
        || state.domains.ui.state.collection_save.visible
        || crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
    {
        return DomainUpdateResult::task(Task::none());
    }
    // This legacy overlay has no keyboard scope; use its existing Cancel action.
    if state
        .domains
        .ui
        .state
        .library_maintenance_confirmation
        .is_some()
    {
        return DomainUpdateResult::task(Task::done(DomainMessage::Ui(
            SettingsUiMessage::HideLibraryMaintenanceConfirm.into(),
        )));
    }
    if state.domains.ui.state.artwork.editor.is_none()
        && background::on_appearance(state)
    {
        return background::update(state, background::Message::Escape);
    }
    // Dispatch the same command as the header Back button, through normal UI routing.
    DomainUpdateResult::task(Task::done(DomainMessage::Ui(
        UiShellMessage::NavigateBack.into(),
    )))
}
