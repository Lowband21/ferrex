//! Exercise the visible couch controls, including recovery without any cards.
use super::*;
use crate::{
    domains::ui::{
        exploration::{
            self, Message as Exploration,
            journal::{Command, Journal, Pending},
        },
        messages::UiMessage,
    },
    state::InterfaceMode,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryAuthority, DiscoveryRequest,
};
use iced_test::{Simulator, selector};
use uuid::Uuid;

fn state() -> State {
    let mut state = State::new("http://fixture.invalid".into());
    state.interface_mode = InterfaceMode::TenFoot;
    state.domains.search.state.query = "A quiet evening".into();
    // The fresh ten-foot overlay retains its underlying Library caller.
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state
}

fn pending(state: &mut State) -> Uuid {
    let request_id = Uuid::new_v4();
    let mut journal = Journal::new(
        state.server_url.clone(),
        DiscoveryAuthority {
            owner_id: Uuid::new_v4(),
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
        },
    );
    journal.pending = Some(Pending {
        command: Command::Discover(DiscoveryRequest {
            request_id,
            prompt: state.domains.search.state.query.clone(),
            pipeline: Default::default(),
            library_ids: vec![],
            filters: Default::default(),
            reference_media_ids: vec![],
            pinned_media_ids: vec![],
            target_count: 12,
            use_watch_history: false,
            language: None,
        }),
        cancel_requested: false,
        rejection: None,
    });
    state.domains.ui.state.exploration.journal = Some(journal);
    request_id
}

fn click(state: &State, id: impl Into<iced::widget::Id>) -> Vec<Exploration> {
    let mut ui = Simulator::with_size(
        iced::Settings::default(),
        Size::new(1920.0, 1080.0),
        view(state),
    );
    ui.click(selector::id(id)).unwrap();
    ui.into_messages()
        .filter_map(|message| {
            let DomainMessage::Ui(UiMessage::SearchSession(Session::Forward {
                id,
                message,
            })) = message
            else {
                return None;
            };
            assert_eq!(id, state.domains.ui.state.search_sessions.active);
            match *message {
                DomainMessage::Ui(UiMessage::Exploration(message)) => {
                    Some(message)
                }
                message => panic!(
                    "unexpected action from discovery control: {message:?}"
                ),
            }
        })
        .collect()
}

#[tokio::test]
async fn tenfoot_lookup_and_builder_offer_only_their_own_primary_action() {
    let mut state = state();
    {
        let mut ui = Simulator::with_size(
            iced::Settings::default(),
            Size::new(960.0, 540.0),
            view(&state),
        );
        assert!(ui.find(selector::id(Focus::Discover.id())).is_err());
        assert!(ui.find(selector::id(Focus::Lookup.id())).is_ok());
    }
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    let mut ui = Simulator::with_size(
        iced::Settings::default(),
        Size::new(960.0, 540.0),
        view(&state),
    );
    assert!(ui.find(selector::id(Focus::Lookup.id())).is_err());
    assert!(ui.find(selector::id(Focus::Discover.id())).is_ok());
}

#[tokio::test]
async fn tenfoot_discover_control_uses_journal_start_and_pending_cancel() {
    let mut state = state();
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    assert!(matches!(
        click(&state, Focus::Discover.id()).as_slice(),
        [Exploration::Start]
    ));
    let request_id = pending(&mut state);
    assert!(!state.domains.search.state.is_discovering);
    assert!(matches!(
        click(&state, Focus::Discover.id()).as_slice(),
        [Exploration::Cancel]
    ));
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .pending()
            .unwrap()
            .command
            .id(),
        request_id
    );
    assert!(
        discovery::start_action(&state).is_none(),
        "rerun cannot become Cancel while recovery is pending"
    );
}

#[tokio::test]
async fn tenfoot_empty_entry_retains_blocked_and_uncertain_discovery_recovery()
{
    let mut state = state();
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    state.domains.ui.state.exploration.blocked = true;
    state.domains.ui.state.exploration.error =
        Some("Recovery needs attention".into());
    assert!(state.domains.search.state.results.is_empty());
    assert!(matches!(
        click(&state, "exploration:retry-restore").as_slice(),
        [Exploration::RetryRestore]
    ));
    state.domains.ui.state.exploration = Default::default();
    let request_id = pending(&mut state);
    assert!(matches!(
        click(&state, "exploration:check-status").as_slice(),
        [Exploration::CheckStatus]
    ));
    assert!(matches!(
        click(&state, "exploration:retry").as_slice(),
        [Exploration::Retry]
    ));
    assert_eq!(
        state
            .domains
            .ui
            .state
            .exploration
            .pending()
            .unwrap()
            .command
            .id(),
        request_id
    );
}

#[tokio::test]
async fn tenfoot_discovery_availability_recovery_uses_existing_model_read() {
    let mut state = state();
    state.domains.ui.state.search_sessions.workspace =
        crate::domains::ui::search_sessions::Workspace::Builder;
    state.domains.ui.state.exploration.capabilities_error =
        Some("Availability could not be checked".into());
    assert!(matches!(
        click(&state, "tenfoot-discovery-refresh-models").as_slice(),
        [exploration::Message::RefreshModels]
    ));
    assert!(state.domains.ui.state.exploration.journal.is_none());
}

#[tokio::test]
async fn unavailable_builder_preserves_the_idea_and_offers_a_capability_check()
{
    let mut state = state();
    state.domains.ui.state.search_sessions.workspace =
        search_sessions::Workspace::Builder;
    pending(&mut state);
    state
        .domains
        .ui
        .state
        .exploration
        .journal
        .as_mut()
        .unwrap()
        .pending = None;

    assert!(discovery::start_action(&state).is_none());
    assert!(search_sessions::editor_submit(&state).is_none());
    assert!(matches!(
        click(&state, "tenfoot-discovery-refresh-models").as_slice(),
        [exploration::Message::RefreshModels]
    ));
    assert_eq!(state.domains.search.state.query, "A quiet evening");
    assert!(state.domains.ui.state.exploration.pending().is_none());
}
