//! Retained native TextInput tree + production root reducer + complete task
//! drainage. Dropping widget operations here would hide the original regression.
use super::{editable_input, input_focus};
use crate::{
    common::messages::DomainMessage,
    domains::{
        search::{SearchPresentation, SearchService},
        settings::workspace,
        ui::{
            settings_ui::SettingsUiMessage, shell_ui::UiShellMessage,
            types::ViewState, windows::WindowKind,
        },
    },
    state::State,
};
use futures::StreamExt;
use iced::advanced::{
    Layout, Shell, layout,
    widget::{Id, Operation, Tree, operation},
};
use iced::widget::{TextInput, column, container, text_input};
use iced::{Element, Event, Rectangle, Size, Task, keyboard, mouse};
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Draft {
    Search,
    Login,
    Password,
    Pin,
}
struct Field {
    app: State,
    tree: Tree,
    draft: Draft,
    window: iced::window::Id,
}
impl Draft {
    fn id(self) -> Id {
        if matches!(self, Self::Search) {
            Id::from(crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID)
        } else if matches!(self, Self::Login) {
            crate::common::focus::ids::auth_pre_auth_username()
        } else if matches!(self, Self::Password) {
            crate::common::focus::ids::auth_password_entry()
        } else {
            Id::from("field")
        }
    }
    fn value(self, state: &State) -> &str {
        match self {
            Self::Search => &state.domains.search.state.query,
            Self::Login => match &state.domains.auth.state.auth_flow {
                ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin {
                    username, ..
                } => username,
                _ => panic!("expected password sign-in"),
            },
            Self::Password => &state.domains.settings.workspace.password,
            Self::Pin => state.domains.settings.security.pin_new.as_str(),
        }
    }
    fn message(self, value: String) -> DomainMessage {
        match self {
            Self::Search => DomainMessage::Ui(
                UiShellMessage::UpdateSearchQuery(value).into(),
            ),
            Self::Login => DomainMessage::Auth(
                ferrex_player_auth::messages::AuthMessage::PreAuthUpdateUsername(
                    value,
                ),
            ),
            Self::Password => {
                let typed = workspace::Message::Password(value);
                DomainMessage::Ui(SettingsUiMessage::Workspace(typed).into())
            }
            Self::Pin => {
                DomainMessage::Ui(SettingsUiMessage::UpdatePinNew(value).into())
            }
        }
    }
}
fn view(
    app: &State,
    draft: Draft,
    window: iced::window::Id,
) -> Element<'_, DomainMessage, iced::Theme, ()> {
    // The sign-in form shows once the login flow is the password form;
    // while the lifecycle starts it (a probe, the account list) the login
    // screen has no field.
    if matches!(draft, Draft::Login)
        && !matches!(
            app.domains.auth.state.auth_flow,
            ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin { .. }
        )
    {
        return container(column![])
            .id(input_focus::scope_id(window, app.focus.input_generation()))
            .into();
    }
    let value = draft.value(app);
    let input = TextInput::new("", value)
        .id(draft.id())
        .secure(matches!(draft, Draft::Password | Draft::Pin))
        .on_input(move |value| draft.message(value));
    let other_id = if matches!(draft, Draft::Search) {
        Id::from("other")
    } else {
        Draft::Search.id()
    };
    let other = if let Draft::Login = draft {
        let ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin {
            password,
            ..
        } = &app.domains.auth.state.auth_flow
        else {
            panic!("expected password sign-in");
        };
        TextInput::new("", password.as_str())
            .secure(true)
            .id(crate::common::focus::ids::auth_pre_auth_password())
            .on_input(|value| {
                DomainMessage::Auth(
                    ferrex_player_auth::messages::AuthMessage::UpdateCredential(
                        value,
                    ),
                )
            })
    } else {
        TextInput::new("", &app.domains.search.state.query)
            .id(other_id)
            .on_input(|value| Draft::Search.message(value))
    };
    container(column![
        editable_input::editable(input, value, draft.id()),
        other
    ])
    .id(input_focus::scope_id(window, app.focus.input_generation()))
    .into()
}
impl Field {
    fn new(draft: Draft, value: &str) -> Self {
        let mut app = State::new("http://127.0.0.1:9".into());
        app.domains.search.service = Arc::new(SearchService::new(
            Some(Arc::new(ferrex_player_api::testing::TestApiService::new(
                "http://127.0.0.1:9",
            ))),
            None,
        ));
        app.domains.search.state.presentation = SearchPresentation::Overlay;
        if matches!(draft, Draft::Login) {
            app.domains.search.state.presentation = SearchPresentation::Hidden;
            app.domains.auth.state.auth_flow =
                ferrex_player_auth::types::AuthenticationFlow::PreAuthLogin {
                    username: value.into(),
                    password: ferrex_player_auth::security::secure_credential::SecureCredential::new(String::new()),
                    show_password: false,
                    remember_device: false,
                    error: None,
                    loading: false,
                };
        }
        if matches!(draft, Draft::Password | Draft::Pin) {
            // Anywhere else the app forgets what was typed into the settings.
            app.domains.ui.state.view = ViewState::UserSettings;
            app.is_authenticated = true;
        }
        app.domains.search.state.query = value.into();
        app.domains.settings.workspace.password = value.into();
        app.domains.settings.security.pin_new = value.into();
        let window = iced::window::Id::unique();
        app.windows.set(WindowKind::Main, window);
        input_focus::synchronize(&mut app);
        let tree = Tree::new(&view(&app, draft, window));
        let mut field = Self {
            app,
            tree,
            draft,
            window,
        };
        field.operate(Box::new(input_focus::ensure(
            draft.id(),
            input_focus::Placement::Preserve,
        )));
        field
    }
    fn input(&mut self) -> &mut text_input::State<()> {
        fn find(tree: &mut Tree) -> Option<&mut text_input::State<()>> {
            if tree.tag
                == iced::advanced::widget::tree::Tag::of::<text_input::State<()>>(
                )
            {
                Some(tree.state.downcast_mut())
            } else {
                tree.children.iter_mut().find_map(find)
            }
        }
        find(&mut self.tree).expect("retained first input state")
    }
    fn cursor(&mut self) -> text_input::cursor::State {
        let value = text_input::Value::new(self.draft.value(&self.app));
        self.input().cursor().state(&value)
    }
    fn operate(&mut self, mut op: Box<dyn Operation>) {
        loop {
            let mut element = view(&self.app, self.draft, self.window);
            self.tree.diff(&element);
            let node = element.as_widget_mut().layout(
                &mut self.tree,
                &(),
                &layout::Limits::new(Size::ZERO, Size::new(400., 40.)),
            );
            element.as_widget_mut().operate(
                &mut self.tree,
                Layout::new(&node),
                &(),
                op.as_mut(),
            );
            match op.finish() {
                operation::Outcome::Chain(next) => op = next,
                _ => break,
            }
        }
    }
    async fn drain(&mut self, task: Task<DomainMessage>) {
        let mut tasks = vec![task];
        let mut count = 0;
        while let Some(task) = tasks.pop() {
            if let Some(mut actions) = iced_runtime::task::into_stream(task) {
                while let Some(action) = actions.next().await {
                    count += 1;
                    assert!(count < 150, "unexpected unbounded task loop");
                    match action {
                        iced_runtime::Action::Output(message) => {
                            tasks.push(crate::update::update(
                                &mut self.app,
                                message,
                            ));
                            self.tree.diff(&view(
                                &self.app,
                                self.draft,
                                self.window,
                            ));
                        }
                        iced_runtime::Action::Widget(op) => self.operate(op),
                        other => panic!("unhandled effect {other:?}"),
                    }
                }
            }
        }
    }
    async fn message(&mut self, message: DomainMessage) {
        let expected = match &message {
            DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::Shell(
                    UiShellMessage::UpdateSearchQuery(value),
                ),
            ) => Some(value.clone()),
            DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::Settings(
                    SettingsUiMessage::Workspace(workspace::Message::Password(
                        value,
                    ))
                    | SettingsUiMessage::UpdatePinNew(value),
                ),
            ) => Some(value.clone()),
            _ => None,
        };
        let task = crate::update::update(&mut self.app, message);
        if let Some(expected) = expected {
            assert_eq!(
                self.draft.value(&self.app),
                expected,
                "draft must be current before any task or rebuild"
            );
        }
        self.tree.diff(&view(&self.app, self.draft, self.window));
        self.drain(task).await;
    }
    async fn event(&mut self, event: Event) {
        let mut messages = vec![];
        {
            let mut element = view(&self.app, self.draft, self.window);
            self.tree.diff(&element);
            let size = Size::new(400., 40.);
            let node = element.as_widget_mut().layout(
                &mut self.tree,
                &(),
                &layout::Limits::new(Size::ZERO, size),
            );
            element.as_widget_mut().update(
                &mut self.tree,
                &event,
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &(),
                &mut iced::advanced::clipboard::Null,
                &mut Shell::new(&mut messages),
                &Rectangle::with_size(size),
            );
        }
        for message in messages {
            self.message(message).await;
        }
    }
    async fn text(&mut self, text: &str) {
        self.event(press(keyboard::Key::Character(text.into()), Some(text)))
            .await;
    }
}
fn press(key: keyboard::Key, text: Option<&str>) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: text.map(Into::into),
        repeat: false,
    })
}

#[tokio::test]
async fn retired_session_tab_routes_input_to_password_and_back() {
    use crate::common::focus::{FocusArea, FocusMessage, ids};
    use ferrex_core::domain::users::auth::domain::value_objects::SessionScope;
    use ferrex_core::player_prelude::{AuthToken, User};
    use ferrex_player_auth::{
        manager::AuthManager,
        messages::AuthMessage,
        storage::AuthStorage,
        types::{AuthenticationFlow, AuthenticationMode},
    };

    let temporary = tempfile::tempdir().unwrap();
    let mut field = Field::new(Draft::Login, "");
    let user_id = uuid::Uuid::now_v7();
    let client = field.app.companion_api.clone();
    let manager = AuthManager::with_context(
        client.clone(),
        Arc::new(AuthStorage::with_cache_path(
            temporary.path().join("auth.enc"),
        )),
        temporary.path().join("device.json"),
    );
    client
        .set_token(Some(AuthToken {
            access_token: "synthetic-ended-login".into(),
            refresh_token: "synthetic-refresh".into(),
            expires_in: 900,
            session_id: Some(uuid::Uuid::now_v7()),
            device_session_id: None,
            user_id: Some(user_id),
            scope: SessionScope::Full,
        }))
        .await;
    field.app.is_authenticated = true;
    field.app.domains.auth.state.is_authenticated = true;
    field.app.domains.auth.state.auth_flow =
        AuthenticationFlow::Authenticated {
            user: User {
                id: user_id,
                username: "synthetic-user".into(),
                display_name: "Synthetic user".into(),
                avatar_url: None,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
                last_login: None,
                is_active: true,
                email: None,
                preferences: Default::default(),
            },
            mode: AuthenticationMode::Online,
        };
    crate::connection::testing::bind(&mut field.app);
    // Another form was in use before.
    field.app.focus.activate(FocusArea::AuthPinSetup);
    field.tree = Tree::empty();
    let session = client.admin_session().unwrap();
    let retirement = manager.retire_revoked_session(&session).await.unwrap();
    field
        .message(DomainMessage::Auth(AuthMessage::SessionRetired {
            session,
            notice: None,
            result: Ok(Some(retirement)),
        }))
        .await;
    // The lifecycle ended the session and probes the server; its answer
    // starts the login flow, whose account list is delivered here.
    assert!(field.app.connection.authority().is_none());
    assert_eq!(
        crate::connection::testing::requested(&field.app),
        Some("probe")
    );
    drop(crate::connection::testing::answer_probe(
        &mut field.app,
        Default::default(),
    ));
    field
        .message(DomainMessage::Auth(AuthMessage::UsersLoaded(Ok(vec![
            ferrex_player_auth::UserListItemDto {
                id: user_id,
                username: "synthetic-user".into(),
                display_name: "Synthetic user".into(),
                avatar_url: None,
                has_pin: false,
                last_login: None,
            },
        ]))))
        .await;

    // A pointer click can focus username without repairing the traversal group.
    field.operate(Box::new(input_focus::ensure(
        ids::auth_pre_auth_username(),
        input_focus::Placement::Preserve,
    )));
    field.text("u").await;
    field
        .message(DomainMessage::Focus(FocusMessage::Traverse {
            backwards: false,
        }))
        .await;
    field.text("p").await;
    field
        .message(DomainMessage::Focus(FocusMessage::Traverse {
            backwards: true,
        }))
        .await;
    field.text("x").await;

    let AuthenticationFlow::PreAuthLogin {
        username, password, ..
    } = &field.app.domains.auth.state.auth_flow
    else {
        panic!("retirement must return to password sign-in");
    };
    assert_eq!(username, "ux");
    assert_eq!(password.as_str(), "p");
    assert!(client.get_token().await.is_none());
}

#[tokio::test]
async fn editing_survives_root_updates_async_results_and_reactivation() {
    use text_input::cursor::State::Index;
    for draft in [Draft::Search, Draft::Password, Draft::Pin] {
        let mut field = Field::new(draft, "abcd");
        field.input().move_cursor_to(2);
        field.text("X").await;
        assert_eq!(draft.value(&field.app), "abXcd");
        assert_eq!(field.cursor(), Index(3));
        field
            .message(DomainMessage::Ui(
                UiShellMessage::MainWindowFocused.into(),
            ))
            .await;
        field.text("Y").await;
        assert_eq!(draft.value(&field.app), "abXYcd");
        assert_eq!(field.cursor(), Index(4));
        field
            .event(press(
                keyboard::Key::Named(keyboard::key::Named::Backspace),
                None,
            ))
            .await;
        assert_eq!(draft.value(&field.app), "abXcd");
        assert_eq!(field.cursor(), Index(3));
    }
}

#[tokio::test]
async fn focus_is_idempotent_missing_target_safe_and_lifetime_scoped() {
    use text_input::cursor::State::Selection;
    let mut field = Field::new(Draft::Search, "abcd");
    field.input().select_range(3, 1);
    field.operate(Box::new(input_focus::ensure(
        field.draft.id(),
        input_focus::Placement::Preserve,
    )));
    assert_eq!(field.cursor(), Selection { start: 3, end: 1 });
    field.operate(Box::new(input_focus::ensure(
        Id::from("absent"),
        input_focus::Placement::End,
    )));
    assert!(field.input().is_focused());
    assert_eq!(field.cursor(), Selection { start: 3, end: 1 });
    let old_scope =
        input_focus::scope_id(field.window, field.app.focus.input_generation());
    field.app.domains.search.state.presentation = SearchPresentation::Hidden;
    input_focus::synchronize(&mut field.app);
    field.app.domains.search.state.presentation = SearchPresentation::Overlay;
    input_focus::synchronize(&mut field.app);
    field.operate(Box::new(operation::scope(
        old_scope,
        input_focus::ensure(field.draft.id(), input_focus::Placement::End),
    )));
    assert_eq!(field.cursor(), Selection { start: 3, end: 1 });
    field.operate(Box::new(operation::scope(
        input_focus::scope_id(
            iced::window::Id::unique(),
            field.app.focus.input_generation(),
        ),
        input_focus::ensure(field.draft.id(), input_focus::Placement::End),
    )));
    assert_eq!(field.cursor(), Selection { start: 3, end: 1 });
    field.operate(Box::new(input_focus::ensure(
        field.draft.id(),
        input_focus::Placement::SelectAll,
    )));
    assert_eq!(field.cursor(), Selection { start: 0, end: 4 });
    field.operate(Box::new(input_focus::ensure(
        field.draft.id(),
        input_focus::Placement::End,
    )));
    assert_eq!(field.cursor(), text_input::cursor::State::Index(4));
}

#[tokio::test]
async fn virtual_edits_share_selection_and_delete_whole_graphemes() {
    use editable_input::QueryEdit;
    let mut field = Field::new(Draft::Search, "a👩‍🚀e\u{301}z");
    field.input().select_range(3, 1);
    let task = iced::advanced::widget::operate(editable_input::edit(
        field.draft.id(),
        QueryEdit::Insert("xy".into()),
    ))
    .map(|edit| Draft::Search.message(edit.value));
    field.drain(task).await;
    assert_eq!(field.draft.value(&field.app), "axyz");
    field.text("👩‍🚀").await;
    let task = iced::advanced::widget::operate(editable_input::edit(
        field.draft.id(),
        QueryEdit::Backspace,
    ))
    .map(|edit| Draft::Search.message(edit.value));
    field.drain(task).await;
    assert_eq!(field.draft.value(&field.app), "axyz");
    assert_eq!(field.cursor(), text_input::cursor::State::Index(3));
}

#[tokio::test]
async fn secure_drafts_keep_rejected_characters_until_submit_without_cursor_drift()
 {
    let mut field = Field::new(Draft::Pin, "1234");
    field.input().move_cursor_to(2);
    field.text("x").await;
    field.text("9").await;
    assert_eq!(field.draft.value(&field.app), "12x934");
    field
        .message(DomainMessage::Ui(SettingsUiMessage::SubmitPinChange.into()))
        .await;
    assert!(field.app.domains.settings.security.pin_error.is_some());
    assert_eq!(field.draft.value(&field.app), "12x934");
    assert_eq!(field.cursor(), text_input::cursor::State::Index(4));
}

#[tokio::test]
async fn ime_commit_replaces_selection_without_losing_unicode_cursor() {
    let mut field = Field::new(Draft::Search, "a👩‍🚀e\u{301}z");
    field.input().select_range(3, 1);
    field
        .event(Event::InputMethod(
            iced::advanced::input_method::Event::Preedit(
                "候補".into(),
                Some(0..6),
            ),
        ))
        .await;
    assert_eq!(field.draft.value(&field.app), "a👩‍🚀e\u{301}z");
    field
        .event(Event::InputMethod(
            iced::advanced::input_method::Event::Commit("日本".into()),
        ))
        .await;
    assert_eq!(field.draft.value(&field.app), "a日本z");
    assert_eq!(field.cursor(), text_input::cursor::State::Index(3));
    field.text("X").await;
    assert_eq!(field.draft.value(&field.app), "a日本Xz");
}

#[tokio::test]
async fn stale_virtual_edit_cannot_replace_a_newer_draft_or_reopen_search() {
    let mut field = Field::new(Draft::Search, "abcd");
    let generation = field.app.focus.input_generation();
    field.text("x").await;
    field
        .message(DomainMessage::Ui(
            UiShellMessage::ApplySearchEdit {
                generation,
                edit: editable_input::EditOutcome {
                    previous: "abcd".into(),
                    value: "bad".into(),
                },
            }
            .into(),
        ))
        .await;
    assert_eq!(field.draft.value(&field.app), "abcdx");
    field.app.domains.search.state.presentation = SearchPresentation::Hidden;
    input_focus::synchronize(&mut field.app);
    field
        .message(DomainMessage::Ui(
            UiShellMessage::ApplySearchEdit {
                generation,
                edit: editable_input::EditOutcome {
                    previous: "abcdx".into(),
                    value: "bad".into(),
                },
            }
            .into(),
        ))
        .await;
    assert_eq!(field.draft.value(&field.app), "abcdx");
    assert_eq!(
        field.app.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
}

#[tokio::test]
async fn asynchronous_results_do_not_steal_another_fields_focus_or_selection() {
    use crate::domains::search::{SearchMessage, types::SearchRequestIdentity};
    use ferrex_player_search::update::SearchUpdateContext;
    let mut field = Field::new(Draft::Password, "abcd");
    field.input().select_range(3, 1);
    let search = &field.app.domains.search.state;
    let identity = SearchRequestIdentity {
        generation: search.generation,
        scope: field.app.search_scope(),
        query: search.query.clone(),
        fields: search.search_fields.clone(),
        library_id: search.library_id,
        fuzzy: search.fuzzy_matching,
        filters_identity: format!("{:?}", search.filters),
    };
    field
        .message(DomainMessage::Search(SearchMessage::ResultsReceived {
            identity,
            results: vec![],
            total_count: 0,
            next_cursor: None,
            append: false,
            group_count: 0,
        }))
        .await;
    assert!(field.input().is_focused());
    assert_eq!(
        field.cursor(),
        text_input::cursor::State::Selection { start: 3, end: 1 }
    );
    field.text("X").await;
    assert_eq!(field.draft.value(&field.app), "aXd");
}

#[tokio::test]
async fn controller_keyboard_uses_the_retained_selection_through_root_dispatch()
{
    use crate::domains::search::{SearchMessage, TenFootKeyboardKey};
    use ferrex_player_api::services::api::ApiService;
    let mut field = Field::new(Draft::Search, "a👩‍🚀e\u{301}z");
    // Keyboard actions are scoped to an authenticated search visit. An unsigned
    // fixture correctly refuses the command before it can reach the editor.
    let api = Arc::new(ferrex_player_api::testing::TestApiService::new(
        "http://127.0.0.1:9",
    ));
    let user = api.fetch_current_user().await.unwrap();
    let now = chrono::Utc::now();
    let grant = ferrex_core::domain::content_access::ContentAccessSnapshot {
        account_id: user.id,
        server_id: uuid::Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: vec![],
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    api.set_content_access_snapshot(Some(grant.clone()));
    field.app.content_access = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(grant),
    );
    field.app.api_service = api;
    field.app.is_authenticated = true;
    field.app.domains.auth.state.is_authenticated = true;
    field.app.domains.auth.state.auth_flow =
        crate::domains::auth::types::AuthenticationFlow::Authenticated {
            user,
            mode: crate::domains::auth::types::AuthenticationMode::Online,
        };
    crate::connection::testing::bind(&mut field.app);
    field.app.interface_mode = crate::state::InterfaceMode::TenFoot;
    input_focus::synchronize(&mut field.app);
    field
        .message(DomainMessage::Search(SearchMessage::ShowTenFootKeyboard))
        .await;
    assert!(
        crate::domains::ui::shell_ui::search_keyboard::token(&field.app)
            .is_some(),
        "fixture must have an active authenticated editor binding"
    );
    field.input().select_range(3, 1);
    for key in [
        TenFootKeyboardKey::Character('X'),
        TenFootKeyboardKey::Character('Y'),
        TenFootKeyboardKey::Backspace,
    ] {
        field
            .message(DomainMessage::Search(
                SearchMessage::TenFootKeyboardPress(key),
            ))
            .await;
    }
    assert_eq!(field.draft.value(&field.app), "axz");
    assert_eq!(field.cursor(), text_input::cursor::State::Index(2));
}

#[tokio::test]
async fn input_whitespace_draft_keeps_caret_and_can_be_extended() {
    let mut field = Field::new(Draft::Search, "");
    field.text(" ").await;
    field.text(" ").await;
    assert_eq!(field.draft.value(&field.app), "  ");
    assert_eq!(field.cursor(), text_input::cursor::State::Index(2));
    field.input().move_cursor_to(1);
    field.text("X").await;
    assert_eq!(field.draft.value(&field.app), " X ");
}

#[tokio::test]
async fn input_late_window_open_cannot_refocus_a_replacement_window() {
    let mut field = Field::new(Draft::Search, "abcd");
    let old = iced::window::Id::unique();
    let replacement = iced::window::Id::unique();
    field.app.windows.set(WindowKind::Search, replacement);
    field.app.search_window_id = Some(replacement);
    field.app.domains.search.state.presentation =
        SearchPresentation::DetachedWindow;
    field.input().select_range(3, 1);
    // The harness rejects any window command as well as checking the caret.
    field
        .message(DomainMessage::Ui(
            UiShellMessage::SearchDetachedOpened(old).into(),
        ))
        .await;
    assert!(field.input().is_focused());
    assert_eq!(field.app.search_window_id, Some(replacement));
    assert_eq!(
        field.cursor(),
        text_input::cursor::State::Selection { start: 3, end: 1 }
    );
    field.app.domains.search.state.presentation = SearchPresentation::Hidden;
    field
        .message(DomainMessage::Ui(
            UiShellMessage::SearchDetachedOpened(replacement).into(),
        ))
        .await;
    assert_eq!(
        field.app.domains.search.state.presentation,
        SearchPresentation::Hidden
    );
}

#[tokio::test]
async fn input_single_field_tab_and_reactivation_preserve_selection() {
    use crate::common::focus::{FocusArea, FocusMessage};
    let mut field = Field::new(Draft::Password, "abcd");
    field
        .message(DomainMessage::Focus(FocusMessage::Activate(
            FocusArea::AuthPasswordEntry,
        )))
        .await;
    field.input().select_range(3, 1);
    for message in [
        FocusMessage::Traverse { backwards: false },
        FocusMessage::Traverse { backwards: true },
        FocusMessage::Activate(FocusArea::AuthPasswordEntry),
    ] {
        field.message(DomainMessage::Focus(message)).await;
        assert_eq!(
            field.cursor(),
            text_input::cursor::State::Selection { start: 3, end: 1 }
        );
    }
    field.text("X").await;
    assert_eq!(field.draft.value(&field.app), "aXd");
}

#[tokio::test]
async fn collection_detail_tab_traverses_native_targets_in_both_directions() {
    use crate::common::focus::{FocusArea, FocusMessage};

    fn focused_inputs(tree: &Tree) -> Vec<bool> {
        if tree.tag
            == iced::advanced::widget::tree::Tag::of::<text_input::State<()>>()
        {
            vec![
                tree.state
                    .downcast_ref::<text_input::State<()>>()
                    .is_focused(),
            ]
        } else {
            tree.children.iter().flat_map(focused_inputs).collect()
        }
    }

    let mut field = Field::new(Draft::Password, "abcd");
    field.app.domains.search.state.presentation = SearchPresentation::Hidden;
    field.app.domains.ui.state.view = ViewState::CollectionDetail {
        collection_id: ferrex_core::api::types::collections::CollectionId(
            uuid::Uuid::new_v4(),
        ),
    };
    field.app.focus.clear();
    assert!(!field.app.focus.allow_traversal());
    input_focus::synchronize(&mut field.app);
    field.operate(Box::new(input_focus::ensure(
        field.draft.id(),
        input_focus::Placement::Preserve,
    )));

    // Drain the production reducer's operations against retained native input
    // states. Merely receiving a nonempty Task would miss a wrong scope/order.
    for (backwards, expected) in
        [(false, vec![false, true]), (true, vec![true, false])]
    {
        field
            .message(DomainMessage::Focus(FocusMessage::Traverse { backwards }))
            .await;
        assert_eq!(focused_inputs(&field.tree), expected);
    }

    // A queued main-window traversal cannot act after its input scene changes.
    let task = crate::update::update(
        &mut field.app,
        DomainMessage::Focus(FocusMessage::Traverse { backwards: false }),
    );
    field.app.domains.ui.state.view = ViewState::Channels;
    input_focus::synchronize(&mut field.app);
    field.drain(task).await;
    assert_eq!(focused_inputs(&field.tree), vec![true, false]);

    // The new admission is limited to ordinary collection detail. Other routes,
    // couch remote policy and open Search keep their existing input ownership.
    field
        .message(DomainMessage::Focus(FocusMessage::Traverse {
            backwards: false,
        }))
        .await;
    assert_eq!(focused_inputs(&field.tree), vec![true, false]);
    field.app.domains.ui.state.view = ViewState::CollectionDetail {
        collection_id: ferrex_core::api::types::collections::CollectionId(
            uuid::Uuid::new_v4(),
        ),
    };
    field.app.interface_mode = crate::state::InterfaceMode::TenFoot;
    field
        .message(DomainMessage::Focus(FocusMessage::Traverse {
            backwards: false,
        }))
        .await;
    assert_eq!(focused_inputs(&field.tree), vec![true, false]);
    field.app.interface_mode = crate::state::InterfaceMode::Desktop;
    field.app.domains.search.state.presentation = SearchPresentation::Overlay;
    field
        .message(DomainMessage::Focus(FocusMessage::Traverse {
            backwards: false,
        }))
        .await;
    assert_eq!(focused_inputs(&field.tree), vec![true, false]);

    // An explicitly active form group retains Tab authority over the background
    // collection route; reverse traversal cannot escape its only input.
    field.app.domains.search.state.presentation = SearchPresentation::Hidden;
    field.operate(Box::new(input_focus::ensure(
        Draft::Search.id(),
        input_focus::Placement::Preserve,
    )));
    assert_eq!(focused_inputs(&field.tree), vec![false, true]);
    field.app.focus.activate(FocusArea::AuthPasswordEntry);
    for backwards in [false, true] {
        field
            .message(DomainMessage::Focus(FocusMessage::Traverse { backwards }))
            .await;
        assert_eq!(focused_inputs(&field.tree), vec![true, false]);
    }
}

#[tokio::test]
async fn input_ownership_includes_fields_outside_the_previous_allowlist() {
    let mut field = Field::new(Draft::Pin, "abcd");
    let mut element = view(&field.app, field.draft, field.window);
    let node = element.as_widget_mut().layout(
        &mut field.tree,
        &(),
        &layout::Limits::new(Size::ZERO, Size::new(400., 40.)),
    );
    let mut probe = input_focus::TextInputFocus::default();
    element.as_widget_mut().operate(
        &mut field.tree,
        Layout::new(&node),
        &(),
        &mut probe,
    );
    assert!(probe.focused);
}

/// What the app shows, by the name that Tab knows it by.
fn scene<'a>(
    app: &State,
    page: Element<'a, crate::domains::ui::messages::UiMessage>,
) -> Element<'a, DomainMessage> {
    let window = app.windows.get(WindowKind::Main).expect("a window");
    let scene = input_focus::scope_id(window, app.focus.input_generation());
    container(page.map(DomainMessage::from)).id(scene).into()
}

/// The settings with more on a page than a small window has room for.
fn long_page(app: &State) -> Element<'_, DomainMessage> {
    scene(app, crate::domains::ui::views::settings::view(app))
}

fn filters(app: &State) -> Element<'_, DomainMessage> {
    use crate::domains::ui::views::library_filter_panel::library_filter_panel;
    scene(app, library_filter_panel(app))
}

#[tokio::test]
async fn tab_brings_into_sight_what_it_reaches() {
    use crate::{
        common::focus::FocusMessage,
        domains::settings::{SettingsSection, update::refresh_scaled_runtime},
        testing::stage::{Stage, walk::Walk},
    };
    let mut app = Field::new(Draft::Password, "").app;
    app.domains.search.state.presentation = SearchPresentation::Hidden;
    app.domains.settings.current_section = SettingsSection::Performance;
    app.domains.settings.fine_tuning = true;
    app.domains.ui.state.scaling_context.set_user_scale(1.5);
    refresh_scaled_runtime(&mut app);
    let mut stage = Stage::new(900.0, 560.0);
    let size = stage.size;
    app.window_size = size;
    let pages: [(ViewState, fn(&State) -> Element<'_, DomainMessage>); 2] = [
        (ViewState::UserSettings, long_page),
        (ViewState::Library, filters),
    ];
    for (view, page) in pages {
        app.domains.ui.state.view = view;
        input_focus::synchronize(&mut app);
        stage.reset(size);
        let mut reached = 0;
        for backwards in [false, true] {
            for _ in 0..30 {
                let step = FocusMessage::Traverse { backwards };
                let step = DomainMessage::Focus(step);
                let task = crate::update::update(&mut app, step);
                let task = iced_runtime::task::into_stream(task);
                let mut steps = task.expect("the keyboard moves");
                while let Some(step) = steps.next().await {
                    if let iced_runtime::Action::Widget(step) = step {
                        stage.operate(page(&app), step);
                    }
                }
                let seen = stage.with(page(&app), |page, renderer, _| {
                    Walk::new(page, renderer, size).sees()
                });
                let view = &app.domains.ui.state.view;
                assert_ne!(seen, Some(false), "{view:?}, back: {backwards}");
                reached += usize::from(seen.is_some());
            }
        }
        assert!(reached > 40, "{reached}");
    }
}
