//! Navigation and saved-account target contract. Use fresh XDG directories below
//! /tmp at startup; State::new constructs real local services. No HTTP task is polled.
use ferrex_core::player_prelude::{AuthToken, UserPermissions};
use ferrex_player_api::admin::ManagedUser;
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
            settings_ui::{
                RuntimeConfigMessage, SettingsUiMessage, update_settings_ui,
            },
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
    loaded_with(state, Loaded::default());
}

fn loaded_with(state: &mut State, data: Loaded) {
    let generation = state.domains.settings.workspace.generation;
    let _ = dispatch(state, Message::Loaded(generation, Ok(data)));
}

fn saved_account(id: Uuid, username: &str, display_name: &str) -> ManagedUser {
    ManagedUser {
        id,
        username: username.into(),
        display_name: display_name.into(),
        email: None,
        avatar_url: None,
        is_active: true,
        roles: vec!["user".into()],
        session_count: 1,
    }
}

struct ScrollPosition {
    y: f32,
    writes: usize,
}

impl iced::advanced::widget::operation::Scrollable for ScrollPosition {
    fn snap_to(
        &mut self,
        _: iced::widget::scrollable::RelativeOffset<Option<f32>>,
    ) {
        panic!("navigation should use an absolute scroll target");
    }

    fn scroll_to(
        &mut self,
        offset: iced::widget::scrollable::AbsoluteOffset<Option<f32>>,
    ) {
        if let Some(y) = offset.y {
            self.y = y;
            self.writes += 1;
        }
    }

    fn scroll_by(
        &mut self,
        _: iced::widget::scrollable::AbsoluteOffset,
        _: iced::Rectangle,
        _: iced::Rectangle,
    ) {
        panic!("navigation should use an absolute scroll target");
    }
}

async fn drive_task(
    result: DomainUpdateResult,
    scrollers: &mut [(iced::widget::Id, ScrollPosition)],
) -> Vec<DomainMessage> {
    let mut messages = Vec::new();
    if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
        while let Some(action) = stream.next().await {
            match action {
                iced_runtime::Action::Output(message) => messages.push(message),
                iced_runtime::Action::Widget(mut operation) => {
                    for (id, position) in scrollers.iter_mut() {
                        operation.scrollable(
                            Some(id),
                            iced::Rectangle::default(),
                            iced::Rectangle::default(),
                            iced::Vector::ZERO,
                            position,
                        );
                    }
                }
                _ => {}
            }
        }
    }
    messages
}

async fn outputs(result: DomainUpdateResult) -> Vec<DomainMessage> {
    drive_task(result, &mut []).await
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
        let current = state.domains.ui.state.view.clone();
        ferrex_player_ui::domains::ui::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, current],
        );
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
        assert!(state.domains.ui.state.navigation.depth() == 2
            && matches!(
                ferrex_player_ui::domains::ui::shell_ui::navigation::below_view(&state),
                Some(ViewState::Library)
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
        assert!(state.domains.ui.state.navigation.depth() == 2
            && matches!(
                ferrex_player_ui::domains::ui::shell_ui::navigation::below_view(&state),
                Some(ViewState::Library)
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
        assert!(state.domains.ui.state.navigation.depth() == 1);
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

    // A child must keep the selected account's saved identity after its read
    // replaces loaded.users. Neither editable drafts nor the signed-in owner
    // can supply that identity.
    let saved = saved_account(actor, "qa_actor", "Saved actor");
    let admin = saved_account(owner, "qa_admin", "Signed-in administrator");
    let accounts = |account: &ManagedUser| Loaded {
        users: vec![account.clone(), admin.clone()],
        ..Default::default()
    };
    let _ = dispatch(&mut state, Message::Refresh);
    loaded_with(&mut state, accounts(&saved));
    let _ = dispatch(&mut state, Message::Open(Route::User(Some(actor))));
    loaded_with(&mut state, accounts(&saved));
    let _ = dispatch(
        &mut state,
        Message::Edit("display_name".into(), "Unsaved rename".into()),
    );
    let _ = dispatch(
        &mut state,
        Message::Edit("username".into(), "unsaved_username".into()),
    );
    for child in [
        Route::Content(actor),
        Route::Permissions(actor),
        Route::Sessions(Some(actor)),
    ] {
        scrolled(&mut state, 148.0);
        let _ = dispatch(&mut state, Message::Open(child));
        loaded(&mut state);
        assert!(state.domains.settings.workspace.loaded.users.is_empty());
        assert_eq!(
            state.domains.settings.workspace.account_label(actor),
            "Saved actor (qa_actor)"
        );
        let _ = dispatch(&mut state, Message::Refresh);
        loaded(&mut state);
        assert_eq!(
            state.domains.settings.workspace.account_label(actor),
            "Saved actor (qa_actor)"
        );
        let _ = dispatch(&mut state, Message::Back);
        loaded_with(&mut state, accounts(&saved));
        assert_eq!(
            state.domains.settings.workspace.route,
            Route::User(Some(actor))
        );
        assert_eq!(offset(&state), 148.0);
    }

    // Fresh server identity may change while the unsaved form stays intact.
    let renamed = saved_account(actor, "qa_actor", "Saved actor renamed");
    let _ = dispatch(&mut state, Message::Refresh);
    loaded_with(&mut state, accounts(&renamed));
    assert_eq!(
        state.domains.settings.workspace.account_label(actor),
        "Saved actor renamed (qa_actor)"
    );
    assert_eq!(
        state
            .domains
            .settings
            .workspace
            .draft()
            .text("display_name"),
        "Unsaved rename"
    );

    let stale_generation = state.domains.settings.workspace.generation;
    let unknown = Uuid::new_v4();
    let _ = dispatch(&mut state, Message::Open(Route::Permissions(unknown)));
    let _ = dispatch(
        &mut state,
        Message::Loaded(
            stale_generation,
            Ok(Loaded {
                users: vec![admin.clone()],
                ..Default::default()
            }),
        ),
    );
    assert!(state.domains.settings.workspace.busy);
    loaded(&mut state);
    assert!(state.domains.settings.workspace.target_account.is_none());
    assert_eq!(
        state.domains.settings.workspace.account_label(unknown),
        format!("Account {unknown}")
    );

    let _ = dispatch(&mut state, Message::Back);
    loaded_with(&mut state, accounts(&renamed));
    let _ = dispatch(&mut state, Message::Refresh);
    loaded(&mut state);
    assert_eq!(
        state.domains.settings.workspace.account_label(actor),
        format!("Account {actor}")
    );
    let _ = dispatch(&mut state, Message::Refresh);
    loaded_with(&mut state, accounts(&renamed));

    // Leaving the account for Libraries retires both its caller and label.
    // Late account observations/completions cannot resurrect that context.
    scrolled(&mut state, 240.0);
    let actor_scope = scope(&state);
    let _ = dispatch(&mut state, Message::Refresh);
    let actor_generation = state.domains.settings.workspace.generation;
    let _ = update_settings_ui(
        &mut state,
        SettingsUiMessage::ShowLibraryManagement,
    );
    assert!(state.domains.settings.workspace.stack.is_empty());
    assert!(state.domains.settings.workspace.target_account.is_none());
    assert_eq!(
        scope(&state).location,
        Location::Section(SettingsSection::Libraries)
    );
    assert_eq!(offset(&state), 0.0);
    let _ = dispatch(&mut state, Message::Scrolled(actor_scope, 999.0));
    let _ = dispatch(
        &mut state,
        Message::Loaded(actor_generation, Ok(accounts(&renamed))),
    );
    assert!(state.domains.settings.workspace.target_account.is_none());
    assert_eq!(offset(&state), 0.0);
    let library_scope = scope(&state);
    let _ = update_settings_ui(&mut state, SettingsUiMessage::FetchScanMetrics);
    assert_eq!(
        scope(&state),
        library_scope,
        "ordinary metrics refresh must not re-enter the root viewport"
    );
    assert_eq!(
        state.domains.settings.workspace.drafts[&Route::User(Some(actor))]
            .text("display_name"),
        "Unsaved rename"
    );
    let _ = update_settings_ui(
        &mut state,
        SettingsUiMessage::NavigateToSection(SettingsSection::Libraries),
    );
    assert_ne!(scope(&state), library_scope);
    assert_eq!(
        scope(&state).location,
        Location::Section(SettingsSection::Libraries)
    );

    // Exercise the actual emitted widget operations, not only the domain's
    // viewport value. Owned scrollers can otherwise inherit the actor's old
    // Iced state while the domain already reports zero. These operation sinks
    // have no layout/renderer and make no native pixel-offset claim.
    for (section, id) in [
        (
            SettingsSection::Display,
            workspace::DISPLAY_SETTINGS_SCROLL_ID,
        ),
        (SettingsSection::Theme, "appearance-theme-scroll"),
        (SettingsSection::Performance, "settings-performance"),
        (
            SettingsSection::Libraries,
            workspace::LIBRARY_MANAGEMENT_SCROLL_ID,
        ),
    ] {
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(SettingsSection::Users),
        );
        loaded_with(&mut state, accounts(&renamed));
        let _ = dispatch(&mut state, Message::Open(Route::User(Some(actor))));
        loaded_with(&mut state, accounts(&renamed));
        scrolled(&mut state, 480.0);
        let caller_scope = scope(&state);
        let caller_id = caller_scope.location.scroll_id().unwrap();
        state.domains.settings.workspace.performance_scroll_y = 333.0;
        let mut scrollers = [
            (
                iced::widget::Id::from(id),
                ScrollPosition {
                    y: 480.0,
                    writes: 0,
                },
            ),
            (
                caller_id,
                ScrollPosition {
                    y: 480.0,
                    writes: 0,
                },
            ),
        ];
        let entry = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(section),
        );
        let _ = drive_task(entry, &mut scrollers).await;
        assert_eq!(scrollers[0].1.y, 0.0, "fresh {section:?} widget target");
        assert_eq!(scrollers[0].1.writes, 1);
        assert_eq!(scrollers[1].1.y, 480.0, "caller is not the entry target");
        assert_eq!(scrollers[1].1.writes, 0);
        assert_eq!(scope(&state).location, Location::Section(section));
        assert!(state.domains.settings.workspace.stack.is_empty());
        assert_eq!(offset(&state), 0.0);
        assert_eq!(
            state.domains.settings.workspace.performance_scroll_y,
            if section == SettingsSection::Performance {
                0.0
            } else {
                333.0
            },
        );
        let _ = dispatch(&mut state, Message::Scrolled(caller_scope, 999.0));
        assert_eq!(offset(&state), 0.0);
        assert_eq!(
            state.domains.settings.workspace.drafts[&Route::User(Some(actor))]
                .text("display_name"),
            "Unsaved rename"
        );

        let entry_scope = scope(&state);
        scrollers[0].1 = ScrollPosition {
            y: 137.0,
            writes: 0,
        };
        if section == SettingsSection::Performance {
            let _ = update_settings_ui(
                &mut state,
                SettingsUiMessage::PerformanceScrolled(137.0),
            );
            let change = update_settings_ui(
                &mut state,
                SettingsUiMessage::RuntimeConfig(
                    RuntimeConfigMessage::HoverTransition(258),
                ),
            );
            let _ = drive_task(change, &mut scrollers).await;
            assert_eq!(scrollers[0].1.y, 137.0);
            assert_eq!(scrollers[0].1.writes, 1);
            assert_eq!(scope(&state), entry_scope);

            // An explicit fresh entry retires that cache before the next
            // control change; the in-page retention above remains intact.
            let entry = update_settings_ui(
                &mut state,
                SettingsUiMessage::NavigateToSection(section),
            );
            let _ = drive_task(entry, &mut scrollers).await;
            assert_eq!(scrollers[0].1.y, 0.0);
            assert_eq!(
                state.domains.settings.workspace.performance_scroll_y,
                0.0
            );
            let change = update_settings_ui(
                &mut state,
                SettingsUiMessage::RuntimeConfig(
                    RuntimeConfigMessage::HoverTransition(259),
                ),
            );
            let _ = drive_task(change, &mut scrollers).await;
            assert_eq!(scrollers[0].1.y, 0.0);
        } else if section == SettingsSection::Libraries {
            let refresh = update_settings_ui(
                &mut state,
                SettingsUiMessage::FetchScanMetrics,
            );
            let _ = drive_task(refresh, &mut scrollers).await;
            assert_eq!(scrollers[0].1.y, 137.0);
            assert_eq!(scrollers[0].1.writes, 0);
            assert_eq!(scope(&state), entry_scope);
        }
    }

    // A response from the preceding signed-in account cannot rebind its target.
    let _ = update_settings_ui(
        &mut state,
        SettingsUiMessage::NavigateToSection(SettingsSection::Users),
    );
    loaded_with(&mut state, accounts(&renamed));
    let _ = dispatch(&mut state, Message::Open(Route::User(Some(actor))));
    loaded_with(&mut state, accounts(&renamed));
    let _ = dispatch(&mut state, Message::Open(Route::Sessions(Some(actor))));
    let old_generation = state.domains.settings.workspace.generation;
    let next_owner = Uuid::new_v4();
    let next_permissions = UserPermissions {
        user_id: next_owner,
        ..Default::default()
    };
    state.domains.auth.state.user_permissions = Some(next_permissions.clone());
    state.domains.settings.user_permissions = Some(next_permissions);
    let _ = dispatch(
        &mut state,
        Message::Loaded(old_generation, Ok(accounts(&renamed))),
    );
    assert_eq!(state.domains.settings.workspace.identity, Some(next_owner));
    assert!(state.domains.settings.workspace.target_account.is_none());
    assert!(state.domains.settings.workspace.stack.is_empty());
    assert_eq!(
        state.domains.settings.workspace.account_label(actor),
        format!("Account {actor}")
    );
}

async fn library_settings_proxy(
    state: &mut State,
    message: SettingsUiMessage,
) -> DomainUpdateResult {
    let mut messages = outputs(update_settings_ui(state, message)).await;
    assert_eq!(messages.len(), 1);
    let DomainMessage::Library(message) = messages.pop().unwrap() else {
        panic!("expected the existing library proxy");
    };
    ferrex_player_ui::domains::library::update::update_library(state, message)
}

#[tokio::test(flavor = "current_thread")]
async fn library_editor_entry_cancel_restores_measured_list_without_refresh_reset()
 {
    use ferrex_model::{Library, LibraryLikeMut, LibraryType};
    let existing =
        Library::new("Existing fixture".into(), LibraryType::Movies, vec![]);
    for library in [None, Some(existing)] {
        let mut state = isolated_state();
        state.domains.ui.state.view = ViewState::UserSettings;
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(SettingsSection::Libraries),
        );
        scrolled(&mut state, 420.0);
        let caller_scope = scope(&state);
        let caller_id = caller_scope
            .location
            .scroll_id()
            .expect("measured Libraries viewport");
        let open = library_settings_proxy(
            &mut state,
            SettingsUiMessage::ShowLibraryForm(library),
        )
        .await;
        let child_scope = scope(&state);
        let child_id = child_scope.location.scroll_id().unwrap();
        assert_ne!(child_scope.location, caller_scope.location);
        assert_ne!(
            child_id, caller_id,
            "the editor must not reuse the list widget's scroll state"
        );
        let mut scrollers = [
            (
                caller_id,
                ScrollPosition {
                    y: 420.0,
                    writes: 0,
                },
            ),
            (
                child_id,
                ScrollPosition {
                    y: 420.0,
                    writes: 0,
                },
            ),
        ];
        let _ = drive_task(open, &mut scrollers).await;
        assert_eq!(scrollers[0].1.y, 420.0);
        assert_eq!(scrollers[0].1.writes, 0);
        assert_eq!(scrollers[1].1.y, 0.0);
        assert_eq!(scrollers[1].1.writes, 1);
        assert_eq!(offset(&state), 0.0);
        scrolled(&mut state, 1250.0);
        let _ = dispatch(&mut state, Message::Scrolled(caller_scope, 9999.0));
        assert_eq!(
            offset(&state),
            1250.0,
            "late list observations cannot overwrite the child"
        );
        let close = library_settings_proxy(
            &mut state,
            SettingsUiMessage::HideLibraryForm,
        )
        .await;
        let _ = drive_task(close, &mut scrollers).await;
        assert!(state.domains.library.state.library_form_data.is_none());
        assert_eq!(
            scope(&state).location,
            Location::Section(SettingsSection::Libraries)
        );
        assert_eq!(offset(&state), 420.0);
        assert_eq!(scrollers[0].1.y, 420.0);
        assert_eq!(scrollers[0].1.writes, 1);
        assert_eq!(
            scrollers[1].1.y, 0.0,
            "closing does not target the retired editor widget"
        );
        assert!(state.domains.settings.workspace.stack.is_empty());
        let list_scope = scope(&state);
        let _ = dispatch(&mut state, Message::Scrolled(child_scope, 9999.0));
        assert_eq!(offset(&state), 420.0);
        scrollers[0].1.writes = 0;
        let refresh =
            update_settings_ui(&mut state, SettingsUiMessage::FetchScanMetrics);
        let _ = drive_task(refresh, &mut scrollers).await;
        assert_eq!(scrollers[0].1.y, 420.0);
        assert_eq!(
            scrollers[0].1.writes, 0,
            "unrelated refresh cannot reset the list"
        );
        assert_eq!(scope(&state), list_scope);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn library_editor_resize_retains_draft_identity_and_header_back_caller() {
    use ferrex_model::{Library, LibraryLikeMut, LibraryType};
    use ferrex_player_ui::domains::ui::window_ui::{
        WindowUiMessage, update::update_window_ui,
    };
    let existing =
        Library::new("Existing fixture".into(), LibraryType::Movies, vec![]);
    let existing_id = existing.id;
    let mut state = isolated_state();
    state.domains.ui.state.view = ViewState::UserSettings;
    let current = state.domains.ui.state.view.clone();
    ferrex_player_ui::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    let _ = update_settings_ui(
        &mut state,
        SettingsUiMessage::NavigateToSection(SettingsSection::Libraries),
    );
    scrolled(&mut state, 420.0);
    let list_id = scope(&state).location.scroll_id().unwrap();
    drop(
        library_settings_proxy(
            &mut state,
            SettingsUiMessage::ShowLibraryForm(Some(existing.clone())),
        )
        .await,
    );
    drop(update_settings_ui(
        &mut state,
        SettingsUiMessage::UpdateLibraryFormName("Retained local draft".into()),
    ));
    scrolled(&mut state, 600.0);
    let editor_scope = scope(&state);
    let editor_id = editor_scope.location.scroll_id().unwrap();
    for size in [
        iced::Size::new(1440.0, 900.0),
        iced::Size::new(960.0, 540.0),
        iced::Size::new(1440.0, 900.0),
    ] {
        drop(update_window_ui(
            &mut state,
            WindowUiMessage::WindowResized(size),
        ));
        assert_eq!(state.window_size, size);
        let form = state
            .domains
            .library
            .state
            .library_form_data
            .as_ref()
            .unwrap();
        assert_eq!(form.id, existing_id);
        assert_eq!(form.name, "Retained local draft");
        assert!(form.editing);
        assert_eq!(scope(&state), editor_scope);
        assert_eq!(scope(&state).location.scroll_id(), Some(editor_id.clone()));
        assert_eq!(offset(&state), 600.0);
    }
    let mut scrollers = [
        (
            list_id,
            ScrollPosition {
                y: 990.0,
                writes: 0,
            },
        ),
        (
            editor_id,
            ScrollPosition {
                y: 600.0,
                writes: 0,
            },
        ),
    ];
    let back = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    let _ = drive_task(back, &mut scrollers).await;
    assert!(state.domains.library.state.library_form_data.is_none());
    assert_eq!(offset(&state), 420.0);
    assert_eq!(scrollers[0].1.y, 420.0);
    assert_eq!(scrollers[0].1.writes, 1);
    assert_eq!(scrollers[1].1.y, 600.0);
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    assert!(
        state.domains.ui.state.navigation.depth() == 2
            && matches!(
                ferrex_player_ui::domains::ui::shell_ui::navigation::below_view(
                    &state
                ),
                Some(ViewState::Library)
            )
    );
    // Reopening the same library starts a new measured visit at top. A queued
    // callback from the prior editor cannot replace this visit after resize.
    drop(
        library_settings_proxy(
            &mut state,
            SettingsUiMessage::ShowLibraryForm(Some(existing)),
        )
        .await,
    );
    assert_ne!(scope(&state), editor_scope);
    assert_eq!(offset(&state), 0.0);
    let _ = dispatch(&mut state, Message::Scrolled(editor_scope, 9999.0));
    assert_eq!(offset(&state), 0.0);
}

fn return_to_security(state: &mut State) {
    // An account page's load holds settings navigation until it settles.
    if state.domains.settings.workspace.busy {
        loaded(state);
    }
    let _ = update_settings_ui(
        state,
        SettingsUiMessage::NavigateToSection(SettingsSection::Security),
    );
    assert_eq!(
        state.domains.settings.current_section,
        SettingsSection::Security
    );
}

fn open_pin_form(state: &mut State) {
    return_to_security(state);
    let security = &mut state.domains.settings.security;
    security.showing_pin_change = true;
    security.pin_current = "0000".into();
    security.pin_new = "1234".into();
    security.pin_confirm = "1234".into();
}

fn assert_pin_form_closed(state: &State, after: &str) {
    let security = &state.domains.settings.security;
    assert!(
        !security.showing_pin_change
            && security.pin_current.is_empty()
            && security.pin_new.is_empty()
            && security.pin_confirm.is_empty(),
        "{after} left the Security PIN form open with its digits"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn leaving_security_closes_the_pin_form_for_every_section() {
    let mut state = isolated_state();
    state.domains.ui.state.scope = Scope::Home;
    ferrex_player_ui::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::UserSettings],
    );
    // Account sections and Libraries skip the settings reducer; Playback
    // goes through it. All must close the form before Security returns.
    for section in [
        SettingsSection::Libraries,
        SettingsSection::Profile,
        SettingsSection::Devices,
        SettingsSection::Users,
        SettingsSection::Server,
        SettingsSection::Playback,
    ] {
        open_pin_form(&mut state);
        let _ = update_settings_ui(
            &mut state,
            SettingsUiMessage::NavigateToSection(section),
        );
        assert_eq!(state.domains.settings.current_section, section);
        assert_pin_form_closed(&state, &format!("{section:?}"));
        return_to_security(&mut state);
        assert_pin_form_closed(&state, &format!("returning from {section:?}"));
    }
    // The header and ten-foot shortcuts switch sections in place.
    for message in [
        SettingsUiMessage::ShowLibraryManagement,
        SettingsUiMessage::ShowUserManagement,
        SettingsUiMessage::ShowAdminDashboard,
    ] {
        let name = format!("{message:?}");
        open_pin_form(&mut state);
        let _ = update_settings_ui(&mut state, message);
        assert_ne!(
            state.domains.settings.current_section,
            SettingsSection::Security
        );
        assert_pin_form_closed(&state, &name);
    }
}
