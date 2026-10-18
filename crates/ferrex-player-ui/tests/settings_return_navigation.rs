//! Navigation contract only. Use fresh XDG directories below /tmp at process
//! startup; State::new constructs real local services. No HTTP task is polled.
use ferrex_core::player_prelude::{AuthToken, UserPermissions};
use ferrex_player_ui::{
    common::{
        ViewState,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::{
        settings::{
            SettingsSection,
            workspace::{
                self, Loaded, Location, Message, Route, ViewportScope,
            },
        },
        ui::{
            messages::UiMessage,
            settings_ui::{SettingsUiMessage, update_settings_ui},
            shell_ui::{Scope, UiShellMessage, update::update_shell_ui},
        },
    },
    state::State,
};
use futures::StreamExt;
use uuid::Uuid;

fn isolated_state() -> State {
    for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
        let path = std::path::PathBuf::from(
            std::env::var_os(key).expect("isolated XDG environment"),
        );
        assert!(
            path.is_absolute()
                && path.starts_with(std::env::temp_dir())
                && path != std::env::temp_dir()
        );
    }
    State::new("http://127.0.0.1:9".into())
}

fn dispatch(state: &mut State, message: Message) -> DomainUpdateResult {
    update_settings_ui(state, SettingsUiMessage::Workspace(message))
}

fn scope(state: &State) -> ViewportScope {
    state
        .domains
        .settings
        .workspace
        .viewport
        .as_ref()
        .unwrap()
        .scope
        .clone()
}

fn offset(state: &State) -> f32 {
    state
        .domains
        .settings
        .workspace
        .viewport
        .as_ref()
        .unwrap()
        .offset
}

fn scrolled(state: &mut State, value: f32) {
    let current = scope(state);
    let _ = dispatch(state, Message::Scrolled(current, value));
}

fn loaded(state: &mut State) {
    let generation = state.domains.settings.workspace.generation;
    let _ = dispatch(state, Message::Loaded(generation, Ok(Loaded::default())));
}

async fn outputs(result: DomainUpdateResult) -> Vec<DomainMessage> {
    let mut messages = Vec::new();
    if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action {
                messages.push(message);
            }
        }
    }
    messages
}

#[tokio::test(flavor = "current_thread")]
async fn settings_child_back_and_fresh_sections_keep_their_own_navigation_context()
 {
    let mut state = isolated_state();
    let owner = Uuid::new_v4();
    let permissions = UserPermissions {
        user_id: owner,
        ..Default::default()
    };
    state.domains.auth.state.user_permissions = Some(permissions.clone());
    state.domains.settings.user_permissions = Some(permissions);
    state.is_authenticated = true;
    let client = ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
    client
        .set_token(Some(AuthToken {
            access_token: "navigation-fixture".into(),
            refresh_token: "navigation-fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: Some(owner),
            scope: Default::default(),
        }))
        .await;
    let session = client.admin_session().unwrap();
    let actor = Uuid::new_v4();

    // Security is not an account route. Its caller must work even when the
    // last account route was already Profile, or belonged to another page.
    for (previous_account_route, previously_bound) in
        [(Route::Profile, false), (Route::User(Some(actor)), true)]
    {
        state.domains.settings.workspace = workspace::Workspace::default();
        if previously_bound {
            state.domains.settings.workspace.identity = Some(owner);
            state.domains.settings.workspace.session = Some(session.clone());
        } else {
            assert_eq!(state.domains.settings.workspace.identity, None);
        }
        state.domains.settings.workspace.route = previous_account_route;
        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.ui.state.scope = Scope::Home;
        state.domains.ui.state.navigation_history = vec![ViewState::Library];
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(SettingsSection::Security),
        );
        // UserAuthenticated resets the workspace. A fresh signed-in Security
        // entry must bind that existing identity before any account page has
        // been visited, so the first real viewport observation is retained.
        assert_eq!(state.domains.settings.workspace.identity, Some(owner));
        assert_eq!(offset(&state), 0.0);
        scrolled(&mut state, 240.0);
        assert_eq!(offset(&state), 240.0);
        // Supply only the unpolled read capability for subsequent page loads.
        // The initial section binding and viewport assertion above do not seed
        // workspace identity or depend on this fixture capability.
        state.domains.settings.workspace.session = Some(session.clone());
        let security_scope = scope(&state);
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::ShowChangePassword,
        );
        assert_eq!(
            state.domains.settings.current_section,
            SettingsSection::Profile
        );
        assert_eq!(state.domains.settings.workspace.route, Route::Profile);
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::UserSettings
        ));
        assert!(matches!(
            state.domains.ui.state.navigation_history.as_slice(),
            [ViewState::Library]
        ));
        assert_eq!(offset(&state), 0.0);
        let profile_scope = scope(&state);
        let _ = dispatch(&mut state, Message::Scrolled(security_scope, 999.0));
        let _ = dispatch(
            &mut state,
            Message::Scrolled(profile_scope.clone(), 999.0),
        );
        assert_eq!(
            offset(&state),
            0.0,
            "late caller/loading viewports cannot replace the child target"
        );
        loaded(&mut state);
        scrolled(&mut state, 80.0);
        assert_eq!(offset(&state), 80.0);
        assert!(
            state
                .focus
                .active_field_ids()
                .is_some_and(|fields| !fields.is_empty())
        );

        let back = dispatch(&mut state, Message::Back);
        assert!(
            outputs(back).await.is_empty(),
            "local Back must not emit global navigation"
        );
        assert_eq!(
            state.domains.settings.current_section,
            SettingsSection::Security
        );
        assert_eq!(offset(&state), 240.0);
        assert!(state.domains.settings.workspace.stack.is_empty());
        assert!(
            state.focus.active_field_ids().is_none(),
            "hidden Profile fields must leave the focus group"
        );
        assert!(matches!(
            state.domains.ui.state.navigation_history.as_slice(),
            [ViewState::Library]
        ));
        let _ = dispatch(&mut state, Message::Scrolled(profile_scope, 999.0));
        assert_eq!(offset(&state), 240.0);

        // A fresh section does not borrow Security's viewport, and a late
        // callback cannot overwrite it. Returning to a section is a root entry.
        let security_scope = scope(&state);
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(SettingsSection::Devices),
        );
        assert_eq!(offset(&state), 0.0);
        let _ = dispatch(&mut state, Message::Scrolled(security_scope, 999.0));
        assert_eq!(offset(&state), 0.0);
        loaded(&mut state);
        scrolled(&mut state, 60.0);
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(SettingsSection::Security),
        );
        assert_eq!(offset(&state), 0.0);
        assert_eq!(
            Location::new(SettingsSection::Security, &Route::Profile),
            Location::new(SettingsSection::Security, &Route::User(Some(actor)))
        );

        // Choosing Profile directly replaces the child history. Its Back must
        // still use the existing outer shell navigation exactly once.
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::ShowChangePassword,
        );
        loaded(&mut state);
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(SettingsSection::Profile),
        );
        loaded(&mut state);
        assert!(state.domains.settings.workspace.stack.is_empty());
        assert!(
            state
                .focus
                .active_field_ids()
                .is_some_and(|fields| !fields.is_empty())
        );
        let direct_back = dispatch(&mut state, Message::Back);
        let mut outer = outputs(direct_back).await;
        assert_eq!(outer.len(), 1);
        let DomainMessage::Ui(UiMessage::Shell(
            message @ UiShellMessage::NavigateBack,
        )) = outer.remove(0)
        else {
            panic!("direct Profile Back must use the existing shell Back");
        };
        let _ = update_shell_ui(&mut state, message);
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert!(state.domains.ui.state.navigation_history.is_empty());
        assert!(
            state.focus.active_field_ids().is_none(),
            "direct Profile Back must release its managed field group before the deferred shell exit"
        );
    }

    // Existing nested account navigation uses the same stack and retains the
    // actor's own route and viewport across a content-access child.
    state.domains.ui.state.view = ViewState::UserSettings;
    let _ = update_settings_ui(
        &mut state,
        SettingsUiMessage::NavigateToSection(SettingsSection::Users),
    );
    loaded(&mut state);
    scrolled(&mut state, 20.0);
    let _ = dispatch(&mut state, Message::Open(Route::User(Some(actor))));
    loaded(&mut state);
    scrolled(&mut state, 160.0);
    let _ = dispatch(&mut state, Message::Open(Route::Content(actor)));
    loaded(&mut state);
    let _ = dispatch(&mut state, Message::Back);
    loaded(&mut state);
    assert_eq!(
        state.domains.settings.current_section,
        SettingsSection::Users
    );
    assert_eq!(
        state.domains.settings.workspace.route,
        Route::User(Some(actor))
    );
    assert_eq!(offset(&state), 160.0);
    let _ = dispatch(&mut state, Message::Back);
    loaded(&mut state);
    assert_eq!(state.domains.settings.workspace.route, Route::Users);
    assert_eq!(offset(&state), 20.0);
}
