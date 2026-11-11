//! Root-level update composition for the Ferrex player app shell.

use iced::Task;

use crate::{common::messages::DomainMessage, state::State};

/// Route a root app message through the assembled player domain update graph.
pub fn update(
    state: &mut State,
    message: DomainMessage,
) -> Task<DomainMessage> {
    // A local window's explicit Quit remains usable while auth expires or an
    // endpoint drains. Those envelopes govern content, not closing this host.
    if let Some(window) = quit_window(&message) {
        return if state.windows.get(
            crate::domains::ui::windows::WindowKind::Main,
        ) == Some(window)
        {
            iced::exit()
        } else {
            Task::none()
        };
    }
    // One fence (D6): the connection lifecycle's epoch. An output of a task
    // started under another epoch is dropped; this update's outputs carry the
    // epoch it ends with, so the lifecycle's own effects for a new epoch
    // (and the new services' first requests) are admitted.
    let Some(message) =
        ferrex_player_ui::endpoint::admit(message, state.connection.epoch())
    else {
        return Task::none();
    };
    if let DomainMessage::WindowFocusObserved { window, focused } = message {
        return ferrex_player_ui::domains::ui::windows::observe_window_focus(
            state, window, focused,
        );
    }
    let task = route(state, message);
    ferrex_player_ui::endpoint::fence(task, state.connection.epoch())
}

fn route(state: &mut State, message: DomainMessage) -> Task<DomainMessage> {
    if let DomainMessage::Endpoint(message) = message {
        return update_endpoint(state, message);
    }
    if state.endpoint.draining() {
        // The receiver's work belongs to the services being drained: fence
        // it by their epoch, which ends if this progress replaces them.
        let epoch = state.connection.epoch();
        let Some(task) =
            ferrex_player_ui::companion_receiver_root::endpoint_drain_message(
                state, message,
            )
        else {
            return Task::none();
        };
        let progress = update_endpoint(
            state,
            ferrex_player_ui::endpoint::Message::DrainProgress,
        );
        return Task::batch([
            ferrex_player_ui::endpoint::fence(task, epoch),
            progress,
        ]);
    }
    #[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
    if crate::evaluation_transport::requested() {
        state.domains.ui.state.exploration.diagnostics.enabled = true;
    }
    #[cfg(all(target_os = "linux", feature = "discovery-diagnostics"))]
    if crate::evaluation_transport::requested() && matches!(message,
        DomainMessage::Search(crate::domains::search::messages::SearchMessage::Discover)
        | DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Exploration(
            crate::domains::ui::exploration::Message::Start
            | crate::domains::ui::exploration::Message::Continue
            | crate::domains::ui::exploration::Message::DiscoverPrimary
            | crate::domains::ui::exploration::Message::RetryFailed
            | crate::domains::ui::exploration::Message::RetryFailedWithPrimary
            | crate::domains::ui::exploration::Message::SubmitEditedFailed
            | crate::domains::ui::exploration::Message::Create
            | crate::domains::ui::exploration::Message::SubmitRefinement
            | crate::domains::ui::exploration::Message::CompareLocal
            | crate::domains::ui::exploration::Message::CompareHosted
            | crate::domains::ui::exploration::Message::Retry))) {
        state.domains.search.state.error = Some("Discovery is controlled by the research inbox in this session.".into());
        return Task::none();
    }
    if let DomainMessage::DesignPreview(message) = message {
        return crate::design_preview::update(state, message);
    }
    if let Some(task) =
        crate::collection_continuation_preview::before_navigation(
            state, &message,
        )
    {
        return task;
    }
    let continuation_return =
        crate::collection_continuation_preview::return_ticket(state, &message);
    if let Some(task) = crate::pair_preview::before_navigation(state, &message)
    {
        return task;
    }
    let pair_return = crate::pair_preview::return_ticket(state, &message);
    if let Some(task) =
        crate::curation_preview::observe_navigation(state, &message)
    {
        return task;
    }
    let atmosphere_return = matches!(
        message,
        DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Shell(
            crate::domains::ui::shell_ui::UiShellMessage::NavigateBack
        ))
    ) && matches!(
        state.domains.ui.state.view,
        crate::domains::ui::types::ViewState::MovieDetail { .. }
            | crate::domains::ui::types::ViewState::SeriesDetail { .. }
    );
    let generation = state.design_preview.as_ref().map(|p| p.generation);
    let task = ferrex_player_ui::update::update(state, message);
    let pair_task = crate::pair_preview::after_navigation(state, pair_return);
    let continuation_task =
        crate::collection_continuation_preview::after_navigation(
            state,
            continuation_return,
        );
    let atmosphere_task =
        crate::atmosphere_preview::after_navigation(state, atmosphere_return);
    let task =
        Task::batch([task, pair_task, continuation_task, atmosphere_task]);
    if let Some(generation) = generation {
        crate::design_preview::fence(task, generation)
    } else {
        task
    }
}

fn update_endpoint(
    state: &mut State,
    message: ferrex_player_ui::endpoint::Message,
) -> Task<DomainMessage> {
    let original_epoch = state.connection.epoch();
    let input_generation = state.focus.input_generation();
    let focused_window = state.windows.focused;
    let task = crate::app::bootstrap::endpoint::update_staged(
        state,
        message,
        ferrex_player_ui::companion_receiver_root::begin_endpoint_drain,
        ferrex_player_ui::companion_receiver_root::endpoint_drain_status,
        ferrex_player_ui::endpoint::close_local_presentations,
        crate::app::bootstrap::endpoint::preserve_local_shell,
    );
    if state.connection.epoch() != original_epoch {
        // The services were replaced (`ServerChosen` started a new epoch).
        // Native focus remains a fact of the retained window. Keep only an ID
        // still registered by the new factory, never a closed search/overlay.
        state.windows.focused =
            focused_window.filter(|id| state.windows.get_kind(*id).is_some());
        state.focus.rebind_input_lifetime(input_generation);
    }
    ferrex_player_ui::common::input_focus::synchronize(state);
    ferrex_player_ui::domains::ui::shell_ui::tenfoot::synchronize_controller(
        state,
    );
    task
}

fn quit_window(message: &DomainMessage) -> Option<iced::window::Id> {
    let mut message = message;
    loop {
        match message {
            DomainMessage::QuitRequested { window } => return Some(*window),
            DomainMessage::EndpointScoped { message: inner, .. }
            | DomainMessage::ContentScoped { message: inner, .. } => {
                message = inner;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
#[path = "update/endpoint_tests.rs"]
mod endpoint_tests;

#[cfg(test)]
mod quit_tests {
    use super::*;
    use iced::futures::StreamExt;

    #[tokio::test]
    async fn quit_current_window_survives_endpoint_retirement_and_old_windows_cannot_exit()
     {
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        let window = iced::window::Id::unique();
        state
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, window);
        state.endpoint.stage_selection(
            ferrex_player_ui::endpoint::PendingSelection {
                destination: "http://127.0.0.1:10".into(),
                original_endpoint: "http://127.0.0.1:9".into(),
                original_account: None,
            },
        );
        let retired = state.connection.epoch() - 1;
        let task = update(
            &mut state,
            DomainMessage::EndpointScoped {
                epoch: retired,
                message: Box::new(DomainMessage::ContentScoped {
                    authority: crate::common::messages::ContentTaskAuthority {
                        authority: ferrex_player_ui::connection::presentation::Authority {
                            account: ferrex_player_ui::connection::presentation::AccountKey(
                                uuid::Uuid::new_v4().to_string(),
                            ),
                            server: ferrex_player_ui::connection::presentation::ServerKey(
                                "http://127.0.0.1:9".into(),
                            ),
                            epoch: 0,
                            corpus_revision: 0,
                        },
                        account_id: uuid::Uuid::new_v4(),
                        server_url: "http://127.0.0.1:9".into(),
                        snapshot: None,
                    },
                    message: Box::new(DomainMessage::QuitRequested { window }),
                }),
            },
        );
        let mut actions = iced_runtime::task::into_stream(task).unwrap();
        assert!(matches!(
            actions.next().await,
            Some(iced_runtime::Action::Exit)
        ));
        assert!(actions.next().await.is_none());

        let task = update(
            &mut state,
            DomainMessage::QuitRequested {
                window: iced::window::Id::unique(),
            },
        );
        assert!(iced_runtime::task::into_stream(task).is_none());
    }
}
