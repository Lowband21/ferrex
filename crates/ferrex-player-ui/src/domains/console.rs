//! Shows the server console and does what it asks for.
//!
//! What the console is lies in `ferrex-player-console`. This is where it
//! meets the app: its requests go out with the sign-in of the account, what
//! they change is read again, its files are saved, and its panes keep their
//! sizes on this device.

use crate::{
    common::messages::DomainMessage,
    connection,
    domains::{
        auth::types::AuthenticationFlow,
        library::startup,
        ui::{shell_ui::UiShellMessage, types::ViewState},
    },
    infra::{panes, services::api::ApiService},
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
    libraries::LIBRARIES,
    page::Page,
};
use ferrex_player_console::{Effect, Window};
use ferrex_player_kit::{Kit, focus};
use ferrex_player_library::messages::LibraryMessage;
use iced::{
    Element, Subscription, Task,
    advanced::widget::operate,
    keyboard::{self, Key},
    widget::image::Handle,
};
use std::{process::Stdio, sync::Arc, time::Duration};
use uuid::Uuid;

/// The largest answer. A page of the log is the longest there is.
const MOST: u32 = 16 << 20;

/// The sizes of its panes.
const PANES: &str = "console.json";

/// The console, once somebody has opened it.
#[derive(Debug, Default)]
pub struct Console {
    pub(crate) window: Option<Window>,
    /// The number of this window. What it asks for comes back with it.
    id: Uuid,
    /// Who opened it, and what they may do. Whenever one of them is another,
    /// a new console opens.
    owner: Option<(Login, Access)>,
}

/// Who is signed in, and at which server.
#[derive(Debug, Clone, PartialEq)]
struct Login {
    server: String,
    account: Uuid,
}

impl Login {
    fn of(state: &State) -> Self {
        let rights = state.domains.auth.state.user_permissions.as_ref();
        Self {
            server: state.server_url.clone(),
            account: rights.map_or_else(Uuid::nil, |rights| rights.user_id),
        }
    }
}

/// What happens to the console.
#[derive(Debug, Clone)]
pub enum Message {
    /// Somebody opens it, perhaps at a page.
    Open(Option<Page>),
    /// Something happened in it.
    Window(ferrex_player_console::Message),
    /// Something that a window asked for is here. It gets through although
    /// the session may have a new epoch by now, as it has once somebody added
    /// a library: the window waits for every answer.
    Answer {
        /// The number of the window.
        window: Uuid,
        /// What to tell it.
        message: ferrex_player_console::Message,
        /// What the rest of the app reads again because of it.
        stale: &'static [Stale],
    },
    /// Ctrl K leads to the search.
    Search,
}

/// Something that the rest of the app shows as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// Which libraries there are for the account. All is read again if there
    /// are others now.
    Access,
    /// What a library is called, and what is in it.
    Libraries,
    /// The scans, which the header counts.
    Scans,
}

impl Stale {
    fn read_again(self, epoch: u64) -> DomainMessage {
        match self {
            Self::Access => {
                DomainMessage::Connection(connection::Message::AccessStale {
                    epoch,
                })
            }
            Self::Libraries => {
                DomainMessage::LibraryStartup(startup::Message::Reload)
            }
            Self::Scans => {
                DomainMessage::Library(LibraryMessage::FetchActiveScans)
            }
        }
    }
}

/// Does what the message asks for.
pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    match message {
        Message::Open(page) => open(state, page),
        Message::Window(message) => pass_on(state, [message]),
        Message::Answer {
            window,
            message,
            stale,
        } => {
            // Somebody else may have signed in, perhaps at another server.
            let known = &state.domains.console;
            let owner = known.owner.as_ref().map(|(login, _)| login);
            if known.id != window || owner != Some(&Login::of(state)) {
                return Task::none();
            }
            let epoch = state.connection.epoch();
            let again = stale.iter().map(|one| one.read_again(epoch));
            let again = Task::batch(again.map(Task::done));
            Task::batch([pass_on(state, [message]), again])
        }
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
    let access = access(state);
    let owner = Some((Login::of(state), access.clone()));
    let known = &state.domains.console;
    if known.owner != owner || known.window.is_none() {
        let place = Place {
            server: host(&state.server_url),
            person: person(state),
        };
        let folder = state.domains.settings.folder.as_deref();
        let panes = panes::stored(folder, PANES);
        let window = Some(Window::new(place, access, panes));
        let id = Uuid::new_v4();
        state.domains.console = Console { window, id, owner };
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
    let id = state.domains.console.id;
    let Some(window) = &mut state.domains.console.window else {
        return Task::none();
    };
    let effects: Vec<Effect> = messages
        .into_iter()
        .flat_map(|message| window.update(message))
        .collect();
    let tasks = effects.into_iter().map(|effect| match effect {
        Effect::Desk(effect) => carry_out(&state.api_service, id, effect),
        Effect::KeepPanes(changed) => {
            let folder = state.domains.settings.folder.as_deref();
            panes::store(folder, PANES, &changed);
            Task::none()
        }
    });
    Task::batch(tasks)
}

fn carry_out(
    api: &Arc<dyn ApiService>,
    window: Uuid,
    effect: desk::Effect,
) -> Task<DomainMessage> {
    use ferrex_player_console::Message::{Desk, Picture};

    let api = Arc::clone(api);
    let answer = move |message, stale: &'static [Stale]| {
        DomainMessage::Console(Message::Answer {
            window,
            message,
            stale,
        })
    };
    match effect {
        desk::Effect::Ask(request) => {
            let ask = request.ask.clone();
            let stale = aftermath(request.method, &request.path);
            Task::perform(send(api, request), move |reply| {
                // What was refused has changed nothing.
                let done = matches!(reply, Ok((200..300, _)));
                let reply = desk::Message::Answered(ask, reply);
                answer(Desk(reply), if done { stale } else { &[] })
            })
        }
        desk::Effect::Picture(address) => {
            let known = picture(api, address.clone());
            Task::perform(known, move |picture| match picture {
                Some(picture) => answer(Picture(address, picture), &[]),
                None => DomainMessage::NoOp,
            })
        }
        desk::Effect::Save(file) => {
            Task::perform(save(api, file), move |done| {
                answer(Desk(desk::Message::Saved(done)), &[])
            })
        }
        desk::Effect::Bring(path) => {
            Task::perform(bring(api, path), move |reply| {
                answer(Desk(desk::Message::Brought(reply)), &[])
            })
        }
        desk::Effect::Copy(text) => iced::clipboard::write(text),
        desk::Effect::Browse(address) => {
            Task::perform(browse(address), move |opened| {
                if opened {
                    DomainMessage::NoOp
                } else {
                    answer(Desk(desk::Message::NoBrowser(address)), &[])
                }
            })
        }
        desk::Effect::Show(key) => {
            reach(focus::inside(format!("setting:{key}")))
        }
        desk::Effect::Reveal(part) => reach(focus::show(part)),
        desk::Effect::Leave => {
            Task::done(DomainMessage::Ui(UiShellMessage::NavigateBack.into()))
        }
    }
}

/// What the rest of the app reads again once the server has done this.
fn aftermath(method: Method, path: &str) -> &'static [Stale] {
    let Some(which) = path.strip_prefix(LIBRARIES) else {
        return &[];
    };
    match method {
        // The app notices by itself that a library came or went, but only
        // when it checks its access the next time.
        Method::Post if which.is_empty() => &[Stale::Access],
        Method::Delete => &[Stale::Access],
        // It does not notice what changed about one that stays.
        Method::Put => &[Stale::Libraries],
        Method::Post if which.ends_with("/scan") => &[Stale::Scans],
        Method::Post if which.ends_with("/reset") => {
            &[Stale::Libraries, Stale::Scans]
        }
        _ => &[],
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
            200 => {
                return Some(
                    crate::infra::cache::iced_image_handle::lazy_or_tv_image(
                        reply.body,
                    ),
                );
            }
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
    let Some(place) =
        crate::common::file_dialog::save("Save", &file.name, None).await
    else {
        return Ok(false);
    };
    let saved = api.download(&file.path, place).await;
    saved.map(|()| true).map_err(|error| error.to_string())
}

/// Lets somebody choose a file, and sends it to the server.
async fn bring(api: Arc<dyn ApiService>, path: String) -> Option<Answer> {
    let file = crate::common::file_dialog::open(
        "Choose a backup",
        "Backups",
        &["tar"],
    )
    .await?;
    let reply = api.upload(&path, file).await;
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

/// Opens a page in the browser, unless there is none.
pub(super) async fn browse(address: &str) -> bool {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut command = tokio::process::Command::new(program);
    command
        .arg(address)
        // The browser has its own libraries.
        .env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = tokio::time::timeout(Duration::from_secs(5), command.status());
    match status.await {
        // Explorer reports a failure in any case.
        Ok(Ok(status)) => status.success() || cfg!(windows),
        Ok(Err(_)) => false,
        // It is the browser itself.
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_console::{
        ask::Ask,
        libraries::{LIBRARY, RESET, SCAN},
    };
    use ferrex_core::player_prelude::UserPermissions;
    use ferrex_player_api::{
        ApiClient, ApiClientAdapter,
        testing::http::{Http, Reply},
    };
    use futures::StreamExt;

    /// What the app reads again when the server answers like this.
    async fn after(
        status: u16,
        method: Method,
        path: &str,
    ) -> &'static [Stale] {
        let server = Http::new(move |_| Reply::raw(status, "{}".into()));
        let client = Arc::new(ApiClient::new(server.url.clone()));
        let api: Arc<dyn ApiService> = Arc::new(ApiClientAdapter::new(client));
        let ask = desk::Effect::Ask(Request {
            ask: Ask::Health,
            method,
            path: path.replace("{id}", &Uuid::nil().to_string()),
            body: None,
        });
        let task = carry_out(&api, Uuid::nil(), ask);
        let mut actions = iced_runtime::task::into_stream(task).unwrap();
        while let Some(action) = actions.next().await {
            if let iced_runtime::Action::Output(message) = action {
                let DomainMessage::Console(Message::Answer { stale, .. }) =
                    message
                else {
                    panic!("{message:?}");
                };
                return stale;
            }
        }
        panic!("the console hears nothing");
    }

    #[tokio::test]
    async fn the_app_itself_learns_what_the_console_changed() {
        use Stale::{Access, Libraries, Scans};

        for (method, path, learns) in [
            (Method::Post, LIBRARIES, &[Access][..]),
            (Method::Get, LIBRARIES, &[]),
            (Method::Delete, LIBRARY, &[Access]),
            (Method::Put, LIBRARY, &[Libraries]),
            (Method::Post, SCAN, &[Scans]),
            (Method::Post, RESET, &[Libraries, Scans]),
            (Method::Post, "/api/v1/admin/people", &[]),
        ] {
            let name = method.name();
            assert_eq!(after(200, method, path).await, learns, "{name} {path}");
        }
        assert!(after(409, Method::Delete, LIBRARY).await.is_empty());
    }

    #[tokio::test]
    async fn an_answer_reaches_only_the_window_that_asked_for_it() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let anna = UserPermissions {
            user_id: Uuid::from_u128(1),
            permissions: [("libraries:create".to_owned(), true)].into(),
            ..UserPermissions::default()
        };
        let ben = UserPermissions {
            user_id: Uuid::from_u128(2),
            ..anna.clone()
        };
        let answer = |window| {
            let list = r#"{"data":{"all":[],"disks":[]}}"#.to_owned();
            let list = desk::Message::Answered(Ask::Libraries, Ok((200, list)));
            Message::Answer {
                window,
                message: ferrex_player_console::Message::Desk(list),
                stale: &[],
            }
        };
        let knows = |state: &State| {
            let window = state.domains.console.window.as_ref();
            window.is_some_and(|window| window.console.libraries.is_some())
        };
        state.domains.auth.state.user_permissions = Some(anna.clone());
        drop(update(&mut state, Message::Open(None)));
        let window = state.domains.console.id;
        drop(update(&mut state, answer(Uuid::nil())));
        assert!(!knows(&state), "an older window asked");
        state.domains.auth.state.user_permissions = Some(ben);
        drop(update(&mut state, answer(window)));
        assert!(!knows(&state), "somebody else is signed in");
        state.domains.auth.state.user_permissions = Some(anna);
        drop(update(&mut state, answer(window)));
        assert!(knows(&state));
    }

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
