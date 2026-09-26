use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::{
        update_handlers::window_update, window_ui::WindowUiMessage,
        windows::WindowKind,
    },
    state::State,
};
use iced::{Size, Task, window};

fn observe_main_window_mode(id: window::Id, size: Size) -> Task<DomainMessage> {
    window::mode(id).map(move |mode| {
        DomainMessage::Ui(
            WindowUiMessage::MainWindowModeObserved { id, size, mode }.into(),
        )
    })
}

pub fn update_window_ui(
    state: &mut State,
    message: WindowUiMessage,
) -> DomainUpdateResult {
    match message {
        WindowUiMessage::MainWindowOpened { id, position, size } => {
            if state
                .windows
                .get(WindowKind::Main)
                .is_some_and(|current| current != id)
                || state
                    .windows
                    .get_kind(id)
                    .is_some_and(|kind| kind != WindowKind::Main)
                || !valid_size(size)
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.windows.set(WindowKind::Main, id);
            let resized = window_update::handle_window_resized(state, size)
                .map(DomainMessage::Ui);
            let moved = window_update::handle_window_moved(state, position)
                .map(DomainMessage::Ui);
            DomainUpdateResult::task(Task::batch([
                resized,
                moved,
                observe_main_window_mode(id, size),
            ]))
        }
        WindowUiMessage::MainWindowResized { id, size } => {
            if state.windows.get(WindowKind::Main) == Some(id)
                && valid_size(size)
            {
                let resized = window_update::handle_window_resized(state, size)
                    .map(DomainMessage::Ui);
                DomainUpdateResult::task(Task::batch([
                    resized,
                    observe_main_window_mode(id, size),
                ]))
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }
        WindowUiMessage::MainWindowSizeObserved {
            id,
            observed_at_size,
            size,
        } => {
            if state.window_size != observed_at_size {
                return DomainUpdateResult::task(Task::none());
            }
            update_window_ui(
                state,
                WindowUiMessage::MainWindowResized { id, size },
            )
        }
        WindowUiMessage::MainWindowModeObserved { id, size, mode } => {
            DomainUpdateResult::task(
                window_update::handle_main_window_mode_observed(
                    state, id, size, mode,
                )
                .map(DomainMessage::Ui),
            )
        }
        WindowUiMessage::WindowResized(size) => DomainUpdateResult::task(
            window_update::handle_window_resized(state, size)
                .map(DomainMessage::Ui),
        ),
        WindowUiMessage::WindowMoved(position) => DomainUpdateResult::task(
            window_update::handle_window_moved(state, position)
                .map(DomainMessage::Ui),
        ),
    }
}

fn valid_size(size: Size) -> bool {
    size.width.is_finite()
        && size.height.is_finite()
        && size.width > 0.0
        && size.height > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn real_window_observations_sync_geometry_and_fullscreen_consumers() {
        let mut state = State::default();
        let id = window::Id::unique();
        let size = Size::new(1280.0, 720.0);
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowOpened {
                id,
                position: None,
                size,
            },
        ));
        assert_eq!(state.windows.get(WindowKind::Main), Some(id));
        assert_eq!(state.window_size, size);
        assert_eq!(state.domains.ui.state.window_size, size);
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowModeObserved {
                id,
                size,
                mode: window::Mode::Fullscreen,
            },
        ));
        assert!(state.is_fullscreen);
        assert!(state.domains.ui.state.is_fullscreen);
        assert!(state.domains.player.state.is_fullscreen);
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowModeObserved {
                id,
                size,
                mode: window::Mode::Hidden,
            },
        ));
        assert!(
            state.is_fullscreen && state.domains.player.state.is_fullscreen
        );
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowModeObserved {
                id,
                size,
                mode: window::Mode::Windowed,
            },
        ));
        assert!(!state.is_fullscreen);
        assert!(!state.domains.ui.state.is_fullscreen);
        assert!(!state.domains.player.state.is_fullscreen);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn delayed_queries_and_other_windows_cannot_overwrite_current_geometry()
     {
        let mut state = State::default();
        let id = window::Id::unique();
        let other = window::Id::unique();
        let old_size = Size::new(1280.0, 720.0);
        let size = Size::new(1600.0, 900.0);
        state.windows.set(WindowKind::Main, id);
        state.windows.set(WindowKind::Search, other);
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowResized { id, size },
        ));
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowModeObserved {
                id,
                size,
                mode: window::Mode::Fullscreen,
            },
        ));
        for message in [
            WindowUiMessage::MainWindowOpened {
                id: other,
                position: None,
                size: old_size,
            },
            WindowUiMessage::MainWindowResized {
                id: other,
                size: old_size,
            },
            WindowUiMessage::MainWindowResized {
                id,
                size: Size::new(0.0, 0.0),
            },
            WindowUiMessage::MainWindowSizeObserved {
                id,
                observed_at_size: old_size,
                size: old_size,
            },
            WindowUiMessage::MainWindowModeObserved {
                id,
                size: old_size,
                mode: window::Mode::Windowed,
            },
            WindowUiMessage::MainWindowModeObserved {
                id: other,
                size,
                mode: window::Mode::Windowed,
            },
        ] {
            drop(update_window_ui(&mut state, message));
            assert_eq!(state.windows.get(WindowKind::Main), Some(id));
            assert_eq!(state.window_size, size);
            assert_eq!(state.domains.ui.state.window_size, size);
            assert!(state.is_fullscreen);
            assert!(state.domains.ui.state.is_fullscreen);
            assert!(state.domains.player.state.is_fullscreen);
        }
        state.windows.set(WindowKind::Main, window::Id::unique());
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::MainWindowSizeObserved {
                id,
                observed_at_size: size,
                size: old_size,
            },
        ));
        assert_eq!(state.window_size, size);
    }
}
