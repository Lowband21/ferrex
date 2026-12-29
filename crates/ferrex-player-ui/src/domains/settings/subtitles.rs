//! Account-scoped subtitle preferences shared by desktop and ten-foot settings.
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        auth::types::AuthenticationFlow, ui::settings_ui::SettingsUiMessage,
    },
    state::State,
};
use ferrex_core::api::{
    routes::v1::users::CURRENT_PREFERENCES,
    types::playback_defaults::SubtitleMode,
};
use ferrex_player_api::admin::AdminSession;
use iced::Task;
use reqwest::Method;
use serde::Deserialize;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct StateData {
    pending: Option<Pending>,
    pub error: Option<String>,
}
#[derive(Debug)]
struct Pending {
    request: Uuid,
    account: Uuid,
    server: String,
    epoch: u64,
    session: AdminSession,
    choice: Option<SubtitleMode>,
    /// Nobody asked for it, so nobody hears about it if it fails.
    quiet: bool,
}
#[derive(Debug, Clone)]
pub enum Message {
    Select(SubtitleMode),
    Refresh,
    /// Reads the choice when its page opens. It may come from another device.
    Look,
    Completed {
        request: Uuid,
        outcome: Outcome,
    },
}
#[derive(Debug, Clone)]
pub struct Outcome {
    mode: Option<SubtitleMode>,
    error: Option<String>,
}
#[derive(Deserialize)]
struct Preferences {
    // Older servers do not support the account preference. Never claim a save.
    subtitle_mode: Option<SubtitleMode>,
}
impl StateData {
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    /// The choice that the server is asked to keep.
    pub fn saving(&self) -> Option<SubtitleMode> {
        self.pending.as_ref()?.choice
    }
    pub fn status(&self) -> Option<String> {
        self.pending.as_ref().map(|p| match p.choice {
            Some(mode) => format!("Saving {}…", label(mode)),
            None => "Refreshing subtitle preference…".into(),
        })
    }
}
pub fn label(mode: SubtitleMode) -> &'static str {
    match mode {
        SubtitleMode::Auto => "Auto",
        SubtitleMode::On => "On",
        SubtitleMode::Off => "Off",
    }
}
pub fn mode(state: &State) -> SubtitleMode {
    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => {
            user.preferences.subtitle_preferences.effective_mode()
        }
        _ => SubtitleMode::Auto,
    }
}
pub fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(SettingsUiMessage::SubtitlePreference(message).into())
}
pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    if let Message::Completed { request, outcome } = message {
        return complete(state, request, outcome);
    }
    let choice = match message {
        Message::Select(mode) => Some(mode),
        _ => None,
    };
    let quiet = matches!(message, Message::Look);
    let known = &state.domains.settings.subtitles;
    // A choice does not wait until the one before it was read.
    if known.busy() && (known.saving().is_some() || choice.is_none()) {
        return DomainUpdateResult::task(Task::none());
    }
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let account = user.id;
    let session = match state.companion_api.admin_session() {
        Ok(session) => session,
        Err(_) if quiet => return DomainUpdateResult::task(Task::none()),
        Err(_) => {
            state.domains.settings.subtitles.error =
                Some("Sign in again to save your subtitle preference.".into());
            return DomainUpdateResult::task(Task::none());
        }
    };
    let request = Uuid::new_v4();
    state.domains.settings.subtitles.error = None;
    state.domains.settings.subtitles.pending = Some(Pending {
        request,
        account,
        server: state.server_url.clone(),
        epoch: state.connection.epoch(),
        session: session.clone(),
        choice,
        quiet,
    });
    DomainUpdateResult::task(Task::perform(
        execute(session, choice),
        move |outcome| self::message(Message::Completed { request, outcome }),
    ))
}
fn complete(
    state: &mut State,
    request: Uuid,
    outcome: Outcome,
) -> DomainUpdateResult {
    let current = state.domains.settings.subtitles.pending.as_ref().is_some_and(|p| {
        p.request == request && p.server == state.server_url && p.epoch == state.connection.epoch()
            && p.session.is_current_for(&state.companion_api)
            && matches!(&state.domains.auth.state.auth_flow, AuthenticationFlow::Authenticated { user, .. } if user.id == p.account)
    });
    if !current {
        if state
            .domains
            .settings
            .subtitles
            .pending
            .as_ref()
            .is_some_and(|p| p.request == request)
        {
            state.domains.settings.subtitles.pending = None;
        }
        return DomainUpdateResult::task(Task::none());
    }
    let subtitles = &mut state.domains.settings.subtitles;
    let quiet = subtitles.pending.take().is_some_and(|asked| asked.quiet);
    subtitles.error = outcome.error.filter(|_| !quiet);
    if let Some(mode) = outcome.mode {
        if let AuthenticationFlow::Authenticated { user, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            user.preferences.subtitle_preferences.mode = Some(mode);
        }
        // Keep the validated login snapshot in sync for a later reconnect.
        if let Some((user, _, _)) = &mut state.connection.identity {
            user.preferences.subtitle_preferences.mode = Some(mode);
        }
    }
    DomainUpdateResult::task(Task::none())
}
async fn read(session: &AdminSession) -> Result<SubtitleMode, String> {
    let response: Preferences = session
        .request(Method::GET, CURRENT_PREFERENCES, None)
        .await
        .map_err(|e| e.to_string())?;
    verified(response)
}
fn verified(response: Preferences) -> Result<SubtitleMode, String> {
    response.subtitle_mode.ok_or_else(|| {
        "This server does not support account subtitle preferences yet.".into()
    })
}
async fn execute(
    session: AdminSession,
    choice: Option<SubtitleMode>,
) -> Outcome {
    let Some(choice) = choice else {
        return match read(&session).await {
            Ok(mode) => Outcome {
                mode: Some(mode),
                error: None,
            },
            Err(error) => Outcome {
                mode: None,
                error: Some(error),
            },
        };
    };
    let result = session
        .request::<Preferences>(
            Method::PUT,
            CURRENT_PREFERENCES,
            Some(serde_json::json!({"subtitle_mode": choice})),
        )
        .await
        .map_err(|e| e.to_string())
        .and_then(verified);
    match result {
        Ok(mode) => Outcome {
            mode: Some(mode),
            error: None,
        },
        Err(error) => {
            // A lost response can follow a committed write. Read back once,
            // never replay the mutation against a potentially different login.
            let saved = read(&session).await.ok();
            Outcome {
                mode: saved,
                error: (saved != Some(choice)).then(|| format!("Subtitle preference was not confirmed. {error} Refresh or choose again to retry.")),
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ferrex_player_api::{
        ApiClient, services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_auth::types::AuthenticationMode;
    use std::io::{Read, Write};

    async fn token(client: &ApiClient) {
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "fixture".into(),
                refresh_token: "fixture".into(),
                expires_in: 3600,
                session_id: None,
                device_session_id: None,
                user_id: None,
                scope: Default::default(),
            }))
            .await;
    }
    async fn state() -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        let user = TestApiService::new(&state.server_url)
            .fetch_current_user()
            .await
            .unwrap();
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        token(&state.companion_api).await;
        state
    }
    fn begin(state: &mut State) -> Uuid {
        drop(update(state, Message::Select(SubtitleMode::Off)));
        state
            .domains
            .settings
            .subtitles
            .pending
            .as_ref()
            .unwrap()
            .request
    }
    fn saved() -> Outcome {
        Outcome {
            mode: Some(SubtitleMode::Off),
            error: None,
        }
    }

    #[tokio::test]
    async fn subtitle_preferences_ignore_retired_requests_accounts_servers_and_logins()
     {
        let mut state = state().await;
        let request = begin(&mut state);
        drop(complete(&mut state, Uuid::new_v4(), saved()));
        assert!(state.domains.settings.subtitles.busy());
        assert_eq!(mode(&state), SubtitleMode::Auto);
        state.server_url = "http://different:9".into();
        drop(complete(&mut state, request, saved()));
        assert_eq!(mode(&state), SubtitleMode::Auto);
        assert!(!state.domains.settings.subtitles.busy());
        let request = begin(&mut state);
        if let AuthenticationFlow::Authenticated { user, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            user.id = Uuid::new_v4();
        }
        drop(complete(&mut state, request, saved()));
        assert_eq!(mode(&state), SubtitleMode::Auto);
        let request = begin(&mut state);
        state.companion_api.set_token(None).await;
        drop(complete(&mut state, request, saved()));
        assert_eq!(mode(&state), SubtitleMode::Auto);
        token(&state.companion_api).await;
        let request = begin(&mut state);
        drop(complete(&mut state, request, saved()));
        assert_eq!(mode(&state), SubtitleMode::Off);
    }

    #[tokio::test]
    async fn subtitle_preferences_failed_save_preserves_confirmed_account_choice()
     {
        let mut state = state().await;
        let request = begin(&mut state);
        drop(complete(
            &mut state,
            request,
            Outcome {
                mode: None,
                error: Some("Try again".into()),
            },
        ));
        assert_eq!(mode(&state), SubtitleMode::Auto);
        assert_eq!(
            state.domains.settings.subtitles.error.as_deref(),
            Some("Try again")
        );
        assert!(!state.domains.settings.subtitles.busy());
    }

    #[tokio::test]
    async fn the_page_reads_the_choice_and_holds_nobody_up_with_it() {
        use crate::domains::{
            settings::SettingsSection, ui::settings_ui::update_settings_ui,
        };
        let mut state = state().await;
        let request = |state: &State| {
            let pending = &state.domains.settings.subtitles.pending;
            pending.as_ref().map(|asked| asked.request)
        };
        let open =
            SettingsUiMessage::NavigateToSection(SettingsSection::Playback);
        drop(update_settings_ui(&mut state, open));
        let read = request(&state).expect("the page reads the choice");
        let chosen = begin(&mut state);
        assert_ne!(chosen, read);
        let known = Outcome {
            mode: Some(SubtitleMode::On),
            error: None,
        };
        drop(complete(&mut state, read, known.clone()));
        assert_eq!(mode(&state), SubtitleMode::Auto);
        drop(complete(&mut state, chosen, saved()));
        assert_eq!(mode(&state), SubtitleMode::Off);

        // Somebody chose something else on another device.
        drop(update(&mut state, Message::Look));
        let read = request(&state).unwrap();
        drop(complete(&mut state, read, known));
        assert_eq!(mode(&state), SubtitleMode::On);

        // What was known stays if the server does not answer.
        drop(update(&mut state, Message::Look));
        let read = request(&state).unwrap();
        let failed = Outcome {
            mode: None,
            error: Some("Offline".into()),
        };
        drop(complete(&mut state, read, failed));
        assert_eq!(mode(&state), SubtitleMode::On);
        assert!(state.domains.settings.subtitles.error.is_none());
    }

    pub async fn server(
        responses: Vec<(u16, serde_json::Value)>,
    ) -> (AdminSession, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ));
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, response) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 8192];
                loop {
                    let count = socket.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(boundary) =
                        request.windows(4).position(|p| p == b"\r\n\r\n")
                    {
                        let header =
                            String::from_utf8_lossy(&request[..boundary]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if request.len() >= boundary + 4 + length {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8(request).unwrap());
                let body = response.to_string();
                write!(socket, "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        token(&client).await;
        (client.admin_session().unwrap(), thread)
    }

    #[tokio::test]
    async fn subtitle_preferences_save_only_mode_and_reconcile_uncertain_delivery()
     {
        let (session, server) = server(vec![
            (503, serde_json::json!({"error": "Response interrupted"})),
            (200, serde_json::json!({"status":"success", "data": {"auto_login_enabled":true,"subtitle_mode":"off"}})),
        ]).await;
        let result = execute(session, Some(SubtitleMode::Off)).await;
        assert_eq!(result.mode, Some(SubtitleMode::Off));
        assert!(result.error.is_none());
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0]
                .starts_with("PUT /api/v1/users/me/preferences HTTP/1.1")
        );
        let body = requests[0].split("\r\n\r\n").nth(1).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            serde_json::json!({"subtitle_mode":"off"})
        );
        assert!(
            requests[1]
                .starts_with("GET /api/v1/users/me/preferences HTTP/1.1")
        );
        assert!(
            verified(Preferences {
                subtitle_mode: None
            })
            .is_err()
        );
    }
    #[tokio::test]
    async fn subtitle_preferences_desktop_controls_route_account_mode_and_disable_during_save()
     {
        let mut state = state().await;
        state.domains.settings.current_section =
            crate::domains::settings::SettingsSection::Playback;
        state.window_size = iced::Size::new(600.0, 900.0);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            state.window_size,
            crate::domains::ui::views::settings::view(&state),
        );
        if let Ok(directory) = std::env::var("FERREX_SETTINGS_CAPTURE") {
            ui.snapshot(&iced::Theme::Dark)
                .unwrap()
                .matches_image(
                    std::path::Path::new(&directory)
                        .join("subtitle-preferences"),
                )
                .unwrap();
        }
        ui.click("Off").unwrap();
        let messages = ui.into_messages().collect::<Vec<_>>();
        assert!(matches!(
            &messages[..],
            [crate::domains::ui::messages::UiMessage::Settings(
                SettingsUiMessage::SubtitlePreference(Message::Select(
                    SubtitleMode::Off
                ))
            )]
        ));
        let request = begin(&mut state);
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            state.window_size,
            crate::domains::ui::views::settings::view(&state),
        );
        if let Ok(directory) = std::env::var("FERREX_SETTINGS_CAPTURE") {
            ui.snapshot(&iced::Theme::Dark)
                .unwrap()
                .matches_image(
                    std::path::Path::new(&directory)
                        .join("subtitle-preferences-saving"),
                )
                .unwrap();
        }
        ui.click("On").unwrap();
        assert_eq!(ui.into_messages().count(), 0);
        drop(update(&mut state, Message::Select(SubtitleMode::On)));
        assert_eq!(
            state
                .domains
                .settings
                .subtitles
                .pending
                .as_ref()
                .unwrap()
                .request,
            request
        );
    }
}
