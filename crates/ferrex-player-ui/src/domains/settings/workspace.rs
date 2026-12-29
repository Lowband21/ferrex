//! What the settings read from the server and change there: the name and the
//! password of the account, its devices, and where it is signed in.

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        auth::messages::AuthMessage, settings::SettingsSection,
        ui::settings_ui::SettingsUiMessage,
    },
    infra::services::auth::AuthService,
    state::State,
};
use ferrex_core::{
    api::routes::v1::{auth::device, users},
    domain::users::user::UserUpdateRequest,
};
use ferrex_player_api::admin::{AdminError, AdminSession};
use iced::{
    Task,
    widget::{Id, operation, scrollable::AbsoluteOffset},
};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use uuid::Uuid;

/// Where the account is signed in.
const SIGN_INS: &str = "/api/v1/users/sessions";

/// The pages. Devices and sign-ins are two tabs of one section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Profile,
    Devices,
    Sessions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceChange {
    Revoke,
    ForgetTrust,
    Remove,
}

/// What only happens after a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    RevokeSession(Uuid),
    ChangeDevice(Uuid, DeviceChange),
}

/// What is sent to the server.
enum Change {
    Name(String),
    Password { current: String, new: String },
    End(Action),
}

#[derive(Clone)]
pub enum Message {
    Open(Route),
    Refresh,
    /// Shows the details of a device, or closes them.
    Choose(Option<Uuid>),
    Name(String),
    /// Saves the name, which needs no second thought.
    SaveName,
    /// Gives the saved name back.
    Discard,
    CurrentPassword(String),
    Password(String),
    ConfirmPassword(String),
    ChangePassword,
    Ask(Action),
    Cancel,
    Execute,
    Loaded(u64, Result<Loaded, String>),
    Finished(u64, Result<Outcome, String>),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountWorkspaceMessage(<redacted>)")
    }
}

/// A page as the server knows it: the account, or a list.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub data: Value,
    /// The devices that sign in without a password.
    pub trusted: Vec<Value>,
    /// The device that this app runs on.
    pub current_device_session_id: Option<Uuid>,
}

impl Loaded {
    pub fn device(&self, id: Uuid) -> Option<&Value> {
        let rows = self.data.as_array()?;
        rows.iter().find(|row| number(row, "id") == Some(id))
    }

    pub fn device_is_current(&self, id: Uuid) -> bool {
        self.current_device_session_id == Some(id)
    }

    pub fn device_is_remembered(&self, id: Uuid) -> bool {
        let numbers = self.trusted.iter().map(|row| number(row, "device_id"));
        numbers.flatten().any(|trusted| trusted == id)
    }
}

fn number(row: &Value, key: &str) -> Option<Uuid> {
    row[key].as_str()?.parse().ok()
}

/// What came of a change.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// The page as it is now, and whether that is what was wanted.
    Read {
        loaded: Loaded,
        done: bool,
        words: String,
    },
    /// It ended this sign-in.
    Ended(Option<String>),
    /// Nobody knows whether it ended this sign-in.
    Unclear(String),
}

#[derive(Default)]
pub struct Workspace {
    pub route: Route,
    /// The name as somebody writes it, until it is saved.
    pub name: Option<String>,
    pub loaded: Loaded,
    pub identity: Option<Uuid>,
    pub session: Option<AdminSession>,
    pub generation: u64,
    pub busy: bool,
    /// It is only busy with reading a page, which nobody has to wait for.
    reading: bool,
    pub(crate) read_failed: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub confirm: Option<Action>,
    /// The device whose details are shown.
    pub chosen: Option<Uuid>,
    pub password: String,
    pub current_password: String,
    pub confirm_password: String,
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountWorkspace")
            .field("route", &self.route)
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

impl Workspace {
    /// Something is being changed, so its page stays open until the answer
    /// is there.
    pub fn is_changing(&self) -> bool {
        self.busy && !self.reading
    }

    pub fn clear_secrets(&mut self) {
        self.password.clear();
        self.current_password.clear();
        self.confirm_password.clear();
    }

    /// The sign-in that asks. Without one there is nobody to ask for.
    fn signed_in(&mut self) -> Option<AdminSession> {
        if self.session.is_none() {
            self.error = Some("Sign in again with your password.".into());
        }
        self.session.clone()
    }

    /// The number of the next question. An answer to an earlier one is late.
    fn ask(&mut self) -> u64 {
        self.busy = true;
        self.read_failed = false;
        self.generation = next_request();
        self.generation
    }

    fn show(&mut self, loaded: Loaded) {
        self.loaded = loaded;
        self.drop_untouched_name();
    }

    /// A name that nobody changed here gives way to the one that the server
    /// has now, which may come from another device.
    fn drop_untouched_name(&mut self) {
        let saved = self.loaded.data["display_name"].as_str();
        if saved.is_some() && self.name.as_deref().map(str::trim) == saved {
            self.name = None;
        }
    }

    /// Whether the change makes sense for the device as it is listed.
    fn allows(&self, action: Action) -> bool {
        let Action::ChangeDevice(id, change) = action else {
            return true;
        };
        let Some(device) = self.loaded.device(id) else {
            return false;
        };
        match change {
            DeviceChange::Remove => true,
            _ if device["status"] == "revoked" => false,
            DeviceChange::Revoke => true,
            DeviceChange::ForgetTrust => self.loaded.device_is_remembered(id),
        }
    }

    /// Says what came of a change. One that ended this sign-in leads to the
    /// next.
    fn finish(&mut self, outcome: Outcome) -> Task<DomainMessage> {
        let session = self.session.clone();
        let next = match outcome {
            Outcome::Read {
                loaded,
                done,
                words,
            } => {
                self.show(loaded);
                // A notice has a check mark.
                let said = if done {
                    &mut self.notice
                } else {
                    &mut self.error
                };
                *said = Some(words);
                None
            }
            Outcome::Ended(words) => session.map(|session| {
                AuthMessage::RetireRevokedSession(session, words)
            }),
            Outcome::Unclear(words) => session.map(|session| {
                AuthMessage::EndUnconfirmedSession(session, Some(words))
            }),
        };
        next.map_or_else(Task::none, |next| {
            Task::done(DomainMessage::Auth(next))
        })
    }
}

/// These go on when another account takes over, so that an answer for the
/// one before does not reach it.
fn next_request() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(SettingsUiMessage::Workspace(message).into())
}

pub fn field_id(key: &str) -> Id {
    Id::from(format!("settings.workspace.{key}"))
}

/// What the open page scrolls with. Each has its own, so that none begins
/// where another was left.
pub fn scroll_id(state: &State) -> Id {
    let settings = &state.domains.settings;
    let section = settings.current_section;
    Id::from(match section {
        SettingsSection::Devices => {
            format!("settings-{section:?}-{:?}", settings.workspace.route)
        }
        _ => format!("settings-{section:?}"),
    })
}

fn scroll_to_top(state: &State) -> Task<DomainMessage> {
    operation::scroll_to(scroll_id(state), AbsoluteOffset { x: 0.0, y: 0.0 })
}

/// Starts anew for another account or sign-in, so that nothing of the one
/// before is shown or sent.
fn bind_account(state: &mut State) {
    let rights = state.domains.auth.state.user_permissions.as_ref();
    let account = rights.map(|rights| rights.user_id);
    let w = &mut state.domains.settings.workspace;
    let session = w.session.as_ref();
    let ended = session.is_some_and(|session| !session.is_current());
    if ended || w.identity != account {
        *w = Workspace {
            identity: account,
            generation: next_request(),
            ..Default::default()
        };
    }
    if w.session.is_none() {
        w.session = state.companion_api.admin_session().ok();
    }
}

/// A section opens that has no page here. What was said about another one
/// does not belong to it, and nobody waits for a page that is on its way.
pub fn leave(state: &mut State) -> Task<DomainMessage> {
    bind_account(state);
    let w = &mut state.domains.settings.workspace;
    w.error = None;
    w.notice = None;
    if w.reading {
        w.generation = next_request();
        w.busy = false;
        w.reading = false;
    }
    scroll_to_top(state)
}

pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    bind_account(state);
    let w = &mut state.domains.settings.workspace;
    let task = match message {
        Message::Loaded(asked, page) if asked == w.generation => {
            w.busy = false;
            w.reading = false;
            w.read_failed = page.is_err();
            match page {
                Ok(loaded) => w.show(loaded),
                Err(error) => w.error = Some(error),
            }
            Task::none()
        }
        Message::Finished(asked, outcome) if asked == w.generation => {
            w.busy = false;
            match outcome {
                Ok(outcome) => {
                    if let Outcome::Read {
                        done: true, words, ..
                    } = &outcome
                    {
                        state.domains.ui.state.toast_manager.success(words);
                    }
                    w.finish(outcome)
                }
                Err(error) => {
                    w.error = Some(error);
                    Task::none()
                }
            }
        }
        Message::Loaded(..) | Message::Finished(..) => Task::none(),
        // The answer to a change comes first. Nobody waits for a page that
        // is only read again.
        _ if w.is_changing() => Task::none(),
        Message::Open(route) => {
            w.drop_untouched_name();
            if w.route != route {
                // Rows of one page would look like rows of the other.
                w.loaded = Loaded::default();
                w.route = route;
            }
            w.clear_secrets();
            w.confirm = None;
            w.error = None;
            w.notice = None;
            w.chosen = None;
            Task::batch([load(state), scroll_to_top(state)])
        }
        Message::Refresh => {
            w.drop_untouched_name();
            w.confirm = None;
            w.error = None;
            load(state)
        }
        Message::Choose(device) => {
            w.chosen = device;
            w.notice = None;
            Task::none()
        }
        Message::Name(name) => {
            w.name = Some(name);
            w.notice = None;
            Task::none()
        }
        Message::SaveName => {
            let name = w.name.as_deref().unwrap_or_default().trim();
            // The field says itself that it needs one.
            if name.is_empty() || w.route != Route::Profile {
                Task::none()
            } else {
                let name = name.to_owned();
                send(state, Change::Name(name))
            }
        }
        Message::Discard => {
            w.name = None;
            w.error = None;
            Task::none()
        }
        Message::CurrentPassword(password) => {
            w.current_password = password;
            Task::none()
        }
        Message::Password(password) => {
            w.password = password;
            Task::none()
        }
        Message::ConfirmPassword(password) => {
            w.confirm_password = password;
            Task::none()
        }
        Message::ChangePassword => {
            if w.current_password.is_empty() || w.password.is_empty() {
                let words = "Enter your password now and the new one.";
                w.error = Some(words.into());
                Task::none()
            } else if w.password != w.confirm_password {
                w.error = Some("Passwords do not match.".into());
                Task::none()
            } else {
                let current = std::mem::take(&mut w.current_password);
                let new = std::mem::take(&mut w.password);
                w.confirm_password.clear();
                send(state, Change::Password { current, new })
            }
        }
        Message::Ask(action) => {
            if w.allows(action) {
                w.error = None;
                w.confirm = Some(action);
            }
            Task::none()
        }
        Message::Cancel => {
            w.confirm = None;
            Task::none()
        }
        Message::Execute => match w.confirm.take() {
            Some(action) => send(state, Change::End(action)),
            None => Task::none(),
        },
    };
    DomainUpdateResult::task(task)
}

fn load(state: &mut State) -> Task<DomainMessage> {
    let w = &mut state.domains.settings.workspace;
    let Some(session) = w.signed_in() else {
        return Task::none();
    };
    let asked = w.ask();
    w.reading = true;
    let route = w.route;
    let auth = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move {
            let own = match route {
                Route::Devices => this_device(auth).await?,
                _ => None,
            };
            read(&session, route, own).await.map_err(|e| e.message)
        },
        move |page| self::message(Message::Loaded(asked, page)),
    )
}

fn send(state: &mut State, change: Change) -> Task<DomainMessage> {
    let w = &mut state.domains.settings.workspace;
    let Some(session) = w.signed_in() else {
        return Task::none();
    };
    let asked = w.ask();
    w.reading = false;
    w.read_failed = false;
    w.error = None;
    w.notice = None;
    let auth = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move {
            let own = match change {
                Change::End(Action::ChangeDevice(..)) => {
                    this_device(auth).await?
                }
                _ => None,
            };
            carry_out(&session, change, own).await
        },
        move |outcome| self::message(Message::Finished(asked, outcome)),
    )
}

async fn this_device(
    auth: Arc<dyn AuthService>,
) -> Result<Option<Uuid>, String> {
    auth.current_device_session_id().await.map_err(|_| {
        "Could not tell which device this is. Refresh before you try again."
            .into()
    })
}

async fn read(
    session: &AdminSession,
    route: Route,
    own: Option<Uuid>,
) -> Result<Loaded, AdminError> {
    Ok(match route {
        Route::Profile => Loaded {
            data: session.request(Method::GET, users::CURRENT, None).await?,
            ..Default::default()
        },
        Route::Sessions => Loaded {
            data: Value::Array(list(session, SIGN_INS, "id").await?),
            ..Default::default()
        },
        Route::Devices => Loaded {
            data: Value::Array(list(session, device::LIST, "id").await?),
            trusted: list(session, device::LIST_TRUSTED, "device_id").await?,
            current_device_session_id: own,
        },
    })
}

/// Rows that are known by the number under `key`. A row without one could
/// look like something that is gone.
async fn list(
    session: &AdminSession,
    path: &str,
    key: &str,
) -> Result<Vec<Value>, AdminError> {
    let rows: Vec<Value> = session.request(Method::GET, path, None).await?;
    if rows.iter().all(|row| number(row, key).is_some()) {
        return Ok(rows);
    }
    Err(AdminError {
        status: None,
        message: "The server returned an incomplete list.".into(),
        uncertain: false,
    })
}

async fn carry_out(
    session: &AdminSession,
    change: Change,
    own: Option<Uuid>,
) -> Result<Outcome, String> {
    match change {
        Change::Name(name) => rename(session, name).await,
        Change::Password { current, new } => {
            change_password(session, current, new).await
        }
        Change::End(Action::RevokeSession(id)) => sign_out(session, id).await,
        Change::End(Action::ChangeDevice(id, change)) => {
            change_device(session, id, change, own).await
        }
    }
}

async fn change_account(
    session: &AdminSession,
    change: UserUpdateRequest,
) -> Result<Value, AdminError> {
    let change = Some(json!(change));
    session.request(Method::PUT, users::CURRENT, change).await
}

async fn rename(
    session: &AdminSession,
    name: String,
) -> Result<Outcome, String> {
    let change = UserUpdateRequest {
        display_name: Some(name.clone()),
        current_password: None,
        new_password: None,
    };
    let sent = change_account(session, change).await;
    let loaded = read(session, Route::Profile, None).await;
    let loaded = loaded.map_err(unread)?;
    let done = loaded.data["display_name"] == name;
    Ok(judged(loaded, done, "Saved.", sent))
}

async fn change_password(
    session: &AdminSession,
    current: String,
    new: String,
) -> Result<Outcome, String> {
    let change = UserUpdateRequest {
        display_name: None,
        current_password: Some(current),
        new_password: Some(new),
    };
    let Err(error) = change_account(session, change).await else {
        // It ends every sign-in of the account, this one too.
        return Ok(Outcome::Ended(None));
    };
    if error.uncertain {
        return Ok(Outcome::Unclear(
            "The server did not answer, so your password may or may not have \
             changed. Try the new one first, then the old one."
                .into(),
        ));
    }
    // A wrong password is refused like somebody who is not signed in.
    let refused = |error: &AdminError| error.status == Some(401);
    if refused(&error)
        && let Err(error) = read(session, Route::Profile, None).await
        && refused(&error)
    {
        return Ok(Outcome::Ended(Some(
            "This sign-in had ended, so your password was not changed.".into(),
        )));
    }
    Err(format!("{} Enter the passwords again.", error.message))
}

async fn sign_out(session: &AdminSession, id: Uuid) -> Result<Outcome, String> {
    let path = format!("{SIGN_INS}/{id}");
    let sent = session.request(Method::DELETE, &path, None).await;
    match read(session, Route::Sessions, None).await {
        // It was the one in use.
        Err(error) if error.status == Some(401) => Ok(Outcome::Ended(Some(
            "This session has ended. Sign in with your password to \
                 continue."
                .into(),
        ))),
        Err(error) => Err(unread(error)),
        Ok(loaded) => {
            let done = loaded.device(id).is_none();
            Ok(judged(loaded, done, "Signed out.", sent))
        }
    }
}

async fn change_device(
    session: &AdminSession,
    id: Uuid,
    change: DeviceChange,
    own: Option<Uuid>,
) -> Result<Outcome, String> {
    let (path, words) = match change {
        DeviceChange::Revoke => (device::REVOKE, "Signed out."),
        DeviceChange::ForgetTrust => (
            device::REVOKE_TRUST,
            "Forgotten. It asks for your password next time.",
        ),
        DeviceChange::Remove => (
            device::REMOVE,
            "Device removed. Its name is available again.",
        ),
    };
    let which = Some(json!({"device_id": id}));
    let sent = session.request(Method::POST, path, which).await;
    if sent.is_ok() && own == Some(id) {
        // This sign-in ended with it. To read the list with it would fail,
        // and make what has worked look like a failure.
        return Ok(Outcome::Ended(None));
    }
    let loaded = read(session, Route::Devices, own).await;
    let loaded = loaded.map_err(unread)?;
    let device = loaded.device(id);
    let remembered = loaded.device_is_remembered(id);
    let done = match change {
        DeviceChange::Revoke => {
            device.is_none_or(|device| device["status"] == "revoked")
        }
        DeviceChange::ForgetTrust => !remembered,
        DeviceChange::Remove => device.is_none() && !remembered,
    };
    Ok(judged(loaded, done, words, sent))
}

/// Only the page that is read afterwards says whether something was done. An
/// answer can get lost, and a server can agree without doing it.
fn judged(
    loaded: Loaded,
    done: bool,
    words: &str,
    sent: Result<Value, AdminError>,
) -> Outcome {
    let words = match sent {
        _ if done => words.into(),
        Ok(_) => "The server still shows the old state. Refresh before you \
                  try again."
            .into(),
        Err(error) => error.message,
    };
    Outcome::Read {
        loaded,
        done,
        words,
    }
}

fn unread(error: AdminError) -> String {
    format!(
        "It may have been done, but the page could not be read again: {} \
         Refresh before you try again.",
        error.message
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    async fn fixture(
        responses: Vec<(u16, Value)>,
    ) -> (AdminSession, std::thread::JoinHandle<Vec<String>>) {
        let whole = |(status, body)| (status, body, false);
        fixture_responses(responses.into_iter().map(whole).collect()).await
    }

    /// Answers one request after the other and tells which ones came. The
    /// last part of an answer says that it breaks off.
    async fn fixture_responses(
        responses: Vec<(u16, Value, bool)>,
    ) -> (AdminSession, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = ferrex_player_api::ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ));
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body, truncate) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = [0u8; 8192];
                let n = socket.read(&mut bytes).unwrap();
                requests.push(
                    String::from_utf8_lossy(&bytes[..n])
                        .lines()
                        .next()
                        .unwrap()
                        .to_owned(),
                );
                let body = body.to_string();
                write!(socket, "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len() + usize::from(truncate)).unwrap();
            }
            requests
        });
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
        (client.admin_session().unwrap(), thread)
    }

    fn password() -> Change {
        Change::Password {
            current: "old-secret".into(),
            new: "new-secret".into(),
        }
    }

    fn done() -> Value {
        json!({"status": "success", "data": null})
    }

    fn answer(data: Value) -> Value {
        json!({"status": "success", "data": data})
    }

    #[tokio::test]
    async fn a_change_that_did_not_work_is_not_shown_as_done() {
        let mut state = State::new("http://127.0.0.1:9".into());
        for done in [false, true] {
            let outcome = Outcome::Read {
                loaded: Loaded::default(),
                done,
                words: "What came of it.".into(),
            };
            let asked = state.domains.settings.workspace.generation;
            let finished = Message::Finished(asked, Ok(outcome));
            drop(update(&mut state, finished));
            let w = &state.domains.settings.workspace;
            assert_eq!(w.notice.is_some(), done);
            assert_eq!(w.error.is_some(), !done);
            // Another section says nothing about this one.
            drop(leave(&mut state));
            let w = &state.domains.settings.workspace;
            assert!(w.notice.is_none() && w.error.is_none());
        }
    }

    /// Opens the page of the profile, and lets the server answer.
    fn the_name_is(state: &mut State, name: &str) {
        drop(update(state, Message::Open(Route::Profile)));
        let asked = state.domains.settings.workspace.generation;
        let loaded = Loaded {
            data: json!({"username": "ada", "display_name": name}),
            ..Default::default()
        };
        drop(update(state, Message::Loaded(asked, Ok(loaded))));
    }

    fn typed_name(state: &State) -> Option<&str> {
        state.domains.settings.workspace.name.as_deref()
    }

    #[tokio::test]
    async fn a_page_that_is_read_again_can_be_used_meanwhile() {
        let (session, _) = fixture(vec![]).await;
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.settings.workspace.session = Some(session);
        the_name_is(&mut state, "Ada");
        drop(update(&mut state, Message::Open(Route::Profile)));
        let late = state.domains.settings.workspace.generation;
        assert!(state.domains.settings.workspace.busy);
        drop(update(&mut state, Message::Name("Ada L.".into())));
        assert_eq!(typed_name(&state), Some("Ada L."));

        // A change has to have its answer, and brings the page with it.
        drop(update(&mut state, Message::SaveName));
        assert!(state.domains.settings.workspace.is_changing());
        assert_ne!(state.domains.settings.workspace.generation, late);
        drop(update(&mut state, Message::Name("Nobody".into())));
        assert_eq!(typed_name(&state), Some("Ada L."));
    }

    #[tokio::test]
    async fn a_name_that_nobody_changed_here_follows_the_server() {
        let mut state = State::new("http://127.0.0.1:9".into());
        the_name_is(&mut state, "Ada");
        drop(update(&mut state, Message::Name("Ada ".into())));
        the_name_is(&mut state, "Grace");
        assert_eq!(typed_name(&state), None);
        // Another page was open in between.
        drop(update(&mut state, Message::Name("Grace ".into())));
        drop(update(&mut state, Message::Open(Route::Devices)));
        the_name_is(&mut state, "Ada");
        assert_eq!(typed_name(&state), None);

        drop(update(&mut state, Message::Name("Linus".into())));
        drop(update(&mut state, Message::Open(Route::Devices)));
        the_name_is(&mut state, "Grace");
        assert_eq!(typed_name(&state), Some("Linus"));
    }

    #[tokio::test]
    async fn a_name_is_kept_as_it_was_typed_until_the_server_has_it() {
        for (answered, saved) in [("Ada", true), ("Before", false)] {
            let (session, server) = fixture(vec![
                (400, json!({"error": "Too long"})),
                (200, answer(json!({"display_name": answered}))),
            ])
            .await;
            let change = Change::Name("Ada".into());
            let outcome = carry_out(&session, change, None).await.unwrap();
            let mut w = Workspace {
                name: Some(" Ada ".into()),
                ..Default::default()
            };
            drop(w.finish(outcome));
            assert_eq!(w.name.is_none(), saved);
            assert_eq!(w.notice.is_some(), saved);
            assert_eq!(w.error.as_deref(), (!saved).then_some("Too long"));
            assert_eq!(
                server.join().unwrap(),
                [
                    "PUT /api/v1/users/me HTTP/1.1",
                    "GET /api/v1/users/me HTTP/1.1",
                ]
            );
        }
    }

    #[tokio::test]
    async fn device_identity_uses_session_id_without_trust_or_row_order() {
        let current = Uuid::new_v4();
        let other = Uuid::new_v4();
        let (session, server) = fixture(vec![
            (
                200,
                answer(json!([
                    {"id": other, "name": "same name", "status": "trusted"},
                    {"id": current, "name": "same name", "status": "pending"},
                ])),
            ),
            (
                200,
                answer(json!([{"device_id": other, "is_current": true}])),
            ),
        ])
        .await;
        let mut loaded =
            read(&session, Route::Devices, Some(current)).await.unwrap();
        assert!(loaded.device_is_current(current));
        assert!(!loaded.device_is_current(other));
        assert_eq!(loaded.device(current).unwrap()["status"], "pending");
        assert!(!loaded.device_is_remembered(current));
        loaded.data.as_array_mut().unwrap().reverse();
        assert!(loaded.device_is_current(current));
        assert!(!loaded.device_is_current(other));
        // An unknown session identity never falls back to a trust flag or name.
        loaded.current_device_session_id = None;
        assert!(!loaded.device_is_current(current));
        assert!(!loaded.device_is_current(other));
        loaded.data = json!([{"id": other, "name": "same name"}]);
        assert!(loaded.device(current).is_none());
        assert_eq!(loaded.device(other).unwrap()["id"], other.to_string());
        assert_eq!(
            server.join().unwrap(),
            [
                "GET /api/v1/auth/device/list HTTP/1.1",
                "GET /api/v1/auth/device/trusted HTTP/1.1",
            ]
        );
    }

    #[tokio::test]
    async fn device_identity_read_discards_a_retired_session_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = ferrex_player_api::ApiClient::new(format!(
            "http://{}",
            listener.local_addr().unwrap()
        ));
        let current = Uuid::new_v4();
        let token = ferrex_core::player_prelude::AuthToken {
            access_token: "old-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: Some(current),
            user_id: Some(Uuid::new_v4()),
            scope: Default::default(),
        };
        client.set_token(Some(token.clone())).await;
        let session = client.admin_session().unwrap();
        let (started, wait_started) = tokio::sync::oneshot::channel();
        let (respond, wait_response) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0; 8192];
            let n = socket.read(&mut bytes).unwrap();
            let request = String::from_utf8_lossy(&bytes[..n])
                .lines()
                .next()
                .unwrap()
                .to_owned();
            started.send(()).unwrap();
            wait_response
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let body =
                answer(json!([{"id": current, "name": "old account device"}]))
                    .to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            request
        });
        let pending = tokio::spawn(async move {
            read(&session, Route::Devices, Some(current)).await
        });
        wait_started.await.unwrap();
        client
            .set_token(Some(ferrex_core::player_prelude::AuthToken {
                access_token: "replacement-fixture".into(),
                user_id: Some(Uuid::new_v4()),
                device_session_id: Some(Uuid::new_v4()),
                ..token
            }))
            .await;
        respond.send(()).unwrap();
        let result = pending.await.unwrap();
        assert!(
            matches!(result, Err(error) if error.message.contains("discarded"))
        );
        assert_eq!(
            server.join().unwrap(),
            "GET /api/v1/auth/device/list HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn rejected_self_password_does_not_sign_out_or_retry() {
        let (session, server) = fixture(vec![(
            400,
            json!({"error": "Current password is incorrect"}),
        )])
        .await;
        let result = carry_out(&session, password(), None).await;
        assert!(
            matches!(result, Err(e) if e.contains("Current password is incorrect"))
        );
        assert_eq!(server.join().unwrap(), ["PUT /api/v1/users/me HTTP/1.1"]);
    }

    #[tokio::test]
    async fn password_success_and_interrupted_response_have_distinct_outcomes()
    {
        for truncate in [false, true] {
            let (session, server) =
                fixture_responses(vec![(200, done(), truncate)]).await;
            let outcome = carry_out(&session, password(), None).await.unwrap();
            if truncate {
                assert!(
                    matches!(outcome, Outcome::Unclear(words) if words.contains("may or may not"))
                );
            } else {
                assert!(matches!(outcome, Outcome::Ended(None)));
            }
            assert_eq!(
                server.join().unwrap(),
                ["PUT /api/v1/users/me HTTP/1.1"]
            );
        }
    }

    #[tokio::test]
    async fn a_401_for_a_password_ends_only_a_sign_in_that_had_ended() {
        for ended in [false, true] {
            let account = if ended {
                (401, json!({"error": "Session revoked"}))
            } else {
                (200, json!({"display_name": "QA"}))
            };
            let (session, server) = fixture(vec![
                (401, json!({"error": "Current password is incorrect"})),
                account,
            ])
            .await;
            let result = carry_out(&session, password(), None).await;
            if ended {
                assert!(matches!(result, Ok(Outcome::Ended(Some(_)))));
            } else {
                assert!(result.is_err());
            }
            assert_eq!(
                server.join().unwrap(),
                [
                    "PUT /api/v1/users/me HTTP/1.1",
                    "GET /api/v1/users/me HTTP/1.1",
                ]
            );
        }
    }

    #[tokio::test]
    async fn current_session_revoke_returns_to_sign_in_without_retry() {
        let id = Uuid::new_v4();
        let (session, server) = fixture(vec![
            (204, Value::Null),
            (401, json!({"error": "Session revoked"})),
        ])
        .await;
        let change = Change::End(Action::RevokeSession(id));
        let outcome = carry_out(&session, change, None).await.unwrap();
        assert!(matches!(outcome, Outcome::Ended(Some(_))));
        assert_eq!(
            server.join().unwrap(),
            [
                format!("DELETE /api/v1/users/sessions/{id} HTTP/1.1"),
                "GET /api/v1/users/sessions HTTP/1.1".into(),
            ]
        );
    }

    #[tokio::test]
    async fn device_change_acked_current_device_ends_without_readback() {
        for (change, path) in [
            (DeviceChange::Revoke, "revoke"),
            (DeviceChange::ForgetTrust, "revoke-trust"),
            (DeviceChange::Remove, "remove"),
        ] {
            let device = Uuid::new_v4();
            let (session, server) = fixture(vec![(200, done())]).await;
            let change = Change::End(Action::ChangeDevice(device, change));
            let outcome =
                carry_out(&session, change, Some(device)).await.unwrap();
            assert!(matches!(outcome, Outcome::Ended(None)));
            assert_eq!(
                server.join().unwrap(),
                [format!("POST /api/v1/auth/device/{path} HTTP/1.1")]
            );
        }
    }

    #[tokio::test]
    async fn another_device_is_read_again_after_a_change() {
        for (change, path) in [
            (DeviceChange::ForgetTrust, "revoke-trust"),
            (DeviceChange::Revoke, "revoke"),
        ] {
            let device = Uuid::new_v4();
            let current = Uuid::new_v4();
            let (session, server) = fixture(vec![
                (200, done()),
                (
                    200,
                    answer(json!([
                        {"id": device, "status": "revoked"},
                        {"id": current, "status": "pending"},
                    ])),
                ),
                (200, answer(json!([]))),
            ])
            .await;
            let change = Change::End(Action::ChangeDevice(device, change));
            let outcome =
                carry_out(&session, change, Some(current)).await.unwrap();
            let Outcome::Read { loaded, done, .. } = outcome else {
                panic!("{outcome:?}");
            };
            assert!(done);
            assert!(loaded.device_is_current(current));
            assert!(!loaded.device_is_current(device));
            assert_eq!(
                server.join().unwrap(),
                [
                    format!("POST /api/v1/auth/device/{path} HTTP/1.1"),
                    "GET /api/v1/auth/device/list HTTP/1.1".into(),
                    "GET /api/v1/auth/device/trusted HTTP/1.1".into(),
                ]
            );
        }
    }

    #[tokio::test]
    async fn device_removal_requires_absence_from_both_server_lists() {
        let id = Uuid::new_v4();
        for (devices, remembered, removed) in [
            (json!([{"id": id, "status": "revoked"}]), json!([]), false),
            (json!([]), json!([{"device_id": id}]), false),
            (json!([]), json!([]), true),
        ] {
            let (session, server) = fixture(vec![
                (200, done()),
                (200, answer(devices)),
                (200, answer(remembered)),
            ])
            .await;
            let change = Action::ChangeDevice(id, DeviceChange::Remove);
            let own = Some(Uuid::new_v4());
            let outcome =
                carry_out(&session, Change::End(change), own).await.unwrap();
            let Outcome::Read { done, words, .. } = outcome else {
                panic!("{outcome:?}");
            };
            assert_eq!(done, removed);
            assert_eq!(words.contains("Device removed"), removed);
            assert_eq!(
                server.join().unwrap(),
                [
                    "POST /api/v1/auth/device/remove HTTP/1.1",
                    "GET /api/v1/auth/device/list HTTP/1.1",
                    "GET /api/v1/auth/device/trusted HTTP/1.1",
                ]
            );
        }
    }

    #[tokio::test]
    async fn a_lost_answer_about_this_device_is_read_again_but_not_repeated() {
        for unauthorized in [false, true] {
            let device = Uuid::new_v4();
            let mut responses = vec![(200, done(), true)];
            if unauthorized {
                responses.push((401, json!({"error": "Session ended"}), false));
            } else {
                responses.extend([
                    (
                        200,
                        answer(json!([{"id": device, "status": "trusted"}])),
                        false,
                    ),
                    (200, answer(json!([{"device_id": device}])), false),
                ]);
            }
            let (session, server) = fixture_responses(responses).await;
            let change =
                Action::ChangeDevice(device, DeviceChange::ForgetTrust);
            let result =
                carry_out(&session, Change::End(change), Some(device)).await;
            if unauthorized {
                assert!(
                    matches!(result, Err(error) if error.contains("may have"))
                );
            } else {
                assert!(matches!(
                    result,
                    Ok(Outcome::Read { done: false, .. })
                ));
            }
            let requests = server.join().unwrap();
            assert_eq!(
                requests[0],
                "POST /api/v1/auth/device/revoke-trust HTTP/1.1"
            );
            let rest = &requests[1..];
            assert!(rest.iter().all(|request| request.starts_with("GET ")));
            assert_eq!(rest.len(), if unauthorized { 1 } else { 2 });
        }
    }

    #[tokio::test]
    async fn device_revoke_rejection_or_failed_envelope_is_not_an_ack() {
        for status in [401, 500, 200] {
            let device = Uuid::new_v4();
            let (session, server) = fixture(vec![
                (
                    status,
                    json!({"status": "error", "error": "not acknowledged"}),
                ),
                (401, json!({"error": "Sign in required"})),
            ])
            .await;
            let change =
                Action::ChangeDevice(device, DeviceChange::ForgetTrust);
            let result =
                carry_out(&session, Change::End(change), Some(device)).await;
            assert!(result.is_err());
            assert_eq!(
                server.join().unwrap(),
                [
                    "POST /api/v1/auth/device/revoke-trust HTTP/1.1",
                    "GET /api/v1/auth/device/list HTTP/1.1",
                ]
            );
        }
    }
}
