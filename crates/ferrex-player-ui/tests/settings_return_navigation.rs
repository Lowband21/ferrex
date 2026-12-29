//! Where the settings lead, and what they leave behind. Use fresh XDG
//! directories below /tmp at startup; State::new constructs real local
//! services. No HTTP task is polled.
use ferrex_core::player_prelude::{AuthToken, UserPermissions};
use ferrex_design::{
    look::Look,
    palette::{Colors, Palette, Seed},
};
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_kit::palette;
use ferrex_player_ui::{
    common::{
        ViewState,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::{
        settings::{
            SettingsSection, shared_look,
            workspace::{Loaded, Message, Route, Workspace, scroll_id},
        },
        ui::{
            settings_ui::{SettingsUiMessage, update_settings_ui},
            shell_ui::{Scope, UiShellMessage},
        },
    },
    state::State,
};
use futures::StreamExt;
use serde_json::json;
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

/// An account whose sign-in can ask the server, which nobody answers.
async fn sign_in(state: &mut State, account: Uuid) {
    let client = ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
    let token = AuthToken {
        access_token: "navigation-fixture".into(),
        refresh_token: "navigation-fixture".into(),
        expires_in: 3600,
        session_id: None,
        device_session_id: None,
        user_id: Some(account),
        scope: Default::default(),
    };
    client.set_token(Some(token)).await;
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: account,
        ..Default::default()
    });
    state.is_authenticated = true;
    let page = &mut state.domains.settings.workspace;
    *page = Workspace::default();
    page.identity = Some(account);
    page.session = Some(client.admin_session().unwrap());
}

fn go_to(state: &mut State, section: SettingsSection) -> DomainUpdateResult {
    update_settings_ui(state, SettingsUiMessage::NavigateToSection(section))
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

/// Carries out what an update asks of the widgets.
async fn drive_task(
    result: DomainUpdateResult,
    scrollers: &mut [(iced::widget::Id, ScrollPosition)],
) {
    let Some(mut stream) = iced_runtime::task::into_stream(result.task) else {
        return;
    };
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Widget(mut operation) = action {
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
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_section_begins_at_its_top_and_moves_no_other() {
    let mut state = isolated_state();
    state.domains.ui.state.view = ViewState::UserSettings;
    for section in [
        SettingsSection::Display,
        SettingsSection::Theme,
        SettingsSection::Performance,
    ] {
        drop(go_to(&mut state, SettingsSection::Security));
        let before = scroll_id(&state);
        let entered = go_to(&mut state, section);
        // The widgets keep how far they were scrolled, so it takes the real
        // operation to bring one back to its top.
        let scrolled = || ScrollPosition {
            y: 480.0,
            writes: 0,
        };
        let mut scrollers =
            [(scroll_id(&state), scrolled()), (before, scrolled())];
        drive_task(entered, &mut scrollers).await;
        let [(_, here), (_, there)] = scrollers;
        assert_eq!((here.y, here.writes), (0.0, 1), "{section:?}");
        assert_eq!((there.y, there.writes), (480.0, 0), "{section:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_next_account_gets_nothing_of_the_one_before() {
    let mut state = isolated_state();
    state.domains.ui.state.view = ViewState::UserSettings;
    let [first, next] = [Uuid::new_v4(), Uuid::new_v4()];
    sign_in(&mut state, first).await;
    drop(go_to(&mut state, SettingsSection::Profile));
    let asked = state.domains.settings.workspace.generation;
    drop(dispatch(&mut state, Message::Name("Ada".into())));

    let rights = state.domains.auth.state.user_permissions.as_mut();
    rights.unwrap().user_id = next;
    let late = Loaded {
        data: json!({"username": "ada", "display_name": "Ada"}),
        ..Default::default()
    };
    drop(dispatch(&mut state, Message::Loaded(asked, Ok(late))));
    let page = &state.domains.settings.workspace;
    assert_eq!(page.identity, Some(next));
    assert!(page.loaded.data.is_null());
    assert!(page.name.is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn a_password_in_the_making_belongs_to_its_account_and_its_section() {
    let mut state = isolated_state();
    state.domains.ui.state.view = ViewState::UserSettings;
    let owner = Uuid::new_v4();
    sign_in(&mut state, owner).await;
    // Nobody has opened a page of the account yet.
    state.domains.settings.workspace = Workspace::default();
    drop(go_to(&mut state, SettingsSection::Security));
    assert_eq!(state.domains.settings.workspace.identity, Some(owner));
    let change = SettingsUiMessage::ShowChangePassword;
    drop(update_settings_ui(&mut state, change));
    drop(dispatch(&mut state, Message::Password("half typed".into())));
    let settings = &state.domains.settings;
    assert_eq!(settings.workspace.password, "half typed");
    assert!(settings.security.showing_password_change);

    drop(go_to(&mut state, SettingsSection::Display));
    let settings = &state.domains.settings;
    assert!(settings.workspace.password.is_empty());
    assert!(!settings.security.showing_password_change);
}

fn return_to_security(state: &mut State) {
    drop(go_to(state, SettingsSection::Security));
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
async fn no_way_out_of_the_settings_leaves_a_password_behind() {
    use ferrex_player_ui::{domains::ui::shell_ui::navigation, update::update};
    let mut state = isolated_state();
    let shell = |message: UiShellMessage| DomainMessage::Ui(message.into());
    for (way, message, signed_in) in [
        ("Home", shell(UiShellMessage::NavigateHome), true),
        ("Back", shell(UiShellMessage::NavigateBack), true),
        (
            "Opening the settings anew",
            DomainMessage::Ui(SettingsUiMessage::ShowSettings.into()),
            true,
        ),
        ("The end of the sign-in", DomainMessage::NoOp, false),
    ] {
        state.is_authenticated = true;
        navigation::stack(
            &mut state,
            &[ViewState::Library, ViewState::UserSettings],
        );
        open_pin_form(&mut state);
        for message in [
            SettingsUiMessage::ShowChangePassword,
            SettingsUiMessage::TogglePasswordVisibility,
        ] {
            let _ = update_settings_ui(&mut state, message);
        }
        for typed in [
            Message::CurrentPassword("Old-secret-1".into()),
            Message::Password("New-secret-2".into()),
            Message::ConfirmPassword("New-secret-2".into()),
        ] {
            let _ = dispatch(&mut state, typed);
        }
        assert!(state.domains.settings.security.password_show);

        state.is_authenticated = signed_in;
        let _ = update(&mut state, message);
        assert_pin_form_closed(&state, way);
        let settings = &state.domains.settings;
        let page = &settings.workspace;
        assert!(
            page.current_password.is_empty()
                && page.password.is_empty()
                && page.confirm_password.is_empty(),
            "{way} left what was typed"
        );
        assert!(
            !settings.security.showing_password_change
                && !settings.security.password_show,
            "{way} left the form open"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_page_on_its_way_keeps_nobody_there_but_a_change_does() {
    let mut state = isolated_state();
    state.domains.ui.state.view = ViewState::UserSettings;
    sign_in(&mut state, Uuid::new_v4()).await;
    let go = |state: &mut State, section| {
        drop(go_to(state, section));
        state.domains.settings.current_section == section
    };

    assert!(go(&mut state, SettingsSection::Profile));
    assert!(state.domains.settings.workspace.busy);
    assert!(go(&mut state, SettingsSection::Devices));
    assert_eq!(state.domains.settings.workspace.route, Route::Devices);
    let late = state.domains.settings.workspace.generation;
    assert!(go(&mut state, SettingsSection::Playback));
    assert!(!state.domains.settings.workspace.busy);
    let late = Message::Loaded(late, Err("too late".into()));
    let _ = dispatch(&mut state, late);
    assert!(state.domains.settings.workspace.error.is_none());

    // A name that is being saved needs its page until the answer is there.
    assert!(go(&mut state, SettingsSection::Profile));
    let asked = state.domains.settings.workspace.generation;
    let page = Message::Loaded(asked, Ok(Loaded::default()));
    let _ = dispatch(&mut state, page);
    let _ = dispatch(&mut state, Message::Name("Ada".into()));
    let _ = dispatch(&mut state, Message::SaveName);
    assert!(state.domains.settings.workspace.is_changing());
    assert!(!go(&mut state, SettingsSection::Playback));
}

#[tokio::test(flavor = "current_thread")]
async fn leaving_security_closes_the_pin_form_for_every_section() {
    let mut state = isolated_state();
    state.domains.ui.state.scope = Scope::Home;
    ferrex_player_ui::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::UserSettings],
    );
    // Profile and Devices skip the settings reducer; Playback goes through it.
    // All must close the form before Security returns.
    for section in [
        SettingsSection::Profile,
        SettingsSection::Devices,
        SettingsSection::Playback,
    ] {
        open_pin_form(&mut state);
        drop(go_to(&mut state, section));
        assert_eq!(state.domains.settings.current_section, section);
        assert_pin_form_closed(&state, &format!("{section:?}"));
        return_to_security(&mut state);
        assert_pin_form_closed(&state, &format!("returning from {section:?}"));
    }
}

/// All tests of a process share its colors, and the others here look at none.
#[tokio::test(flavor = "current_thread")]
async fn the_app_has_the_colors_of_an_account_from_its_sign_in_on() {
    let mut state = isolated_state();
    let look = Look {
        colors: Colors {
            seed: Seed {
                hue: 300.0,
                ..Seed::SEA
            },
            ..Colors::default()
        },
        ..Look::default()
    };
    let service = TestApiService::new("http://127.0.0.1:9");
    let mut user = service.fetch_current_user().await.unwrap();
    user.preferences.look = Some(serde_json::to_value(look).unwrap());
    assert_eq!(palette(), Palette::DRAWN);
    drop(shared_look::signed_in(&mut state, &user));
    assert_eq!(palette(), Palette::from(look.colors));
    let folder = state.domains.settings.folder.take().unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}
