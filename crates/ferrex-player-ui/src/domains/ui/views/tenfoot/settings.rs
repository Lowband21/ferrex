//! Remote viewing preferences over the existing settings and playback owners.
use super::components::measure::{self, LayoutWitness};
use crate::domains::settings::{story, subtitles};
use crate::{
    common::{
        focus::{
            FocusRect, SemanticFocusKey, SemanticFocusState, SpatialAction,
            SpatialDirection, SpatialFocusable,
        },
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    domains::{
        auth::types::AuthenticationFlow,
        console,
        player::messages::PlayerMessage,
        settings::{
            messages::SettingsMessage, sections::playback::PlaybackMessage,
            state::SettingsSection,
        },
        ui::{
            shell_ui::{
                UiShellMessage,
                tenfoot::{EditorTarget, Message, leaving},
            },
            views::components::primitives::{
                ControlRole, ControlState, ControlStyle,
            },
        },
    },
    state::State,
};
use ferrex_core::api::types::playback_defaults::SubtitleMode;
use ferrex_core::player_prelude::UserScale;
use iced::{
    Element, Length, Task,
    widget::{Id, button, column, container, scrollable, text},
};

#[derive(Debug)]
pub struct StateData {
    pub focus: SemanticFocusState,
    pub scrollable_id: Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
}
impl Default for StateData {
    fn default() -> Self {
        Self {
            focus: Default::default(),
            scrollable_id: Id::unique(),
            scroll_y: 0.0,
            viewport_height: 0.0,
        }
    }
}

struct Action {
    key: &'static str,
    label: String,
    message: DomainMessage,
}
fn shell(message: UiShellMessage) -> DomainMessage {
    DomainMessage::Ui(message.into())
}
fn edit(target: EditorTarget) -> DomainMessage {
    shell(UiShellMessage::OpenDesktopEditor(target))
}
fn preference(message: PlaybackMessage) -> DomainMessage {
    DomainMessage::Settings(SettingsMessage::Playback(message))
}

fn actions(state: &State) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut push = |key, label, message| {
        if super::NATIVE_TV
            && matches!(
                key,
                "fullscreen"
                    | "volume-down"
                    | "volume-up"
                    | "playback"
                    | "display"
                    | "security"
                    | "console"
                    | "desktop"
            )
        {
            return;
        }
        actions.push(Action {
            key,
            label,
            message,
        })
    };
    let scale = state.domains.settings.preferences.user_scale.scale_factor();
    let playback = &state.domains.settings.playback;
    push(
        "scale-smaller",
        format!("Smaller interface · {:.0}%", scale * 100.0),
        DomainMessage::Settings(SettingsMessage::SetUserScale(
            UserScale::Custom((scale - 0.1).clamp(0.5, 3.0)),
        )),
    );
    push(
        "scale-larger",
        format!("Larger interface · {:.0}%", scale * 100.0),
        DomainMessage::Settings(SettingsMessage::SetUserScale(
            UserScale::Custom((scale + 0.1).clamp(0.5, 3.0)),
        )),
    );
    for (key, choice) in [
        ("subtitles-auto", SubtitleMode::Auto),
        ("subtitles-on", SubtitleMode::On),
        ("subtitles-off", SubtitleMode::Off),
    ] {
        push(
            key,
            format!(
                "Subtitles · {}{}",
                subtitles::label(choice),
                if subtitles::mode(state) == choice {
                    " (selected)"
                } else {
                    ""
                }
            ),
            if state.domains.settings.subtitles.busy() {
                DomainMessage::NoOp
            } else {
                subtitles::message(subtitles::Message::Select(choice))
            },
        );
    }
    push(
        "subtitles-refresh",
        state
            .domains
            .settings
            .subtitles
            .status()
            .unwrap_or_else(|| "Refresh account subtitle preference".into()),
        if state.domains.settings.subtitles.busy() {
            DomainMessage::NoOp
        } else {
            subtitles::message(subtitles::Message::Refresh)
        },
    );
    if let Some(panel) = story::panel(state) {
        for (key, label, message) in panel.buttons {
            push(key, label.into(), story::message(message));
        }
    }
    push(
        "autoplay",
        if playback.auto_play_next {
            "Next episode · Starts automatically"
        } else {
            "Next episode · Waits for Play"
        }
        .into(),
        preference(PlaybackMessage::SetAutoPlayNext(!playback.auto_play_next)),
    );
    if state.domains.player.state.video_opt.is_some() {
        push(
            "volume-down",
            format!(
                "Quieter · volume {:.0}%",
                state.domains.player.state.volume * 100.0
            ),
            DomainMessage::Player(PlayerMessage::SetVolume(
                (state.domains.player.state.volume - 0.05).clamp(0.0, 1.0),
            )),
        );
        push(
            "volume-up",
            format!(
                "Louder · volume {:.0}%",
                state.domains.player.state.volume * 100.0
            ),
            DomainMessage::Player(PlayerMessage::SetVolume(
                (state.domains.player.state.volume + 0.05).clamp(0.0, 1.0),
            )),
        );
    }
    push(
        "fullscreen",
        if state.windows.native_display_fit() {
            "Fit screen"
        } else if state.is_fullscreen {
            "Leave fullscreen"
        } else {
            "Fullscreen"
        }
        .into(),
        shell(UiShellMessage::ToggleFullscreen),
    );
    push(
        "playback",
        "Playback preferences in Desktop mode".into(),
        edit(EditorTarget::Settings(SettingsSection::Playback)),
    );
    push(
        "display",
        "Display preferences in Desktop mode".into(),
        edit(EditorTarget::Settings(SettingsSection::Display)),
    );
    push(
        "security",
        "Account and security in Desktop mode".into(),
        edit(EditorTarget::Settings(SettingsSection::Security)),
    );
    if console::may_open(state) {
        push(
            "console",
            "Server console in Desktop mode".into(),
            edit(EditorTarget::Console),
        );
    }
    push(
        "server",
        "Change server".into(),
        shell(UiShellMessage::TenFoot(Message::Access(
            crate::domains::ui::views::tenfoot::access::Message::OpenServer,
        ))),
    );
    push(
        "desktop",
        "Desktop mode".into(),
        shell(UiShellMessage::ToggleInterfaceMode),
    );
    push(
        "sign-out",
        "Switch account / sign out".into(),
        shell(UiShellMessage::TenFoot(Message::ConfirmSignOut)),
    );
    push("back", "Back".into(), shell(UiShellMessage::NavigateBack));
    if let Some(window) = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
    {
        push(
            "quit",
            "Quit Ferrex".into(),
            DomainMessage::QuitRequested { window },
        );
    }
    actions
}

fn key(action: &Action) -> SemanticFocusKey {
    SemanticFocusKey::new("settings", action.key, "activate")
}
fn scene(state: &State) -> String {
    format!("account-settings:{:?}", state.domains.ui.state.view)
}
fn register(state: &mut State, actions: &[Action]) {
    let scene = scene(state);
    let scale = state.domains.ui.state.size_provider.scale;
    let targets = actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            SpatialFocusable::new(
                key(action),
                FocusRect::new(
                    0.0,
                    index as f32 * 76.0 * scale,
                    800.0 * scale,
                    64.0 * scale,
                ),
            )
        })
        .collect();
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .focus
        .register(scene, targets);
}

pub(crate) fn back_to_top(state: &mut State) {
    let actions = actions(state);
    register(state, &actions);
    let page = &mut state.domains.ui.state.tenfoot_shell.settings;
    page.scroll_y = 0.0;
    if let Some(first) = actions.first() {
        page.focus.focus(key(first));
    }
}

/// Observe a reflow/return through the existing selected semantic control.
/// No field-index estimates or separate remembered focus participate.
pub fn layout_ready(
    state: &mut State,
    key: SemanticFocusKey,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    if !witness.is_current(state)
        || super::route(state) != Some(super::Route::Settings)
        || state.domains.ui.state.tenfoot_shell.header_focus.is_some()
        || state.domains.ui.state.tenfoot_shell.confirm_sign_out
    {
        return DomainUpdateResult::task(Task::none());
    }
    let actions = actions(state);
    register(state, &actions);
    if state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .focus
        .focused()
        != Some(&key)
    {
        return DomainUpdateResult::task(Task::none());
    }
    reveal(state, key, witness)
}

fn reveal(
    state: &State,
    key: SemanticFocusKey,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    let id = state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .scrollable_id
        .clone();
    DomainUpdateResult::task(
        crate::common::input_focus::measure_reveal(
            state,
            crate::common::input_focus::reveal_id(&key),
            id,
        )
        .map(move |measurement| {
            shell(UiShellMessage::TenFoot(Message::SettingsRevealed {
                key: key.clone(),
                witness: witness.clone(),
                measurement,
            }))
        }),
    )
}

pub fn activate(
    state: &mut State,
    expected_scene: &str,
    target: &SemanticFocusKey,
    authority: Option<&ContentTaskAuthority>,
) -> DomainUpdateResult {
    if expected_scene != scene(state)
        || authority.is_none_or(|a| !a.is_current(state))
    {
        return DomainUpdateResult::task(Task::none());
    }
    let actions = actions(state);
    let Some(action) = actions.iter().find(|action| key(action) == *target)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let message = action.message.clone();
    register(state, &actions);
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .settings
        .focus
        .focus(target.clone());
    DomainUpdateResult::task(Task::done(message))
}

pub fn input(state: &mut State, action: SpatialAction) -> DomainUpdateResult {
    let actions = actions(state);
    register(state, &actions);
    if state.domains.ui.state.tenfoot_shell.confirm_sign_out {
        return crate::domains::ui::shell_ui::tenfoot::sign_out_input(
            state, action,
        );
    }
    match action {
        SpatialAction::Move(direction) => {
            let retained = &mut state.domains.ui.state.tenfoot_shell.settings;
            let before = retained.focus.focused().cloned();
            retained.focus.move_focus(direction);
            if direction == SpatialDirection::Left
                && retained.focus.focused() == before.as_ref()
            {
                return crate::domains::ui::shell_ui::tenfoot::update(
                    state,
                    Message::FocusHeader,
                );
            }
            let Some(key) = retained.focus.focused().cloned() else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(witness) = LayoutWitness::capture(state) else {
                return DomainUpdateResult::task(Task::none());
            };
            reveal(state, key, witness)
        }
        SpatialAction::Activate => {
            let focused = state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .focused()
                .cloned();
            let authority = ContentTaskAuthority::capture(state);
            let scene = scene(state);
            focused
                .map(|target| {
                    activate(state, &scene, &target, authority.as_ref())
                })
                .unwrap_or_else(|| DomainUpdateResult::task(Task::none()))
        }
        SpatialAction::Back => {
            DomainUpdateResult::task(Task::done(shell(leaving(state))))
        }
        _ => DomainUpdateResult::task(Task::none()),
    }
}

pub fn view(state: &State) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let retained = &state.domains.ui.state.tenfoot_shell.settings;
    let actions = actions(state);
    let focused = retained
        .focus
        .focused()
        .cloned()
        .or_else(|| actions.first().map(key));
    let title = "Account and viewing settings";
    let mut content =
        column![text(title).size(sizes.scale_font(38.0))].spacing(12.0 * scale);
    if let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    {
        content = content.push(
            text(format!("{} · {}", user.display_name, state.server_url))
                .size(sizes.scale_font(22.0)),
        );
    }
    if let Some(panel) = story::panel(state) {
        content = content.push(text(panel.text).size(sizes.scale_font(22.0)));
    }
    content = content.push(text("Subtitles are saved for this account. Auto enables matching subtitles only when audio in the library language is unavailable.").size(sizes.scale_font(22.0)));
    for action in actions {
        let action_key = key(&action);
        let has_focus = focused == Some(action_key.clone());
        let enabled = !matches!(&action.message, DomainMessage::NoOp);
        let control = container(
            button(text(action.label).size(sizes.scale_font(24.0)))
                .width(Length::Fill)
                .height(Length::Shrink)
                .padding([
                    12.0 * scale,
                    (20.0 * scale).min(super::content_width(state) * 0.025),
                ])
                .on_press_maybe(enabled.then(|| {
                    shell(UiShellMessage::TenFoot(Message::SettingsAction {
                        scene: scene(state),
                        key: action_key.clone(),
                        authority: ContentTaskAuthority::capture(state),
                    }))
                }))
                .style(ControlStyle::couch(sizes).button(
                    ControlRole::Secondary,
                    ControlState {
                        focused: has_focus,
                        selected: false,
                    },
                )),
        )
        .width(Length::Fill);
        // Widget operations can run on the cached view before its new highlight.
        // Identity stays present; the result reducer checks current selection.
        let control =
            control.id(crate::common::input_focus::reveal_id(&action_key));
        if action.key == "back" {
            content = content
                .push(ferrex_player_kit::credits::metadata(1.35 * scale));
        }
        content = content.push(control);
    }
    let content: Element<'_, DomainMessage> =
        scrollable(container(content).max_width(1100.0 * scale).padding([
            24.0 * scale,
            (48.0 * scale).min(super::content_width(state) * 0.035),
        ]))
        .id(retained.scrollable_id.clone())
        .on_scroll(|viewport| {
            shell(UiShellMessage::TenFoot(Message::SettingsScrolled(viewport)))
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into();
    // Keep the native scroll widget tree stable while header/modal ownership
    // changes. Only the receipt is suspended; the wrapper is never replaced.
    let receipt = focused.zip(LayoutWitness::capture(state)).filter(|_| {
        state.domains.ui.state.tenfoot_shell.header_focus.is_none()
            && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
    });
    let observed = receipt.as_ref().map_or_else(
        || format!("{}:inactive", scene(state)),
        |(key, witness)| format!("{}:{key:?}:{}", scene(state), witness.key()),
    );
    measure::observe_height(content, observed, 0.0, move |_| {
        receipt.as_ref().map(|(key, witness)| {
            shell(UiShellMessage::TenFoot(Message::SettingsLayoutReady {
                key: key.clone(),
                witness: witness.clone(),
            }))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::types::ViewState;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
    use futures::StreamExt;
    use std::sync::Arc;

    #[tokio::test]
    async fn the_next_episode_setting_shows_the_current_behavior_and_toggles_it()
     {
        use crate::domains::ui::messages::UiMessage;

        let mut state = State::new("http://127.0.0.1:9".into());
        crate::testing::connection::sign_in(&mut state);
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.view = ViewState::UserSettings;
        state.domains.settings.playback.auto_play_next = true;

        for (words, next) in [
            ("Next episode · Starts automatically", false),
            ("Next episode · Waits for Play", true),
        ] {
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(1280.0, 900.0),
                view(&state),
            );
            ui.click(words).unwrap();
            let Some(DomainMessage::Ui(UiMessage::Shell(
                UiShellMessage::TenFoot(action),
            ))) = ui.into_messages().next()
            else {
                panic!("Expected episode preference");
            };
            let result = crate::domains::ui::shell_ui::tenfoot::update(
                &mut state, action,
            );
            let mut stream =
                iced_runtime::task::into_stream(result.task).unwrap();
            let Some(iced_runtime::Action::Output(message)) =
                stream.next().await
            else {
                panic!("Expected playback setting change");
            };
            drop(crate::update::update(&mut state, message));
            assert_eq!(state.domains.settings.playback.auto_play_next, next);
        }
    }

    #[tokio::test]
    async fn d6_settings_reflow_reveals_current_control_and_refuses_old_viewport_or_focus()
     {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        state.domains.ui.state.view = ViewState::UserSettings;
        let main = iced::window::Id::unique();
        state
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, main);
        state.windows.focused = Some(main);
        crate::common::input_focus::synchronize(&mut state);
        crate::domains::ui::shell_ui::tenfoot::synchronize_controller(
            &mut state,
        );
        let controls = actions(&state);
        register(&mut state, &controls);
        let selected = key(&controls[1]);
        state
            .domains
            .ui
            .state
            .tenfoot_shell
            .settings
            .focus
            .focus(selected.clone());
        let before_resize = LayoutWitness::capture(&state).unwrap();
        state.window_size = iced::Size::new(960.0, 540.0);
        let rejected =
            layout_ready(&mut state, selected.clone(), before_resize);
        assert!(iced_runtime::task::into_stream(rejected.task).is_none());
        let current = LayoutWitness::capture(&state).unwrap();
        let revealed =
            layout_ready(&mut state, selected.clone(), current.clone());
        let mut stream = iced_runtime::task::into_stream(revealed.task)
            .expect("current reflow must measure the real selected widget");
        assert!(matches!(
            stream.next().await,
            Some(iced_runtime::Action::Widget(_))
        ));
        state
            .domains
            .ui
            .state
            .tenfoot_shell
            .settings
            .focus
            .focus(key(&controls[2]));
        let moved = layout_ready(&mut state, selected, current.clone());
        assert!(iced_runtime::task::into_stream(moved.task).is_none());
        state.domains.ui.state.tenfoot_shell.controller_epoch.0 =
            uuid::Uuid::new_v4();
        assert!(
            !current.is_current(&state),
            "a reopened scene must reject its old presentation receipt"
        );
    }

    #[tokio::test]
    async fn completion_settings_pointer_opener_is_restored_and_stale_actions_are_refused()
     {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        state.domains.ui.state.view = ViewState::UserSettings;
        drop(input(
            &mut state,
            SpatialAction::Move(SpatialDirection::Down),
        ));
        assert_eq!(
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .focused()
                .unwrap()
                .entity,
            "scale-larger"
        );
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(1920.0, 1440.0),
            view(&state),
        );
        ui.click("Switch account / sign out").unwrap();
        let messages = ui.into_messages().collect::<Vec<_>>();
        assert_eq!(messages.len(), 1);
        let DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Shell(
            UiShellMessage::TenFoot(action),
        )) = messages[0].clone()
        else {
            panic!("Expected bound settings action");
        };
        let stale = action.clone();
        let result =
            crate::domains::ui::shell_ui::tenfoot::update(&mut state, action);
        if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
            while let Some(iced_runtime::Action::Output(DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::Shell(message),
            ))) = stream.next().await
            {
                drop(crate::domains::ui::shell_ui::update_shell_ui(
                    &mut state, message,
                ));
            }
        }
        assert!(state.domains.ui.state.tenfoot_shell.confirm_sign_out);
        drop(crate::domains::ui::shell_ui::tenfoot::update(
            &mut state,
            Message::CancelSignOut,
        ));
        assert_eq!(
            state
                .domains
                .ui
                .state
                .tenfoot_shell
                .settings
                .focus
                .focused()
                .unwrap()
                .entity,
            "sign-out"
        );
        state.domains.ui.state.view = ViewState::Console;
        drop(crate::domains::ui::shell_ui::tenfoot::update(
            &mut state, stale,
        ));
        assert!(!state.domains.ui.state.tenfoot_shell.confirm_sign_out);
    }
    #[tokio::test]
    async fn subtitle_preferences_tenfoot_uses_account_choice_and_semantic_actions()
     {
        let api = TestApiService::new("http://127.0.0.1:9");
        let mut user = api.fetch_current_user().await.unwrap();
        user.preferences.subtitle_preferences.mode = Some(SubtitleMode::Off);
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        state.domains.ui.state.view = ViewState::UserSettings;
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(1280.0, 900.0),
            view(&state),
        );
        if let Ok(directory) = std::env::var("FERREX_SETTINGS_CAPTURE") {
            ui.snapshot(&iced::Theme::Dark)
                .unwrap()
                .matches_image(
                    std::path::Path::new(&directory)
                        .join("tenfoot-subtitle-preferences"),
                )
                .unwrap();
        }
        ui.click("Subtitles · Off (selected)").unwrap();
        assert!(ui.into_messages().any(|message| matches!(
            message,
            DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Shell(
                UiShellMessage::TenFoot(Message::SettingsAction { .. })
            ))
        )));
        let authority = ContentTaskAuthority::capture(&state);
        let target =
            SemanticFocusKey::new("settings", "subtitles-auto", "activate");
        let expected_scene = scene(&state);
        let result =
            activate(&mut state, &expected_scene, &target, authority.as_ref());
        let mut stream = iced_runtime::task::into_stream(result.task).unwrap();
        assert!(matches!(stream.next().await, Some(iced_runtime::Action::Output(DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Settings(crate::domains::ui::settings_ui::SettingsUiMessage::SubtitlePreference(subtitles::Message::Select(SubtitleMode::Auto))))))));
    }
}
