//! Roster-only controller. Every target belongs to one explicit press.
use super::*;
use crate::common::ui_utils::icon_text;
use crate::domains::ui::{
    theme,
    views::components::primitives::{
        ControlRole, form_scrollbar, labelled_action, text_action,
    },
};
use ferrex_remote_core::controller::IntentWait;
use iced::{
    Alignment, Element, Length,
    widget::{Space, button, column, container, row, scrollable, text},
};
use lucide_icons::Icon;

#[derive(Debug, Default)]
pub(super) struct Controller {
    pub open: bool,
    pub staged: Option<(Item, From)>,
    pub followed: Option<SessionId>,
    pub operation: Option<(Uuid, Intent, Status)>,
    waits: BTreeMap<Uuid, (Intent, IntentWait, Instant)>,
    pub offline: bool,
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
fn action<'a>(
    state: &State,
    label: impl Into<String>,
    message: Message,
    id: impl Into<iced::advanced::widget::Id>,
) -> Element<'a, DomainMessage> {
    let message = msg(message);
    if !state.interface_mode.is_tenfoot() {
        return text_action(
            &state.domains.ui.state.size_provider,
            label.into(),
            id,
            Some(message),
            ControlRole::Secondary,
        );
    }
    crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
        button(text(label.into()))
            .padding([10, 16])
            .on_press(message.clone()),
        message,
        1.0,
        id,
    )
}
fn device_name(device: &Device) -> String {
    device
        .display_name
        .as_ref()
        .unwrap_or(&device.state.name)
        .as_str()
        .to_owned()
}
fn platform(value: &Text) -> &'static str {
    match value.as_str() {
        "android-phone" => "Phone",
        "android-tv" => "TV",
        "ios" => "iPhone",
        _ => "Desktop",
    }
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
                    s.role == Role::Leader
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
    } else if queue_is_open(state) {
        "remote-queue"
    } else {
        "remote-controller"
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
            state.domains.ui.state.tenfoot_shell.header_focus = None;
            state.remote.controller.open = true;
            state.remote.controller.staged = None;
            state.remote.controller.header_return = None;
        }
        Message::CloseController => {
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
            state.remote.controller.header_return = None;
            state.remote.controller.staged = Some((item, from));
            state.remote.controller.open = true;
        }
        Message::ChooseDevice(to) => {
            if let Some((item, from)) = state.remote.controller.staged.take() {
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
            } else if let Some((_, session)) =
                current(state).filter(|(_, s)| !s.control_only)
            {
                submit(
                    state,
                    Intent::Move {
                        session: session.id,
                        to,
                        replace: false,
                    },
                );
            }
        }
        Message::FollowSession(session) => {
            state.remote.controller.followed = Some(session)
        }
        Message::SubmitIntent(intent) => submit(state, intent),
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
            if let Some((id, mut intent, Status::Confirm { .. })) =
                state.remote.controller.operation.clone()
            {
                match &mut intent {
                    Intent::Play { replace, .. }
                    | Intent::Move { replace, .. } => *replace = true,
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
            state.remote.controller.notice = Some(match result {
                Ok(name) => {
                    state.remote.controller.names.insert(id, name.clone());
                    format!("Device renamed to {name}.")
                }
                Err(error) => format!("Could not rename device: {error}"),
            });
            return Task::batch([
                crate::domains::settings::update::update_settings(state,crate::domains::settings::messages::SettingsMessage::RefreshDevices).task,
                crate::domains::settings::workspace::update(state,crate::domains::settings::workspace::Message::Refresh).task,
            ]);
        }
        _ => {}
    }
    Task::none()
}
fn title(state: &State, item: &Item) -> String {
    for id in [
        MediaID::Movie(MovieID(item.id)),
        MediaID::Episode(EpisodeID(item.id)),
    ] {
        if let Ok(media) = state.domains.ui.state.repo_accessor.get(&id) {
            return match media {
                Media::Movie(m) => m.title.as_str().to_owned(),
                Media::Episode(e) => format!(
                    "{} · S{:02} E{:02}",
                    e.details.name, e.season_number, e.episode_number
                ),
                _ => "Video".into(),
            };
        }
    }
    "Video".into()
}
fn status_line(state: &State, device: &Device) -> String {
    let status = match device.presence {
        Presence::Reconnecting => "Reconnecting…".into(),
        Presence::Offline => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let days = device
                .last_seen_unix_ms
                .map(|at| now.saturating_sub(at) / 86_400_000)
                .unwrap_or(0);
            if days > 0 {
                format!("Offline · last seen {days} d ago")
            } else {
                "Offline".into()
            }
        }
        Presence::Online if !device.state.accepts_remote_start => {
            "Open Ferrex on this device to play here".into()
        }
        Presence::Online if !device.caps.video => {
            "This device cannot play video".into()
        }
        _ => device
            .state
            .session
            .as_ref()
            .map(|s| {
                if s.control_only {
                    "Catalog playback".into()
                } else {
                    format!("Playing {}", title(state, &s.item))
                }
            })
            .unwrap_or("Ready".into()),
    };
    format!("{} · {status}", platform(&device.platform))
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
    if queue_is_open(state) {
        if let Some((_, session)) = current(state) {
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
    }
    let sizes = &state.domains.ui.state.size_provider;
    let desktop = !state.interface_mode.is_tenfoot();
    let stack_actions = desktop && state.window_size.width < sizes.scale(520.);
    let compact = stack_actions
        || (desktop && state.window_size.height < sizes.scale(320.));
    let inset = if compact {
        sizes.spacing.sm
    } else {
        sizes.spacing.lg
    };
    let body_size = if desktop { sizes.font.body } else { 16. };
    let title_label = text(if state.remote.controller.staged.is_some() {
        "Play on…"
    } else {
        "Now Playing"
    });
    let header = row![
        if desktop {
            title_label
                .size(if compact {
                    sizes.font.subtitle
                } else {
                    sizes.font.title
                })
                .font(iced::Font {
                    weight: iced::font::Weight::Semibold,
                    ..iced::Font::with_name("Inter")
                })
                .width(Length::Fill)
        } else {
            title_label.size(24)
        },
        Space::new().width(if desktop {
            Length::Shrink
        } else {
            Length::Fill
        }),
        action(state, "Close", Message::CloseController, "remote-close")
    ]
    .align_y(Alignment::Center);
    let (mut panel, pinned) = if desktop {
        (column![].spacing(sizes.spacing.md), Some(header))
    } else {
        (column![header].spacing(16), None)
    };
    if state.remote.controller.staged.is_none()
        && !current(state).is_some_and(|(_, s)| s.control_only)
    {
        panel = panel.push(action(
            state,
            if party::active(state) {
                "Return to watch party"
            } else {
                "Watch party"
            },
            Message::Party(Box::new(party::Input::Open)),
            "party-open",
        ));
    }
    if let Some((device, session)) = current(state) {
        panel = panel.push(
            text(format!(
                "{} · {}",
                if session.control_only {
                    "Catalog playback".into()
                } else {
                    title(state, &session.item)
                },
                device_name(device)
            ))
            .size(if desktop { sizes.font.subtitle } else { 20. }),
        );
        if let Some(channel) = &session.channel {
            panel = panel.push(
                text(format!("Channel · {}", channel.title.as_str()))
                    .size(body_size),
            );
        }
        let position = server_now(state)
            .map(|at| session.timeline.position_at(at))
            .unwrap_or(session.timeline.position_us)
            / 1_000_000;
        panel = panel.push(
            text(format!("{}:{:02}", position / 60, position % 60))
                .size(body_size),
        );
        if !session.control_only {
            panel = panel.push(action(
                state,
                if session.channel.is_some() {
                    "Channel lineup"
                } else {
                    "Up next"
                },
                Message::OpenQueue,
                "remote-up-next",
            ));
        } else {
            panel = panel.push(
                text("Playback stays on the current device.").size(body_size),
            );
        }
        let playback = row![
            action(
                state,
                "Back 10 s",
                Message::SubmitIntent(Intent::Control {
                    session: session.id,
                    action: Action::Seek {
                        item: session.item.id,
                        us: position.saturating_sub(10) * 1_000_000
                    }
                }),
                "remote-back"
            ),
            action(
                state,
                if session.rendering == Rendering::Playing {
                    "Pause"
                } else {
                    "Play"
                },
                Message::SubmitIntent(Intent::Control {
                    session: session.id,
                    action: if session.rendering == Rendering::Playing {
                        Action::Pause
                    } else {
                        Action::Play
                    }
                }),
                "remote-toggle"
            ),
            action(
                state,
                "Forward 30 s",
                Message::SubmitIntent(Intent::Control {
                    session: session.id,
                    action: Action::Seek {
                        item: session.item.id,
                        us: (position + 30) * 1_000_000
                    }
                }),
                "remote-forward"
            ),
        ]
        .spacing(8);
        panel = if desktop {
            panel.push(playback.wrap())
        } else {
            panel.push(playback)
        };
    }
    if let Some((_, intent, status)) = &state.remote.controller.operation {
        let target = match intent {
            Intent::Play { to, .. } | Intent::Move { to, .. } => state
                .remote
                .roster
                .as_ref()
                .and_then(|r| r.devices.iter().find(|d| d.key == *to)),
            _ => None,
        };
        match status {
            Status::Accepted => {
                panel = panel
                    .push(
                        text(
                            target
                                .map(|d| {
                                    if d.state.session.as_ref().is_some_and(
                                        |s| s.rendering != Rendering::Loading,
                                    ) {
                                        "Syncing…".into()
                                    } else {
                                        format!(
                                            "Preparing on {}…",
                                            device_name(d)
                                        )
                                    }
                                })
                                .unwrap_or("Updating playback…".into()),
                        )
                        .size(body_size),
                    )
                    .push(action(
                        state,
                        "Cancel",
                        Message::CancelIntent,
                        "remote-cancel",
                    ));
            }
            Status::Confirm { .. } => {
                let replacing = target
                    .and_then(|d| d.state.session.as_ref())
                    .map(|s| title(state, &s.item))
                    .unwrap_or("another session".into());
                panel = panel
                    .push(
                        text(format!(
                            "Replace {replacing} on {}?",
                            target.map(device_name).unwrap_or("device".into())
                        ))
                        .size(body_size),
                    )
                    .push(
                        row![
                            action(
                                state,
                                "Replace",
                                Message::ConfirmIntent,
                                "remote-confirm"
                            ),
                            action(
                                state,
                                "Cancel",
                                Message::CancelIntent,
                                "remote-cancel"
                            )
                        ]
                        .spacing(8),
                    );
            }
            Status::Failed { reason } => {
                panel = panel.push(text(failure(reason)).size(body_size))
            }
            Status::Done => {}
        }
    }
    let followed = current(state).map(|(_, s)| s.id);
    let mut devices = state
        .remote
        .roster
        .as_ref()
        .map(|r| r.devices.to_vec())
        .unwrap_or_default();
    devices.sort_by_key(|d| {
        (
            if Some(d.key) == state.remote.you {
                0
            } else if d.presence == Presence::Online
                && d.state.accepts_remote_start
                && d.caps.video
            {
                1
            } else if d.presence == Presence::Online {
                2
            } else if d.presence == Presence::Reconnecting {
                3
            } else {
                4
            },
            device_name(d).to_lowercase(),
        )
    });
    let count = devices
        .iter()
        .filter(|d| d.presence == Presence::Offline)
        .count();
    let mut offline_started = false;
    for device in &devices {
        if device.presence == Presence::Offline && !offline_started {
            panel = panel.push(action(
                state,
                format!(
                    "Offline ({count}) · {}",
                    if state.remote.controller.offline {
                        "Hide"
                    } else {
                        "Show"
                    }
                ),
                Message::ToggleOffline,
                "remote-offline",
            ));
            offline_started = true;
        }
        if device.presence == Presence::Offline
            && !state.remote.controller.offline
        {
            continue;
        }
        let rendering = device
            .state
            .session
            .as_ref()
            .is_some_and(|s| Some(s.id) == followed)
            && state.remote.controller.staged.is_none();
        let can_transfer = state.remote.controller.staged.is_some()
            || !current(state).is_some_and(|(_, s)| s.control_only);
        let enabled = can_transfer
            && device.presence == Presence::Online
            && device.state.accepts_remote_start
            && device.caps.video
            && !rendering
            && (followed.is_some() || state.remote.controller.staged.is_some());
        let label = if rendering {
            "Playing here"
        } else if state.remote.controller.staged.is_some() {
            "Play here"
        } else if !can_transfer {
            "Unavailable"
        } else if followed.is_some() {
            "Move here"
        } else {
            "Choose a title"
        };
        let choose = enabled.then(|| msg(Message::ChooseDevice(device.key)));
        let id = format!("remote-device:{}", device.key.client_device_id);
        let primary: Element<DomainMessage> = if desktop {
            labelled_action(
                sizes,
                label,
                id,
                choose,
                ControlRole::Primary,
                Length::Fill,
            )
        } else {
            let primary = button(text(label)).padding(12);
            if let Some(command) = choose {
                crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                    primary.on_press(command.clone()),
                    command,
                    1.0,
                    id,
                )
            } else {
                primary.into()
            }
        };
        let name = format!(
            "{}{}",
            device_name(device),
            if Some(device.key) == state.remote.you {
                " · This device"
            } else {
                ""
            }
        );
        let name: Element<DomainMessage> = if desktop {
            // Show truncation explicitly while preserving the complete label
            // for native text operations. Device names stay out of the media cache.
            crate::domains::ui::views::library_surface::card_text::bounded_text(
                None,
                name,
                sizes.font.body_lg,
                2,
                theme::MediaServerTheme::TEXT_PRIMARY,
            )
        } else {
            container(text(name).size(18))
                .max_height(44)
                .clip(true)
                .into()
        };
        let mut details = column![
            name,
            text(status_line(state, device)).size(if desktop {
                sizes.font.caption
            } else {
                14.
            })
        ]
        .spacing(4)
        .width(Length::Fill);
        if let Some(session) = &device.state.session {
            details = details.push(action(
                state,
                "Show playback",
                Message::FollowSession(session.id),
                format!("remote-follow:{}", device.key.client_device_id),
            ));
        }
        let icon = icon_text(match device.platform.as_str() {
            "android-phone" | "ios" => Icon::Smartphone,
            "android-tv" => Icon::Tv,
            _ => Icon::Monitor,
        })
        .size(if desktop { sizes.font.subtitle } else { 20. });
        // Keep an aligned action column when there is room for the name.
        // At large UI scales the button moves below both lines of text.
        let card_contents: Element<DomainMessage> = if stack_actions {
            column![
                row![icon, details]
                    .spacing(sizes.spacing.sm)
                    .align_y(Alignment::Center),
                primary
            ]
            .spacing(sizes.spacing.sm)
            .into()
        } else {
            let width = if desktop { sizes.scale(156.) } else { 140. };
            row![icon, details, container(primary).width(width)]
                .spacing(12)
                .align_y(Alignment::Center)
                .into()
        };
        let card: Element<DomainMessage> = container(card_contents)
            .padding(if compact {
                sizes.spacing.sm
            } else if desktop {
                sizes.spacing.md
            } else {
                16.
            })
            .style(theme::Container::Card.style())
            .into();
        panel = panel.push(if enabled {
            iced::widget::mouse_area(card)
                .on_press(msg(Message::ChooseDevice(device.key)))
                .into()
        } else {
            card
        });
    }
    if devices.is_empty() {
        panel = panel.push(
            text("Open Ferrex on another device to play there.")
                .size(body_size),
        );
    }
    if let Some(notice) = &state.remote.controller.notice {
        panel = panel.push(text(notice).size(body_size));
    }
    let list = scrollable(panel).id("remote-devices-scroll");
    let content = if let Some(header) = pinned {
        let list = list.direction(form_scrollbar(sizes)).height(Length::Shrink);
        container(column![header, list].spacing(inset))
            .padding(inset)
            .into()
    } else {
        container(list)
            .padding(24)
            .max_width(720)
            .height(Length::Fill)
            .into()
    };
    controller_surface(state, content)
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
