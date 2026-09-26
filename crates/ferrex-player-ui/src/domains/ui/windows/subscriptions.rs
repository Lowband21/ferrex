use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        shell_ui::UiShellMessage, window_ui::WindowUiMessage,
        windows::WindowKind,
    },
    state::State,
};

use iced::Subscription;

pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    let mut subs: Vec<Subscription<DomainMessage>> = Vec::new();

    subs.push(iced::window::close_events().map(|id| {
        DomainMessage::Ui(UiShellMessage::RawWindowClosed(id).into())
    }));

    // If the main window Id is not known yet (single-window mode),
    // capture the first Opened event and record it.
    if state.windows.get(WindowKind::Main).is_none() {
        subs.push(iced::window::events().map(|(id, event)| match event {
            iced::window::Event::Opened { position, size } => DomainMessage::Ui(
                WindowUiMessage::MainWindowOpened { id, position, size }.into(),
            ),
            _ => DomainMessage::NoOp,
        }));
    }

    if let Some(main_id) = state.windows.get(WindowKind::Main) {
        subs.push(iced::window::events().with(main_id).map(
            |(tracked_id, (id, event))| {
                match event {
                    iced::window::Event::Moved(position)
                        if id == tracked_id =>
                    {
                        DomainMessage::Ui(
                            WindowUiMessage::WindowMoved(Some(position)).into(),
                        )
                    }
                    iced::window::Event::Opened { position, size }
                        if id == tracked_id =>
                    {
                        DomainMessage::Ui(
                            WindowUiMessage::MainWindowOpened {
                                id,
                                position,
                                size,
                            }
                            .into(),
                        )
                    }
                    iced::window::Event::Resized(size) if id == tracked_id => {
                        DomainMessage::Ui(
                            WindowUiMessage::MainWindowResized { id, size }
                                .into(),
                        )
                    }
                    iced::window::Event::Focused if id == tracked_id => {
                        DomainMessage::Ui(
                            UiShellMessage::MainWindowFocused.into(),
                        )
                    }
                    iced::window::Event::Unfocused if id == tracked_id => {
                        DomainMessage::Ui(
                            UiShellMessage::MainWindowUnfocused.into(),
                        )
                    }
                    _ => DomainMessage::NoOp,
                }
            },
        ));
    }

    if let Some(search_id) = state.search_window_id {
        subs.push(iced::window::events().with(search_id).map(
            |(tracked_id, (id, event))| match event {
                iced::window::Event::Focused if id == tracked_id => {
                    DomainMessage::Ui(UiShellMessage::FocusSearchInput.into())
                }
                _ => DomainMessage::NoOp,
            },
        ));
    }

    if let Some(overlay_id) = state.windows.get(WindowKind::PlayerOverlay) {
        subs.push(iced::window::events().with(overlay_id).map(
            |(tracked_id, (id, event))| match event {
                iced::window::Event::Resized(size) if id == tracked_id => {
                    DomainMessage::Ui(
                        UiShellMessage::PlayerOverlayResized(id, size).into(),
                    )
                }
                iced::window::Event::Focused if id == tracked_id => {
                    DomainMessage::Ui(
                        UiShellMessage::PlayerOverlayFocused.into(),
                    )
                }
                _ => DomainMessage::NoOp,
            },
        ));
        // `exit_on_close_request` is disabled for this window so presenter
        // detach and host-lease release run before native destruction.
        subs.push(iced::window::close_requests().with(overlay_id).map(
            |(tracked_id, id)| {
                if id == tracked_id {
                    DomainMessage::Ui(UiShellMessage::ClosePlayerOverlay.into())
                } else {
                    DomainMessage::NoOp
                }
            },
        ));
    }

    Subscription::batch(subs)
}
