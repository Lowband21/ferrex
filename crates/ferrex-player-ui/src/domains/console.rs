//! Shows the server console and does what it asks for.
//!
//! What the console is lies in `ferrex-player-console`. This is where it
//! meets the app: its requests go out with the sign-in of the account, its
//! files are saved, and its panes keep their sizes on this device.

use crate::{
    common::messages::DomainMessage,
    domains::{
        auth::types::AuthenticationFlow,
        ui::{shell_ui::UiShellMessage, types::ViewState},
    },
    infra::services::api::ApiService,
    state::State,
};
use ferrex_client_core::feature::{
    FeatureMethod, FeatureParameter, FeatureRequest,
};
use ferrex_console::{
    access::Access,
    ask::{Answer, Method, Request, Trouble},
    clock::Clock,
    desk::{self, Download, Place},
    page::Page,
};
use ferrex_player_console::{Effect, Window};
use ferrex_player_kit::{Kit, Panes, focus};
use iced::{
    Element, Subscription, Task,
    advanced::widget::operate,
    keyboard::{self, Key},
    widget::image::Handle,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use uuid::Uuid;

/// The largest answer. A page of the log is the longest there is.
const MOST: u32 = 16 << 20;

/// The console, once somebody has opened it.
#[derive(Debug, Default)]
pub struct Console {
    window: Option<Window>,
    /// The server and the account it was opened for, and what the account may
    /// do. Whenever one of them is another, a new console opens.
    owner: Option<(String, Uuid, Access)>,
}

/// What happens to the console.
#[derive(Debug, Clone)]
pub enum Message {
    /// Somebody opens it, perhaps at a page.
    Open(Option<Page>),
    /// Something happened in it.
    Window(ferrex_player_console::Message),
    /// Ctrl K leads to the search.
    Search,
}

/// Does what the message asks for.
pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    match message {
        Message::Open(page) => open(state, page),
        Message::Window(message) => pass_on(state, [message]),
        Message::Search => reach(focus::on("console:search")),
    }
}

/// The keyboard goes to the next control, or to the one before.
pub fn walk(backwards: bool) -> Task<DomainMessage> {
    if backwards {
        reach(focus::previous())
    } else {
        reach(focus::next())
    }
}

fn reach(
    operation: impl iced::advanced::widget::Operation<()> + 'static,
) -> Task<DomainMessage> {
    operate(operation).map(|()| DomainMessage::NoOp)
}

/// Time for the console, and its shortcut, while it is open.
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !matches!(state.domains.ui.state.view, ViewState::Console) {
        return Subscription::none();
    }
    let ticks = iced::time::every(Duration::from_secs(1))
        .map(|_| on_desk(desk::Message::Tick(now())));
    let search = keyboard::listen().filter_map(|event| match event {
        keyboard::Event::KeyPressed {
            key: Key::Character(key),
            modifiers,
            repeat: false,
            ..
        } if modifiers.command() && key.eq_ignore_ascii_case("k") => {
            Some(DomainMessage::Console(Message::Search))
        }
        _ => None,
    });
    Subscription::batch([ticks, search])
}

/// Something that happens on the desk.
fn on_desk(message: desk::Message) -> DomainMessage {
    in_window(ferrex_player_console::Message::Desk(message))
}

fn in_window(message: ferrex_player_console::Message) -> DomainMessage {
    DomainMessage::Console(Message::Window(message))
}

/// Draws the console.
pub fn view(state: &State) -> Element<'_, DomainMessage> {
    let Some(window) = &state.domains.console.window else {
        return iced::widget::Space::new().into();
    };
    let kit = Kit::new(state.domains.ui.state.size_provider.scale(1.0));
    window.view(&kit).map(in_window)
}

/// Whether the account may look after the server, at least in part.
pub fn may_open(state: &State) -> bool {
    access(state).looks_after()
}

/// What the account may do on the server.
fn access(state: &State) -> Access {
    let rights = state.domains.auth.state.user_permissions.as_ref();
    rights.map_or_else(Access::default, |rights| {
        Access::new(rights.has_role("admin"), rights.granted_permissions())
    })
}

fn person(state: &State) -> String {
    match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => {
            user.display_name.clone()
        }
        _ => String::new(),
    }
}

fn open(state: &mut State, page: Option<Page>) -> Task<DomainMessage> {
    let rights = state.domains.auth.state.user_permissions.as_ref();
    let account = rights.map_or_else(Uuid::nil, |rights| rights.user_id);
    let access = access(state);
    let owner = Some((state.server_url.clone(), account, access.clone()));
    let known = &state.domains.console;
    if known.owner != owner || known.window.is_none() {
        let place = Place {
            server: host(&state.server_url),
            person: person(state),
        };
        let window = Some(Window::new(place, access, stored_panes()));
        state.domains.console = Console { window, owner };
    }
    let navigation =
        crate::domains::ui::shell_ui::navigation::open_console(state);
    let tick = desk::Message::Tick(now());
    let first = std::iter::once(tick).chain(page.map(desk::Message::Open));
    let first = first.map(ferrex_player_console::Message::Desk);
    let first = pass_on(state, first.collect::<Vec<_>>());
    Task::batch([navigation, first])
}

/// Hands messages to the console and carries out what it answers.
fn pass_on(
    state: &mut State,
    messages: impl IntoIterator<Item = ferrex_player_console::Message>,
) -> Task<DomainMessage> {
    let Some(window) = &mut state.domains.console.window else {
        return Task::none();
    };
    let effects: Vec<Effect> = messages
        .into_iter()
        .flat_map(|message| window.update(message))
        .collect();
    let tasks = effects.into_iter().map(|effect| match effect {
        Effect::Desk(effect) => carry_out(&state.api_service, effect),
        Effect::KeepPanes(panes) => {
            store_panes(&panes);
            Task::none()
        }
    });
    Task::batch(tasks)
}

fn carry_out(
    api: &Arc<dyn ApiService>,
    effect: desk::Effect,
) -> Task<DomainMessage> {
    let api = Arc::clone(api);
    match effect {
        desk::Effect::Ask(request) => {
            let ask = request.ask.clone();
            Task::perform(send(api, request), move |answer| {
                on_desk(desk::Message::Answered(ask.clone(), answer))
            })
        }
        desk::Effect::Picture(address) => {
            let known = picture(api, address.clone());
            Task::perform(known, move |picture| match picture {
                Some(picture) => {
                    let address = address.clone();
                    in_window(ferrex_player_console::Message::Picture(
                        address, picture,
                    ))
                }
                None => DomainMessage::NoOp,
            })
        }
        desk::Effect::Save(file) => Task::perform(save(api, file), |done| {
            on_desk(desk::Message::Saved(done))
        }),
        desk::Effect::Bring(path) => {
            Task::perform(bring(api, path), |answer| {
                on_desk(desk::Message::Brought(answer))
            })
        }
        desk::Effect::Copy(text) => iced::clipboard::write(text),
        desk::Effect::Show(key) => {
            reach(focus::inside(format!("setting:{key}")))
        }
        desk::Effect::Leave => {
            Task::done(DomainMessage::Ui(UiShellMessage::NavigateBack.into()))
        }
    }
}

fn now() -> Clock {
    let now = chrono::Local::now();
    let ahead = now.offset().local_minus_utc() / 60;
    Clock::new(now.timestamp_millis(), ahead)
}

/// The name in the server's address, which is what people know it by.
fn host(address: &str) -> String {
    let host = url::Url::parse(address).ok();
    let host = host.and_then(|address| address.host_str().map(str::to_owned));
    host.unwrap_or_else(|| "Server".into())
}

async fn send(api: Arc<dyn ApiService>, request: Request) -> Answer {
    let Request {
        ask: _,
        method,
        path,
        body,
    } = request;
    let request = outgoing(method, &path, body.map(String::into_bytes));
    let reply = api.send_console_request(request, patience(&path)).await;
    let reply = reply.ok_or_else(Trouble::unreachable)?;
    let body = String::from_utf8_lossy(&reply.body).into_owned();
    Ok((reply.status, body))
}

/// How long to wait for an answer.
fn patience(path: &str) -> Duration {
    Duration::from_secs(match path {
        // The server asks TMDB several times about each file, and somebody
        // can decide about hundreds of them.
        ferrex_console::review::DECIDE => 10 * 60,
        // It may ask somebody else first, such as TMDB about a key.
        _ => 25,
    })
}

fn outgoing(
    method: Method,
    address: &str,
    body: Option<Vec<u8>>,
) -> FeatureRequest {
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let query = url::form_urlencoded::parse(query.as_bytes());
    FeatureRequest {
        method: match method {
            Method::Get => FeatureMethod::Get,
            Method::Post => FeatureMethod::Post,
            Method::Put => FeatureMethod::Put,
            Method::Delete => FeatureMethod::Delete,
        },
        read_only: method == Method::Get,
        path: path.to_owned(),
        query: query
            .map(|(name, value)| FeatureParameter {
                name: name.into_owned(),
                value: value.into_owned(),
            })
            .collect(),
        body,
        maximum_bytes: MOST,
    }
}

async fn picture(api: Arc<dyn ApiService>, address: String) -> Option<Handle> {
    // The server may still have to fetch it itself.
    for pause in [1, 2, 4, 8] {
        let request = outgoing(Method::Get, &address, None);
        let patience = patience(&address);
        let reply = api.send_console_request(request, patience).await?;
        match reply.status {
            200 => return Some(Handle::from_bytes(reply.body)),
            202 => tokio::time::sleep(Duration::from_secs(pause)).await,
            _ => return None,
        }
    }
    None
}

async fn save(
    api: Arc<dyn ApiService>,
    file: Download,
) -> Result<bool, String> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Save")
        .set_file_name(&file.name);
    let Some(place) = dialog.save_file().await else {
        return Ok(false);
    };
    let saved = api.download(&file.path, place.path().to_owned()).await;
    saved.map(|()| true).map_err(|error| error.to_string())
}

/// Lets somebody choose a file, and sends it to the server.
async fn bring(api: Arc<dyn ApiService>, path: String) -> Option<Answer> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Choose a backup")
        .add_filter("Backups", &["tar"]);
    let file = dialog.pick_file().await?;
    let reply = api.upload(&path, file.path().to_owned()).await;
    Some(match reply {
        Ok(reply) => {
            let body = String::from_utf8_lossy(&reply.body).into_owned();
            Ok((reply.status, body))
        }
        Err(error) => Err(Trouble {
            message: format!("The file was not sent: {error}"),
            ..Trouble::unreachable()
        }),
    })
}

fn panes_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("ferrex-player/console.json"))
}

fn stored_panes() -> Panes {
    let read =
        || serde_json::from_slice(&std::fs::read(panes_file()?).ok()?).ok();
    read().unwrap_or_default()
}

/// A size that cannot be remembered is no reason to bother anyone.
fn store_panes(panes: &Panes) {
    let write = || -> std::io::Result<()> {
        let Some(file) = panes_file() else {
            return Ok(());
        };
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec_pretty(panes)?)?;
        std::fs::rename(new, file)
    };
    if let Err(error) = write() {
        log::warn!("the console's panes are not remembered: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_follows_the_question_mark_goes_out_as_parameters() {
        let sent = outgoing(Method::Get, "/a/b?for=fall%20%26%20rise", None);
        assert_eq!(sent.path, "/a/b");
        let [only] = sent.query.as_slice() else {
            panic!()
        };
        assert_eq!((&*only.name, &*only.value), ("for", "fall & rise"));
        assert!(sent.read_only);
    }

    #[test]
    fn only_decisions_about_files_may_take_minutes() {
        use ferrex_console::review::{DECIDE, REVIEW};

        assert_eq!(patience(DECIDE).as_secs(), 600);
        assert_eq!(patience(REVIEW).as_secs(), 25);
    }

    #[test]
    fn a_server_is_called_by_its_host() {
        assert_eq!(
            host("https://attic.example.org:8446/"),
            "attic.example.org"
        );
        assert_eq!(host("nonsense"), "Server");
    }
}
