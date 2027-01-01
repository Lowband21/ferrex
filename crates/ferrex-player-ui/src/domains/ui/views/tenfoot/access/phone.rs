//! Phone setup belongs to the server picker until a server has been chosen.
//! Its live request can cross that one endpoint replacement. A sign-in,
//! including its device proofs, belongs only to the chosen server.
use super::{
    AuthenticationFlow, DomainMessage, DomainUpdateResult, State,
    server_editing,
};
use ferrex_connect::tv_setup::{SetupListener, SetupRequest, SetupUpdate};
use ferrex_player_api::{ApiClient, auth::PlayerAuthResult};
use ferrex_player_auth::manager::television::{
    self, Control, Failure, Progress,
};
use ferrex_presentation::connection_lifecycle::ConnectionState;
use futures::SinkExt;
use iced::{
    Element, Length, Task,
    widget::{column, image, text},
};
use qrcode::{Color, QrCode};
use std::sync::Arc;
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Clone)]
pub enum Message {
    SetUp,
    SignIn,
    Cancel(Uuid),
    Invite(Uuid, String),
    Received(Uuid, Arc<SetupRequest>, String),
    Failed(Uuid, &'static str),
    Status(Uuid, Progress),
    Complete(Uuid, Box<Result<PlayerAuthResult, Failure>>),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phone sign-in update")
    }
}

enum Stage {
    Listening,
    Invite(Badge),
    Connecting(String),
    Requesting,
    Approval(String, Option<Badge>),
    Finishing,
    Error(String),
}

pub(super) struct Session {
    pub(super) visit: Uuid,
    stage: Stage,
    // Closing the screen drops the sender and stops accepting invites.
    stop: Option<oneshot::Sender<()>>,
    request: Option<Arc<SetupRequest>>,
    control: Option<Control>,
    opened_picker: bool,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phone sign-in")
    }
}

fn current(state: &State) -> Option<&Session> {
    state.domains.ui.state.tenfoot_shell.access.phone.as_deref()
}

fn slot(state: &mut State) -> &mut Option<Box<Session>> {
    &mut state.domains.ui.state.tenfoot_shell.access.phone
}

fn message(event: Message) -> DomainMessage {
    super::message(super::Message::Phone(event))
}

struct Badge {
    handle: image::Handle,
    modules: usize,
}

impl Badge {
    // Whole pixels per module preserve the finders and the quiet zone
    // when a long setup invite is shown on a smaller screen.
    fn edge(&self, scale: f32) -> f32 {
        let modules = self.modules as f32;
        (342.0 * scale / modules).round().max(3.0) * modules
    }
}

fn qr(link: &str) -> Option<Badge> {
    let qr = QrCode::new(link.as_bytes()).ok()?;
    let side = qr.width();
    let units = side + 8;
    let scale = 720 / units;
    let pixels = units * scale;
    let mut rgba = vec![255; 4 * pixels * pixels];
    for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % pixels / scale, i / pixels / scale);
        if (4..side + 4).contains(&x)
            && (4..side + 4).contains(&y)
            && qr[(x - 4, y - 4)] == Color::Dark
        {
            pixel[..3].fill(0);
        }
    }
    Some(Badge {
        handle: image::Handle::from_rgba(pixels as u32, pixels as u32, rgba),
        modules: units,
    })
}

impl Session {
    fn new(stage: Stage) -> Self {
        Self {
            visit: Uuid::new_v4(),
            stage,
            stop: None,
            request: None,
            control: None,
            opened_picker: false,
        }
    }
    pub(super) fn action(&self) -> Option<super::Action> {
        if matches!(self.stage, Stage::Finishing) {
            return None;
        }
        Some(super::Action {
            key: "cancel-phone".into(),
            label: if matches!(self.stage, Stage::Error(_)) {
                "Back"
            } else {
                "Cancel"
            }
            .into(),
            message: Some(message(Message::Cancel(self.visit))),
        })
    }
    pub(super) fn title(&self) -> &'static str {
        match self.stage {
            Stage::Listening | Stage::Invite(_) => "Connect with your phone",
            Stage::Connecting(_) => "Connecting to the server",
            _ => "Sign in with your phone",
        }
    }
    pub(super) fn body(&self, scale: f32) -> Element<'_, DomainMessage> {
        let mut form = column![].spacing(14.0 * scale);
        let size = 24.0 * scale;
        let picture = |qr: &Badge| {
            let edge = Length::Fixed(qr.edge(scale));
            image(qr.handle.clone())
                .width(edge)
                .height(edge)
                .filter_method(image::FilterMethod::Nearest)
        };
        match &self.stage {
            Stage::Listening => {
                form = form.push(text("Preparing an invite…").size(size))
            }
            Stage::Invite(qr) => {
                form = form.push(text("Scan this with Ferrex on a phone on the same network. Choose the server to share with this TV.").size(size))
                    .push(picture(qr));
            }
            Stage::Connecting(_) => {
                form = form.push(
                    text("Checking the server sent from your phone…")
                        .size(size),
                )
            }
            Stage::Requesting => {
                form = form.push(text("Requesting a sign-in code…").size(size))
            }
            Stage::Approval(code, qr) => {
                form = form.push(text("Scan with Ferrex or enter this code on your phone. Check the device name and approve to keep this TV signed in.").size(size));
                if let Some(qr) = qr {
                    form = form.push(picture(qr));
                }
                form = form.push(
                    text(format!("{}  {}", &code[..4], &code[4..]))
                        .size(48.0 * scale),
                );
            }
            Stage::Finishing => {
                form = form.push(text("Finishing sign-in…").size(size))
            }
            Stage::Error(reason) => {
                form = form.push(text(reason.as_str()).size(size))
            }
        }
        form.into()
    }
}

pub(super) fn allowed(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && !state.is_authenticated
        && !state.endpoint.draining()
        && !super::lifecycle_screen(state)
        && !server_editing(state)
        && matches!(
            state.connection.state(),
            Some(
                ConnectionState::SignedOut { .. }
                    | ConnectionState::LoginExpired { .. }
            )
        )
        && matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::PreAuthLogin { loading: false, .. }
                | AuthenticationFlow::SelectingUser { .. }
        )
}

fn invite(state: &mut State) -> DomainUpdateResult {
    if !state.interface_mode.is_tenfoot()
        || state.is_authenticated
        || state.endpoint.draining()
        || super::server_lookup(state).is_some()
    {
        return DomainUpdateResult::task(Task::none());
    }
    let opened_picker = !server_editing(state);
    let (opened, picker) = crate::connection::open_picker(state);
    if !opened {
        return picker;
    }
    if opened_picker {
        state.domains.ui.state.tenfoot_shell.access.server =
            Some(super::ServerDraft {
                value: state.selected_endpoint.clone(),
                visit: Uuid::new_v4(),
                lookup: None,
            });
    }
    state.endpoint.error = None;
    let (tx, mut stop) = oneshot::channel();
    let mut session = Session::new(Stage::Listening);
    let visit = session.visit;
    session.opened_picker = opened_picker;
    session.stop = Some(tx);
    *slot(state) = Some(Box::new(session));
    let task = Task::run(
        iced::stream::channel(2, async move |mut output| {
            let listen = async {
                let listener = SetupListener::start().await
                    .map_err(|_| "Cannot open a phone invite. Check the TV network or enter the server address.")?;
                let link = listener
                    .invite()
                    .to_link()
                    .map_err(|_| "Cannot prepare this invite.")?;
                output
                    .send(Message::Invite(visit, link))
                    .await
                    .map_err(|_| "Closed")?;
                let request = listener.next_request().await.map_err(
                    |_| "The invite expired. Start again on the TV.",
                )?;
                listener.stop();
                let _ = request.report(SetupUpdate::Connecting).await;
                let link = request.link().to_owned();
                let destination =
                    if ferrex_connect::discovery::is_directory_connection_link(
                        &link,
                    ) {
                        ferrex_connect::NativeConnection::resolve_link(link)
                            .await
                            .and_then(|d| d.to_link())
                            .ok()
                            .and_then(|raw| {
                                ApiClient::normalize_profile(&raw).ok()
                            })
                    } else {
                        ApiClient::normalize_profile(&link).ok()
                    };
                if let Some(destination) = destination {
                    output
                        .send(Message::Received(
                            visit,
                            Arc::new(request),
                            destination,
                        ))
                        .await
                        .map_err(|_| "Closed")?;
                } else {
                    let reason = "Cannot use this server link. Share it again or enter the address.";
                    let _ = request
                        .report(SetupUpdate::Failed {
                            message: reason.to_owned(),
                        })
                        .await;
                    return Err(reason);
                }
                Ok::<(), &'static str>(())
            };
            tokio::select! {
                _ = &mut stop => (),
                result = listen => {
                    if let Err(reason) = result { let _ = output.send(Message::Failed(visit, reason)).await; }
                }
            }
        }),
        message,
    );
    DomainUpdateResult::with_events(
        Task::batch([picker.task, task]),
        picker.events,
    )
}

fn login(
    state: &mut State,
    request: Option<Arc<SetupRequest>>,
) -> Task<DomainMessage> {
    let service = state.domains.auth.state.auth_service.clone();
    let name = state.remote.proposed_name().to_owned();
    let mut session = Session::new(Stage::Requesting);
    let visit = session.visit;
    let (control, login, mut updates) = television::channel();
    session.control = Some(control);
    *slot(state) = Some(Box::new(session));
    Task::run(
        iced::stream::channel(3, async move |mut output| {
            let mut request = request;
            let future = service.sign_in_with_phone(name, login);
            tokio::pin!(future);
            let answer = loop {
                tokio::select! {
                    result = &mut future => break result,
                    Some(step) = updates.recv() => {
                        let link = step.link();
                        if output.send(Message::Status(visit, step)).await.is_err() { return; }
                        if let Some(authorize) = link && let Some(peer) = request.take() {
                            let _ = peer.report(SetupUpdate::SignIn { authorize }).await;
                        }
                    }
                }
            };
            if let Some(peer) = request {
                // A recovered creation can already be approved. No new code
                // was needed, so this may still own the setup stream.
                let update = if answer.is_ok() {
                    SetupUpdate::SignedIn
                } else {
                    SetupUpdate::Failed {
                        message:
                            "Could not sign in. Check the TV and try again."
                                .into(),
                    }
                };
                let _ = peer.report(update).await;
            }
            let _ = output
                .send(Message::Complete(visit, Box::new(answer)))
                .await;
        }),
        message,
    )
}

fn report(
    peer: Option<Arc<SetupRequest>>,
    update: SetupUpdate,
) -> Task<DomainMessage> {
    if let Some(peer) = peer {
        return Task::perform(
            async move {
                let _ = peer.report(update).await;
            },
            |_| DomainMessage::NoOp,
        );
    }
    Task::none()
}

fn error(state: &mut State, reason: String) -> Task<DomainMessage> {
    let Some(active) = slot(state).as_mut() else {
        return Task::none();
    };
    let peer = active.request.take();
    active.stage = Stage::Error(reason.clone());
    active.stop.take();
    active.control.take();
    if let Some(server) =
        state.domains.ui.state.tenfoot_shell.access.server.as_mut()
    {
        server.lookup = None;
    }
    report(peer, SetupUpdate::Failed { message: reason })
}

pub(super) fn update(state: &mut State, event: Message) -> DomainUpdateResult {
    let idle = || DomainUpdateResult::task(Task::none());
    let task = match event {
        Message::SetUp if current(state).is_none() => return invite(state),
        Message::SignIn if current(state).is_none() && allowed(state) => {
            login(state, None)
        }
        Message::SetUp | Message::SignIn => return idle(),
        other => {
            let Some(session) = slot(state).as_mut() else {
                return idle();
            };
            match other {
                Message::Cancel(id) if id == session.visit => {
                    if session
                        .control
                        .as_ref()
                        .is_some_and(|control| !control.cancel())
                    {
                        return idle();
                    }
                    let opened = session.opened_picker;
                    let peer = session.request.take();
                    *slot(state) = None;
                    if let Some(server) = state
                        .domains
                        .ui
                        .state
                        .tenfoot_shell
                        .access
                        .server
                        .as_mut()
                    {
                        server.lookup = None;
                    }
                    let task = report(
                        peer,
                        SetupUpdate::Failed {
                            message: "Cancelled on the TV.".into(),
                        },
                    );
                    if opened && server_editing(state) {
                        let cancel =
                            super::update(state, super::Message::CloseServer);
                        return DomainUpdateResult::with_events(
                            Task::batch([task, cancel.task]),
                            cancel.events,
                        );
                    }
                    task
                }
                Message::Invite(id, link)
                    if id == session.visit
                        && matches!(session.stage, Stage::Listening) =>
                {
                    if let Some(image) = qr(&link) {
                        session.stage = Stage::Invite(image);
                        Task::none()
                    } else {
                        error(state, "Cannot display this invite. Enter the address instead.".into())
                    }
                }
                Message::Received(id, peer, destination)
                    if id == session.visit
                        && matches!(session.stage, Stage::Invite(_)) =>
                {
                    session.stop.take();
                    session.request = Some(peer);
                    session.stage = Stage::Connecting(destination.clone());
                    if ApiClient::normalize_profile(&state.selected_endpoint)
                        .ok()
                        .as_ref()
                        == Some(&destination)
                    {
                        return super::update(
                            state,
                            super::Message::CloseServer,
                        );
                    }
                    let Some(picker) = state.connection.picker_token() else {
                        return DomainUpdateResult::task(error(
                            state,
                            "Server selection ended.".into(),
                        ));
                    };
                    let Some(server) = state
                        .domains
                        .ui
                        .state
                        .tenfoot_shell
                        .access
                        .server
                        .as_mut()
                    else {
                        return DomainUpdateResult::task(error(
                            state,
                            "Server selection ended.".into(),
                        ));
                    };
                    server.lookup = Some(id);
                    Task::done(DomainMessage::Endpoint(
                        crate::endpoint::Message::SelectForPicker {
                            destination,
                            picker,
                            request: id,
                        },
                    ))
                }
                Message::Failed(id, reason) if id == session.visit => {
                    error(state, reason.into())
                }
                Message::Status(id, step)
                    if id == session.visit && session.control.is_some() =>
                {
                    session.stage = match step {
                        Progress::Finishing => Stage::Finishing,
                        Progress::Code { ref code, .. }
                            if code.len() == 8 && code.is_ascii() =>
                        {
                            Stage::Approval(
                                code.clone(),
                                step.link().as_deref().and_then(qr),
                            )
                        }
                        _ => return idle(),
                    };
                    Task::none()
                }
                Message::Complete(id, result)
                    if id == session.visit && session.control.is_some() =>
                {
                    match *result {
                        Ok(auth) => {
                            *slot(state) = None;
                            // Enter the existing remembered-device completion path, including
                            // any required PIN verification before publishing player access.
                            state.domains.auth.state.auth_flow = AuthenticationFlow::PreAuthLogin {
                                username: String::new(),
                                password: ferrex_player_auth::security::secure_credential::SecureCredential::new(String::new()),
                                show_password: false, remember_device: true, error: None, loading: true,
                            };
                            return super::update_auth(
                                state,
                                super::AuthMessage::AuthResult(Ok(auth)),
                            );
                        }
                        Err(reason) => error(state, reason.to_string()),
                    }
                }
                _ => return idle(),
            }
        }
    };
    DomainUpdateResult::task(task)
}

/// Transfer just the pending phone connection to precisely the server it
/// selected. No invitable listener or account challenge crosses an epoch.
pub fn transfer(old: &mut State, replacement: &mut State, destination: &str) {
    if let Some(active) = slot(old).take()
        && matches!(&active.stage, Stage::Connecting(chosen) if chosen == destination)
        && active.request.is_some()
        && active.control.is_none()
    {
        *slot(replacement) = Some(active);
    }
}

/// Server choice remains with the connection lifecycle. Only start the
/// second half after it has checked for a remembered account.
pub fn advance(state: &mut State) -> Option<Task<DomainMessage>> {
    let active = current(state)?;
    if !state.interface_mode.is_tenfoot() {
        *slot(state) = None;
        return None;
    }
    let Stage::Connecting(chosen) = &active.stage else {
        if state.is_authenticated
            || state.endpoint.draining()
            || (active.control.is_some() && !allowed(state))
            || (active.stop.is_some() && !server_editing(state))
        {
            *slot(state) = None;
            super::synchronize(state);
        }
        return None;
    };
    if state.endpoint.draining() {
        return None;
    }
    if server_editing(state) {
        if state.endpoint.error.is_some() {
            return Some(error(state, "Could not select the server.".into()));
        }
        return None;
    }
    if ApiClient::normalize_profile(&state.selected_endpoint)
        .ok()
        .as_ref()
        != Some(chosen)
    {
        *slot(state) = None;
        super::synchronize(state);
        return None;
    }
    if matches!(
        state.connection.state(),
        Some(ConnectionState::Connecting { .. })
    ) {
        return None;
    }
    if state.is_authenticated
        && matches!(
            state.connection.state(),
            Some(ConnectionState::Ready { .. })
        )
    {
        let peer = slot(state).take().and_then(|s| s.request);
        return Some(report(peer, SetupUpdate::SignedIn));
    }
    if allowed(state) {
        let peer = slot(state).take().and_then(|s| s.request);
        let task = login(state, peer);
        super::synchronize(state);
        return Some(task);
    }
    if crate::domains::auth::update::lifecycle_screen(state)
        || matches!(
            state.domains.auth.state.auth_flow,
            AuthenticationFlow::FirstRunSetup { .. }
        )
    {
        return Some(error(
            state,
            "Cannot start sign-in on the selected server.".into(),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_qr_module_gets_whole_pixels_even_for_a_long_invite() {
        for bytes in [92, 249, 411, 1024] {
            let badge = qr(&"a".repeat(bytes)).unwrap();
            for scale in [2.0 / 3.0, 1.0, 4.0 / 3.0, 2.0] {
                let pitch = badge.edge(scale) / badge.modules as f32;
                assert_eq!(pitch.fract(), 0.0);
                assert!(pitch >= 3.0);
            }
        }
        assert!(qr(&"a".repeat(4096)).is_none());
    }
}
