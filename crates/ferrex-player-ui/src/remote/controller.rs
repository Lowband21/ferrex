//! Roster-only controller. Every target belongs to one explicit press.
use super::*;
use crate::domains::ui::theme;
use ferrex_remote_core::controller::IntentWait;
use ferrex_remote_core::devices::{
    DeviceOperation, DeviceRoute, DeviceSession, device_controls,
};
use iced::{Element, Length, widget::container};

mod devices;

#[derive(Debug, Default)]
pub(super) struct Controller {
    pub open: bool,
    pub staged: Option<(Item, From)>,
    pub followed: Option<SessionId>,
    pub operation: Option<(Uuid, Intent, Status)>,
    waits: BTreeMap<Uuid, (Intent, IntentWait, Instant)>,
    pub offline: bool,
    inspect: Option<DeviceKey>,
    selected_screen: Option<DeviceKey>,
    confirm_route: Option<DeviceRoute>,
    replacement: Option<(Uuid, DeviceSession)>,
    pub queue_open: bool,
    pub queue_offset: Option<u32>,
    last_lineup_read: Option<(channel_playback::QueueTarget, Instant)>,
    pub names: BTreeMap<String, String>,
    pub notice: Option<String>,
    header_return: Option<&'static str>,
}
impl Owner {
    pub fn proposed_name(&self) -> &str {
        &self.proposed_name
    }
    pub fn device_name_draft<'a>(
        &'a self,
        id: &str,
        fallback: &'a str,
    ) -> &'a str {
        self.controller
            .names
            .get(id)
            .map(String::as_str)
            .unwrap_or(fallback)
    }
}
fn device_name(device: &Device) -> String {
    device
        .display_name
        .as_ref()
        .unwrap_or(&device.state.name)
        .as_str()
        .to_owned()
}
fn failure(reason: &FailedReason) -> String {
    match reason {
        FailedReason::DeviceOffline => "This device is offline.".into(),
        FailedReason::NotAccepting => {
            "Open Ferrex on this device to play here.".into()
        }
        FailedReason::NotCapable => "This device cannot play this item.".into(),
        FailedReason::SessionGone => "This session has ended.".into(),
        FailedReason::ItemMismatch => "The item changed.".into(),
        FailedReason::Timeout => "Playback could not finish in time.".into(),
        FailedReason::Superseded => "Playback request cancelled.".into(),
        FailedReason::LoadFailed { detail } => detail.as_str().to_owned(),
    }
}
fn current(state: &State) -> Option<(&Device, &Session)> {
    let devices = &state.remote.roster.as_ref()?.devices;
    let followed = state
        .remote
        .controller
        .followed
        .or_else(|| state.remote.state.session.as_ref().map(|s| s.id));
    devices
        .iter()
        .filter_map(|d| {
            d.state
                .session
                .as_ref()
                .filter(|s| {
                    d.presence != Presence::Offline
                        && s.role == Role::Leader
                        && followed.is_none_or(|id| id == s.id)
                })
                .map(|s| (d, s))
        })
        .max_by_key(|(_, s)| s.owner_rev)
}
pub fn followed_session(state: &State) -> Option<&Session> {
    current(state).map(|(_, session)| session)
}
pub fn is_open(state: &State) -> bool {
    state.remote.controller.open
}
/// Match the measured modal's scene and rotate held controller input only
/// on structural transitions, never on a new timestamp or health update.
pub(crate) fn scene(state: &State) -> &'static str {
    if !is_open(state) {
        "remote-closed"
    } else if party::is_open(state) {
        party::scene(state)
    } else if confirming(state) {
        "remote-replace"
    } else if queue_is_open(state) {
        "remote-queue"
    } else {
        "remote-controller"
    }
}

pub(crate) fn confirming(state: &State) -> bool {
    state.remote.controller.confirm_route.is_some()
        || matches!(
            state.remote.controller.operation,
            Some((_, _, Status::Confirm { .. }))
        )
}

fn card_id(key: DeviceKey) -> iced::widget::Id {
    iced::widget::Id::from(format!("remote-card:{}", key.client_device_id))
}

pub(super) fn member_card_id(id: Uuid) -> iced::widget::Id {
    iced::widget::Id::from(format!("party-member-card:{id}"))
}

pub(crate) fn card_ids(
    state: &State,
) -> impl Iterator<Item = iced::widget::Id> + '_ {
    let people = party::is_open(state);
    state
        .remote
        .roster
        .iter()
        .filter(move |_| !people)
        .flat_map(|r| r.devices.iter().map(|d| card_id(d.key)))
        .chain(
            party::view(state)
                .current
                .iter()
                .filter(move |_| people)
                .flat_map(|r| r.members.iter().map(|m| member_card_id(m.id))),
        )
}

fn selectable_group(state: &State, device: &Device) -> bool {
    // When this player is a member, keep playback controls in its room.
    // Moving a different one of our screens must not release this player.
    device.presence == Presence::Online
        && device.group().is_some_and(|g| {
            party::view(state)
                .current
                .as_ref()
                .is_none_or(|room| room.room == g.room)
        })
}

pub(super) fn routed(state: &mut State, device: DeviceKey) {
    if state
        .remote
        .you
        .is_some_and(|me| me.account_id == device.account_id)
    {
        state.remote.controller.selected_screen = Some(device);
    }
}

fn selected_device(state: &State) -> Option<&Device> {
    let devices = &state.remote.roster.as_ref()?.devices;
    if let Some(key) = state.remote.controller.selected_screen
        && let Some(screen) = devices
            .iter()
            .find(|d| d.key == key && selectable_group(state, d))
    {
        return Some(screen);
    }
    if let Some(room) = &party::view(state).current {
        return devices.iter().find(|d| {
            Some(d.key) == state.remote.you
                && d.group().is_some_and(|g| g.room == room.room)
        });
    }
    if state.remote.controller.followed.is_none()
        && let Some(local) = state.remote.state.session.as_ref()
    {
        let (device, reported) = current(state)?;
        return (Some(device.key) == state.remote.you
            && DeviceSession::from(local) == DeviceSession::from(reported))
        .then_some(device);
    }
    current(state).map(|(d, _)| d).or_else(|| {
        devices
            .iter()
            .filter(|d| d.group().is_some() && d.presence == Presence::Online)
            .max_by_key(|d| d.group().is_some_and(|g| g.host))
    })
}

fn busy(state: &State) -> bool {
    let v = party::view(state);
    v.joining
        || v.routing.is_some()
        || v.reconnecting
        || matches!(
            state.remote.controller.operation,
            Some((
                _,
                Intent::Move { .. } | Intent::Play { .. },
                Status::Accepted | Status::Confirm { .. }
            ))
        )
}

fn request_route(
    state: &mut State,
    route: DeviceRoute,
    confirmed: bool,
) -> Task<DomainMessage> {
    if busy(state) || state.remote.controller.staged.is_some() {
        return Task::none();
    }
    let live = state
        .remote
        .you
        .zip(state.remote.roster.as_ref())
        .is_some_and(|(you, roster)| {
            roster
                .devices
                .iter()
                .find(|d| d.key == route.to)
                .is_some_and(|target| {
                    device_controls(you, selected_device(state), target, false)
                        .allows(&route)
                })
        });
    if !live {
        state.remote.controller.notice =
            Some("Playback changed. Choose a device again.".into());
    } else if !confirmed && route.replacing.is_some() {
        state.remote.controller.confirm_route = Some(route);
    } else {
        state.remote.controller.notice = None;
        state.remote.controller.operation = None;
        return party::route(state, route);
    }
    Task::none()
}

/// Escape and controller Back return to the previous surface. An explicit
/// close still exits the entire picker. A pending admission keeps its own
/// cancellation path.
pub(crate) fn back_message(state: &State) -> Message {
    if confirming(state) {
        Message::CloseController
    } else if party::is_open(state) && !party::admitting(state) {
        Message::Party(Box::new(party::Input::Back))
    } else if queue_is_open(state) {
        Message::CloseQueue
    } else {
        Message::CloseController
    }
}

pub fn queue_is_open(state: &State) -> bool {
    state.remote.controller.queue_open
        && !current(state).is_some_and(|(_, s)| s.control_only)
}
/// Header entries retain their native or couch focus when the modal closes.
pub fn open_from_header(state: &mut State) -> Task<DomainMessage> {
    let task = update(state, Message::OpenController);
    state.remote.controller.header_return = Some("remote-open");
    task
}
pub fn play_on_from_header(
    state: &mut State,
    item: Item,
    from: From,
) -> Task<DomainMessage> {
    let task = update(state, Message::PlayOn { item, from });
    state.remote.controller.header_return = Some("remote-play-on");
    task
}
fn msg(message: Message) -> DomainMessage {
    DomainMessage::Remote(message)
}
fn submit(state: &mut State, intent: Intent) {
    let id = Uuid::new_v4();
    state.remote.controller.replacement = None;
    if matches!(intent, Intent::Move { .. } | Intent::Play { .. }) {
        state.remote.controller.selected_screen = None;
    }
    let now = Instant::now();
    let us = state.remote.us(now);
    if state.remote.controller.waits.len() >= 64 {
        return;
    }
    if let Intent::Move { session, .. } = &intent {
        state.remote.controller.followed = Some(*session)
    }
    if matches!(
        intent,
        Intent::Play {
            mode: Mode::Now,
            ..
        }
    ) {
        state.remote.controller.followed = None;
    }
    state
        .remote
        .controller
        .waits
        .insert(id, (intent.clone(), IntentWait::new(&intent, us), now));
    state.remote.controller.operation =
        Some((id, intent.clone(), Status::Accepted));
    state.remote.send(ClientFrame::Intent { id, intent });
}
pub(super) fn status(state: &mut State, id: Uuid, status: Status) {
    let Some((intent, wait, _)) =
        state.remote.controller.waits.get(&id).cloned()
    else {
        return;
    };
    let Some(controller) = state.remote.you else {
        return;
    };
    let now = state.remote.us(Instant::now());
    if let Some(outcome) = wait.consume(
        &mut state.remote.state,
        IntentKey { controller, id },
        now,
        Some(&status),
    ) {
        state.remote.controller.waits.remove(&id);
        if state
            .remote
            .controller
            .operation
            .as_ref()
            .is_some_and(|(current, _, _)| *current == id)
        {
            if outcome == IntentOutcome::Done
                && matches!(
                    intent,
                    Intent::Play {
                        mode: Mode::Now,
                        ..
                    }
                )
            {
                state.remote.controller.followed =
                    Some(play_session(IntentKey { controller, id }));
            }
            state.remote.controller.operation =
                Some((id, intent, outcome.into()));
        }
        state.remote.publish();
    } else if state
        .remote
        .controller
        .operation
        .as_ref()
        .is_some_and(|(current, _, _)| *current == id)
    {
        if let Status::Confirm { replacing } = &status
            && state
                .remote
                .controller
                .replacement
                .is_none_or(|(key, _)| key != id)
            && let Intent::Play { to, .. } | Intent::Move { to, .. } = &intent
            && let Some(session) = state
                .remote
                .roster
                .as_ref()
                .and_then(|r| {
                    r.devices.iter().find(|d| {
                        d.key == *to && d.presence == Presence::Online
                    })
                })
                .and_then(|d| d.state.session.as_ref())
                .filter(|s| s.id == *replacing)
        {
            state.remote.controller.replacement = Some((id, session.into()));
        }
        state.remote.controller.operation = Some((id, intent, status));
    }
}
/// Only an open lineup needs the owner's cursor. Repeated deliveries can
/// have identical media IDs, so the push alone cannot move the highlight.
pub(super) fn refresh_lineup(
    state: &mut State,
    opening: bool,
) -> Task<DomainMessage> {
    if !queue_is_open(state)
        || (!opening
            && (!is_open(state)
                || !state.remote.linked
                || party::is_open(state)))
    {
        return Task::none();
    }
    let Some(target) = followed_session(state)
        .and_then(channel_playback::QueueTarget::for_session)
    else {
        state.remote.controller.last_lineup_read = None;
        return Task::none();
    };
    let now = Instant::now();
    let last = state.remote.controller.last_lineup_read;
    if !opening
        && last.is_some_and(|(old, at)| {
            old == target
                && now.saturating_duration_since(at) < Duration::from_secs(5)
        })
    {
        return Task::none();
    }
    if last.is_none_or(|(old, _)| old != target) {
        state.remote.controller.queue_offset = None;
    }
    state.remote.controller.last_lineup_read = Some((target, now));
    channel_playback::refresh_queue(state, target, opening)
}
pub(super) fn needs_tick(state: &State) -> bool {
    queue_is_open(state) || !state.remote.controller.waits.is_empty()
}

pub(super) fn tick(state: &mut State) {
    let now = Instant::now();
    let us = state.remote.us(now);
    let ids = state
        .remote
        .controller
        .waits
        .keys()
        .copied()
        .collect::<Vec<_>>();
    for id in ids {
        let (intent, mut wait, sent) =
            state.remote.controller.waits[&id].clone();
        let target = match &intent {
            Intent::Play { to, .. } | Intent::Move { to, .. } => Some(*to),
            _ => None,
        };
        if state.remote.roster.as_ref().is_some_and(|r| {
            r.devices.iter().any(|d| {
                Some(d.key) == target
                    && d.state.session.as_ref().is_some_and(|s| {
                        s.rendering == Rendering::Loading
                            && match &intent {
                                Intent::Play { item, .. } => s.item == *item,
                                Intent::Move { session, .. } => {
                                    s.id == *session
                                }
                                _ => false,
                            }
                    })
            })
        }) {
            wait.loading(us);
        }
        if wait.expired(us) {
            status(
                state,
                id,
                Status::Failed {
                    reason: FailedReason::Timeout,
                },
            );
            continue;
        }
        state.remote.controller.waits.get_mut(&id).unwrap().1 = wait;
        if state.remote.linked
            && now.saturating_duration_since(sent) >= Duration::from_secs(1)
        {
            state.remote.controller.waits.get_mut(&id).unwrap().2 = now;
            state.remote.send(ClientFrame::Intent { id, intent });
        }
    }
}
pub(super) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::OpenController => {
            party::open_controller(state);
            state.remote.controller.inspect = None;
            state.remote.controller.confirm_route = None;
            if state.domains.player.state.current_media_id.is_some()
                && !busy(state)
            {
                state.remote.controller.selected_screen = None;
                state.remote.controller.followed = None;
            }
            state.domains.ui.state.tenfoot_shell.header_focus = None;
            state.remote.controller.open = true;
            state.remote.controller.staged = None;
            state.remote.controller.header_return = None;
        }
        Message::CloseController => {
            if state.remote.controller.confirm_route.take().is_some() {
                return Task::none();
            }
            if !party::is_open(state) && confirming(state) {
                return update(state, Message::CancelIntent);
            }
            if party::is_open(state)
                && party::active(state)
                && party::admitting(state)
            {
                return party::update(state, party::Input::Back);
            }
            if party::close_controller(state) {
                return Task::none();
            }
            state.remote.controller.open = false;
            state.remote.controller.queue_open = false;
            if let Some(target) = state.remote.controller.header_return.take() {
                if state.interface_mode.is_tenfoot() && target == "remote-open"
                {
                    state.domains.ui.state.tenfoot_shell.header_focus = Some(
                        crate::domains::ui::shell_ui::tenfoot::HeaderTarget::NowPlaying,
                    );
                } else {
                    return iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::focus(
                            iced::widget::Id::from(target),
                        ),
                    );
                }
            }
        }
        Message::OpenQueue => {
            if current(state).is_some_and(|(_, s)| s.control_only) {
                return Task::none();
            }
            state.remote.controller.queue_open = true;
            state.remote.controller.queue_offset = None;
            return refresh_lineup(state, true);
        }
        Message::CloseQueue => state.remote.controller.queue_open = false,
        Message::QueuePage(offset) => {
            state.remote.controller.queue_offset = Some(offset)
        }
        Message::QueueJump(key) => {
            if let Some((to, session)) =
                current(state).map(|(d, s)| (d.key, s.clone()))
                && !session.control_only
                && session.channel.is_none()
            {
                let queue = crate::domains::player::followed_queue::projection(
                    state,
                    &session,
                    session.timeline.position_us,
                    state.remote.controller.queue_offset,
                );
                if let Some(entry) = queue
                    .entries
                    .iter()
                    .find(|entry| entry.item.key == key && !entry.locked)
                    && let Some(media) = &entry.item.media_id
                {
                    submit(
                        state,
                        Intent::Play {
                            to,
                            item: Item {
                                id: media.0,
                                kind: Kind::Video,
                            },
                            from: From::Start,
                            mode: Mode::Now,
                            replace: false,
                        },
                    );
                    state.remote.controller.queue_open = false;
                }
            }
        }
        Message::PlayOn { item, from } => {
            party::hide(state);
            state.remote.controller.confirm_route = None;
            state.remote.controller.inspect = None;
            state.remote.controller.header_return = None;
            state.remote.controller.staged = Some((item, from));
            state.remote.controller.open = true;
        }
        Message::ChooseDevice(to) => {
            let Some((item, _)) = &state.remote.controller.staged else {
                return Task::none();
            };
            let valid = state.remote.roster.as_ref().is_some_and(|r| {
                r.devices.iter().any(|d| {
                    d.key == to
                        && d.presence == Presence::Online
                        && d.state.accepts_remote_start
                        && d.group().is_none()
                        && d.caps.supports(item.kind)
                        && d.state
                            .session
                            .as_ref()
                            .is_none_or(|s| !s.control_only)
                })
            });
            if !valid {
                state.remote.controller.notice =
                    Some("This device is no longer available.".into());
            } else if let Some((item, from)) =
                state.remote.controller.staged.take()
            {
                submit(
                    state,
                    Intent::Play {
                        to,
                        item,
                        from,
                        mode: Mode::Now,
                        replace: false,
                    },
                );
            }
        }
        Message::Route(route) => return request_route(state, route, false),
        Message::ConfirmRoute => {
            if let Some(route) = state.remote.controller.confirm_route.take() {
                return request_route(state, route, true);
            }
        }
        Message::InspectDevice(key) => {
            let c = &mut state.remote.controller;
            c.inspect = (c.inspect != Some(key)).then_some(key);
        }
        Message::MoveTo { to, expected } => {
            if busy(state) {
                return Task::none();
            }
            if let Some(from) = selected_device(state)
                && let Some(session) = &from.state.session
                && DeviceSession::from(session) == expected
                && let Some(you) = state.remote.you
                && let Some(dest) = state
                    .remote
                    .roster
                    .as_ref()
                    .and_then(|r| r.devices.iter().find(|d| d.key == to))
                && device_controls(you, Some(from), dest, false).transfer
                    == Some(expected.id)
            {
                state.remote.controller.notice = None;
                submit(
                    state,
                    Intent::Move {
                        session: expected.id,
                        to,
                        replace: false,
                    },
                );
            } else {
                state.remote.controller.notice =
                    Some("Playback changed. Choose a device again.".into());
            }
        }
        Message::SelectScreen(key) if !busy(state) => {
            if let Some(screen) = state.remote.roster.as_ref().and_then(|r| {
                r.devices
                    .iter()
                    .find(|d| d.key == key && selectable_group(state, d))
            }) {
                let followed = screen.state.session.as_ref().map(|s| s.id);
                state.remote.controller.selected_screen = Some(key);
                if !party::active(state) {
                    state.remote.controller.followed = followed;
                }
                state.remote.controller.notice = None;
            }
        }
        Message::FollowSession(session) => {
            state.remote.controller.selected_screen = None;
            state.remote.controller.notice = None;
            state.remote.controller.followed = Some(session)
        }
        Message::SubmitIntent(intent) if !busy(state) => submit(state, intent),
        Message::CancelIntent => {
            if let Some((id, _, _)) = state.remote.controller.operation {
                status(
                    state,
                    id,
                    Status::Failed {
                        reason: FailedReason::Superseded,
                    },
                );
            }
        }
        Message::ConfirmIntent => {
            if let Some((id, mut intent, Status::Confirm { replacing })) =
                state.remote.controller.operation.clone()
            {
                match &mut intent {
                    Intent::Play { to, replace, .. }
                    | Intent::Move { to, replace, .. } => {
                        if !state.remote.roster.as_ref().is_some_and(|r| {
                            r.devices.iter().any(|d| {
                                d.key == *to
                                    && d.presence == Presence::Online
                                    && d.state.session.as_ref().is_some_and(
                                        |s| {
                                            s.id == replacing
                                                && state
                                                    .remote
                                                    .controller
                                                    .replacement
                                                    == Some((id, s.into()))
                                        },
                                    )
                            })
                        }) {
                            return update(state, Message::CancelIntent);
                        }
                        *replace = true;
                    }
                    _ => return Task::none(),
                };
                if let Some((stored, _, sent)) =
                    state.remote.controller.waits.get_mut(&id)
                {
                    *stored = intent.clone();
                    *sent = Instant::now();
                }
                state.remote.controller.operation =
                    Some((id, intent.clone(), Status::Accepted));
                state.remote.send(ClientFrame::Intent { id, intent });
            }
        }
        Message::ToggleOffline => {
            state.remote.controller.offline = !state.remote.controller.offline
        }
        Message::ProposedName(name) => {
            state.remote.proposed_name = name.chars().take(128).collect()
        }
        Message::DeviceNameDraft { id, name } => {
            state
                .remote
                .controller
                .names
                .insert(id, name.chars().take(128).collect());
        }
        Message::SaveDeviceName(id) => {
            let Some(name) = state.remote.controller.names.get(&id).cloned()
            else {
                return Task::none();
            };
            let Ok(device) = Uuid::parse_str(&id) else {
                return Task::none();
            };
            let api = state.companion_api.clone();
            let run = state.remote.run;
            return Task::perform(
                async move {
                    api.rename_device(device, name)
                        .await
                        .map_err(|e| e.to_string())
                },
                move |result| {
                    msg(Message::Transport {
                        run,
                        message: Box::new(Message::DeviceNameSaved {
                            id: id.clone(),
                            result,
                        }),
                    })
                },
            );
        }
        Message::DeviceNameSaved { id, result } => {
            use crate::domains::{
                settings::{SettingsSection, workspace},
                ui::feedback_ui::{FeedbackMessage, ToastNotification},
            };
            if let Ok(name) = &result {
                state.remote.controller.names.insert(id, name.clone());
            }
            let settings = &state.domains.settings;
            if settings.current_section != SettingsSection::Devices {
                // On another page it would look as if that had a new name.
                return result.err().map_or_else(Task::none, |error| {
                    let words = format!("The device keeps its name. {error}");
                    let said = ToastNotification::error(words);
                    let said = FeedbackMessage::ShowToast(said);
                    Task::done(DomainMessage::Ui(said.into()))
                });
            }
            let task = workspace::update(state, workspace::Message::Refresh);
            // The page that asked for it says how it went.
            let page = &mut state.domains.settings.workspace;
            match result {
                Ok(name) => {
                    page.notice = Some(format!("It is called {name} now."));
                }
                Err(error) => page.error = Some(error),
            }
            return task.task;
        }
        _ => {}
    }
    Task::none()
}
fn title(state: &State, item: &Item) -> String {
    known_title(state, item).unwrap_or_else(|| match item.kind {
        Kind::Video => "Video".into(),
        Kind::Audio => "Audio".into(),
    })
}

fn known_title(state: &State, item: &Item) -> Option<String> {
    if item.kind == Kind::Audio {
        return None;
    }
    let player = &state.domains.player.state;
    if player
        .current_media_id
        .is_some_and(|id| *id.as_uuid() == item.id)
        && let Some(title) =
            player.display_title().filter(|s| !s.trim().is_empty())
    {
        return Some(title.to_owned());
    }
    for id in [
        MediaID::Movie(MovieID(item.id)),
        MediaID::Episode(EpisodeID(item.id)),
    ] {
        if let Ok(media) = state.domains.ui.state.repo_accessor.get(&id) {
            return Some(match media {
                Media::Movie(m) => m.title.as_str().to_owned(),
                Media::Episode(e) => format!(
                    "{} · S{:02} E{:02}",
                    e.details.name, e.season_number, e.episode_number
                ),
                _ => continue,
            });
        }
    }
    None
}
pub fn wrap<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
    window: iced::window::Id,
) -> Element<'a, DomainMessage> {
    if !state.is_authenticated
        || !(state.windows.is_player_overlay_window(window)
            || state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                == Some(window))
    {
        return content;
    }
    if !state.remote.controller.open {
        return party::indicator(state, content);
    }
    if party::is_open(state) {
        return party::panel(state, content);
    }
    if queue_is_open(state)
        && let Some((_, session)) = current(state)
    {
        let position = server_now(state)
            .map(|at| session.timeline.position_at(at))
            .unwrap_or(session.timeline.position_us);
        let queue = crate::domains::player::followed_queue::projection(
            state,
            session,
            position,
            state.remote.controller.queue_offset,
        );
        let lineup = crate::domains::player::followed_queue::panel(
            state,
            &queue,
            msg(Message::CloseQueue),
            msg(Message::OpenQueue),
            |offset| msg(Message::QueuePage(offset)),
            |key| msg(Message::QueueJump(key)),
        );
        return controller_surface(state, lineup);
    }
    devices::panel(state, content)
}

// The video is composited behind Iced. Replacing the controls alone leaves
// an unpainted window transparent, even for a modal with exclusive input.
fn controller_surface<'a>(
    state: &'a State,
    panel: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let panel = if state.interface_mode.is_tenfoot() {
        panel
    } else {
        let sizes = &state.domains.ui.state.size_provider;
        let surfaces =
            crate::infra::design_tokens::SurfaceTokens::from_sizes(sizes);
        let border = if state.window_size.height < sizes.scale(360.) {
            sizes.spacing.sm
        } else {
            sizes.spacing.lg
        };
        let dialog = container(panel)
            .width(sizes.scale(720.))
            .max_height((state.window_size.height - border * 2.).max(1.))
            .style(theme::resolved_modal_style(surfaces));
        container(dialog)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(sizes.spacing.md.min(border))
            .style(theme::resolved_modal_backdrop(surfaces))
            .into()
    };
    crate::domains::ui::shell_ui::remote_scope::controller_scope(state, panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn disconnected_cancel_and_original_deadline_survive_late_welcome_and_status()
     {
        for cancel in [false, true] {
            for loading in [false, true] {
                let mut state =
                    State::new("http://127.0.0.1:9/remote-controller".into());
                let you = DeviceKey {
                    account_id: Uuid::new_v4(),
                    client_device_id: Uuid::new_v4(),
                };
                state.remote.you = Some(you);
                state.remote.linked = true;
                submit(
                    &mut state,
                    Intent::Move {
                        session: SessionId(Uuid::new_v4()),
                        to: DeviceKey {
                            client_device_id: Uuid::new_v4(),
                            ..you
                        },
                        replace: false,
                    },
                );
                let id = state.remote.controller.operation.as_ref().unwrap().0;
                if loading {
                    state
                        .remote
                        .controller
                        .waits
                        .get_mut(&id)
                        .unwrap()
                        .1
                        .loading(1);
                }
                drop(crate::remote::update(&mut state, Message::Disconnected));
                while state.remote.rx.lock().await.try_recv().is_ok() {}
                let reason = if cancel {
                    drop(update(&mut state, Message::CancelIntent));
                    FailedReason::Superseded
                } else {
                    state.remote.clock_start = Instant::now()
                        - Duration::from_secs(if loading { 46 } else { 21 });
                    tick(&mut state);
                    FailedReason::Timeout
                };
                assert!(state.remote.controller.waits.is_empty());
                let expected = Status::Failed { reason };
                assert_eq!(
                    state.remote.controller.operation.as_ref().unwrap().2,
                    expected
                );
                assert!(state.remote.state.last_intents.iter().any(
                    |receipt| receipt.intent
                        == IntentKey {
                            controller: you,
                            id
                        }
                        && Status::from(receipt.outcome.clone()) == expected
                ));
                drop(crate::remote::update(&mut state, Message::Connected));
                drop(crate::remote::update(
                    &mut state,
                    Message::Wire {
                        frame: ServerFrame::Welcome {
                            you,
                            boot_id: Uuid::new_v4(),
                            server_us: 0,
                            party_version: None,
                        },
                        received: Instant::now(),
                    },
                ));
                status(&mut state, id, Status::Done);
                tick(&mut state);
                assert!(state.remote.controller.waits.is_empty());
                assert_eq!(
                    state.remote.controller.operation.as_ref().unwrap().2,
                    expected
                );
                while let Ok(frame) = state.remote.rx.lock().await.try_recv() {
                    assert!(
                        !matches!(frame,ClientFrame::Intent{id:sent,..} if sent==id),
                        "a consumed disconnected wait must never resend"
                    );
                }
            }
        }
    }
}
