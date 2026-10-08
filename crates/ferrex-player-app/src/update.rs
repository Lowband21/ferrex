//! Root-level update composition for the Ferrex player app shell.

use iced::Task;

use crate::{common::messages::DomainMessage, state::State};

/// Route a root app message through the assembled player domain update graph.
pub fn update(
    state: &mut State,
    message: DomainMessage,
) -> Task<DomainMessage> {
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
            | crate::domains::ui::exploration::Message::CompareLuna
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
