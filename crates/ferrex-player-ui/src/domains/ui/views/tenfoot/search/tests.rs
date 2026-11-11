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
async fn tenfoot_discover_control_uses_journal_start_and_pending_cancel() {
    let mut state = state();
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
    state.domains.ui.state.exploration.capabilities_error =
        Some("Availability could not be checked".into());
    assert!(matches!(
        click(&state, "tenfoot-discovery-refresh-models").as_slice(),
        [exploration::Message::RefreshModels]
    ));
    assert!(state.domains.ui.state.exploration.journal.is_none());
}

#[tokio::test]
async fn compact_keyboard_reveals_offscreen_done_and_returns_to_query_opener() {
    use crate::{
        domains::{
            auth::types::{AuthenticationFlow, AuthenticationMode},
            search::{keyboard::TenFootKeyboardKey, types::SearchPresentation},
            ui::{
                shell_ui::{
                    UiShellMessage, remote_scope,
                    search_keyboard::{self, Field, Message as KeyMessage},
                    tenfoot::Message as TenFoot,
                },
                update::update_ui,
            },
        },
        infra::design_tokens::{ScalingContext, SizeProvider},
    };
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use iced::keyboard::key::Named;
    use std::sync::Arc;

    fn frame(state: &State, size: Size) -> Simulator<'_, DomainMessage> {
        Simulator::with_size(
            iced::Settings::default(),
            size,
            remote_scope::search(state, view(state)),
        )
    }
    fn key_message(message: &DomainMessage) -> Option<&KeyMessage> {
        match message {
            DomainMessage::Ui(UiMessage::Shell(UiShellMessage::TenFoot(
                TenFoot::SearchKeyboard(message),
            ))) => Some(message),
            DomainMessage::Ui(UiMessage::SearchSession(Session::Forward {
                message,
                ..
            })) => key_message(message),
            DomainMessage::ContentScoped { message, .. } => {
                key_message(message)
            }
            _ => None,
        }
    }
    fn apply(state: &mut State, messages: Vec<DomainMessage>) {
        for message in messages {
            match message {
                DomainMessage::Ui(message) => drop(update_ui(state, message)),
                message => panic!("unexpected input message: {message:?}"),
            }
        }
        crate::common::input_focus::synchronize(state);
    }
    fn move_key(state: &mut State, size: Size, direction: Named) {
        let mut ui = frame(state, size);
        ui.tap_key(direction);
        let messages = ui.into_messages().collect::<Vec<_>>();
        assert_eq!(
            messages
                .iter()
                .filter(|message| matches!(
                    key_message(message), Some(KeyMessage::Move(binding, _))
                        if binding.field == Field::Query
                ))
                .count(),
            1,
            "one real direction event reaches the current keyboard: {messages:?}"
        );
        apply(state, messages);
    }

    let size = Size::new(1280.0, 540.0);
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api.clone();
    state.interface_mode = InterfaceMode::TenFoot;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user: user.clone(),
        mode: AuthenticationMode::Online,
    };
    let now = chrono::Utc::now();
    let authority =
        ferrex_core::domain::content_access::ContentAccessSnapshot {
            account_id: user.id,
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        };
    api.set_content_access_snapshot(Some(authority.clone()));
    state.content_access = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(authority),
    );
    crate::connection::testing::bind(&mut state);
    state.window_size = size;
    state.domains.settings.preferences.user_scale =
        ferrex_core::player_prelude::UserScale::Custom(1.5);
    state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.5));
    // Search is the child overlay; closing its keyboard must retain this caller.
    state.domains.ui.state.view = ViewState::Channels;
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    state.domains.search.state.query = "Retained unsent intention".into();
    crate::common::input_focus::synchronize(&mut state);
    let session = state.domains.ui.state.search_sessions.active;
    let generation = state.domains.search.state.generation;
    let query = state.domains.search.state.query.clone();

    let mut opener = frame(&state, size);
    opener.tap_key(Named::Enter);
    let messages = opener.into_messages().collect::<Vec<_>>();
    assert_eq!(
        messages
            .iter()
            .filter(|message| matches!(
                key_message(message), Some(KeyMessage::Open(binding))
                    if binding.field == Field::Query
            ))
            .count(),
        1,
        "the actual query input must open its keyboard once"
    );
    apply(&mut state, messages);
    assert!(state.domains.search.state.tenfoot_keyboard.is_open());

    let rows = crate::domains::search::keyboard::TenFootKeyboardState::rows();
    let last_row = rows.len() - 1;
    let done_column = rows[last_row]
        .iter()
        .position(|key| *key == TenFootKeyboardKey::Done)
        .unwrap();
    let done_id = super::keyboard::key_id(last_row, done_column);
    let mut initial = frame(&state, size);
    let region = initial
        .find(selector::id("tenfoot-search-keyboard-scroll"))
        .expect("the production compact region must be named");
    let done = initial.find(selector::id(done_id.clone())).unwrap();
    eprintln!("compact keyboard initial: region={region:?}, Done={done:?}");
    assert!(
        done.visible_bounds().is_none(),
        "the action must actually start offscreen"
    );
    assert!(
        done.bounds().height <= region.bounds().height,
        "the chosen viewport must allow the whole selected action to fit"
    );
    drop(initial);

    for _ in 0..rows.len() {
        if state.domains.search.state.tenfoot_keyboard.focus().row == last_row {
            break;
        }
        move_key(&mut state, size, Named::ArrowDown);
    }
    assert_eq!(
        state.domains.search.state.tenfoot_keyboard.focus().row,
        last_row
    );
    for _ in 0..rows[last_row].len() {
        if state.domains.search.state.tenfoot_keyboard.focus().column
            == done_column
        {
            break;
        }
        move_key(&mut state, size, Named::ArrowRight);
    }
    assert_eq!(
        state.domains.search.state.tenfoot_keyboard.focused_key(),
        Some(TenFootKeyboardKey::Done)
    );

    let mut selected = frame(&state, size);
    let done = selected.find(selector::id(done_id)).unwrap();
    eprintln!("compact keyboard selected: Done={done:?}");
    let visible = done.visible_bounds().expect(
        "real directional input must reveal the selected last-row action",
    );
    assert!(
        visible.height + 0.5 >= done.bounds().height
            && visible.width + 0.5 >= done.bounds().width,
        "the selected action must be fully visible, not a clipped sliver: {done:?}"
    );
    selected.tap_key(Named::Enter);
    let messages = selected.into_messages().collect::<Vec<_>>();
    assert_eq!(
        messages
            .iter()
            .filter(|message| matches!(
                key_message(message), Some(KeyMessage::Activate(binding))
                    if binding.field == Field::Query
            ))
            .count(),
        1,
        "one Enter must activate the selected canonical Done action"
    );
    apply(&mut state, messages);
    assert!(!state.domains.search.state.tenfoot_keyboard.is_open());
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Overlay
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
    assert_eq!(state.domains.search.state.query, query);
    assert_eq!(state.domains.search.state.generation, generation);
    assert_eq!(state.domains.ui.state.search_sessions.active, session);

    let mut returned = frame(&state, size);
    assert!(
        matches!(returned.find(selector::is_focused()).unwrap(),
        selector::Target::Focusable { id: Some(id), .. }
            if id == iced::widget::Id::from(SEARCH_WINDOW_INPUT_ID)),
        "Done must return native focus to its actual query opener"
    );
    returned.tap_key(Named::Escape);
    let messages = returned.into_messages().collect::<Vec<_>>();
    assert_eq!(
        messages
            .iter()
            .filter(|message| matches!(
                message,
                DomainMessage::Ui(UiMessage::SearchSession(Session::Back))
            ))
            .count(),
        1
    );
    apply(&mut state, messages);
    assert_eq!(
        state.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
    assert_eq!(state.domains.search.state.query, query);
    assert_eq!(state.domains.ui.state.search_sessions.active, session);
}
