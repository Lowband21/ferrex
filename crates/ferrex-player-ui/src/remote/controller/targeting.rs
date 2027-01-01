//! One control target for Devices and the compact Now Playing bar. Picking
//! another playback never changes the decoder, queue or room membership.
use super::*;
use ferrex_remote_core::{
    devices::{
        GroupAction, PlaybackChoice, PlaybackSourceId as Source, group_control,
        playback_choices,
    },
    party::PartyRequest,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    Devices,
    Bar,
}

#[derive(Clone, Debug)]
pub enum PlaybackInput {
    Open(Picker),
    Close,
    Dismiss(Source),
    Here {
        attempt: u64,
    },
    Pick {
        picker: Picker,
        id: Source,
        source: DeviceKey,
    },
    SelectSeat {
        id: Source,
        screen: DeviceKey,
    },
    Command {
        device: DeviceKey,
        expected: DeviceSession,
        action: Action,
    },
    Group {
        device: DeviceKey,
        action: GroupAction,
        request: Box<PartyRequest>,
    },
}

#[derive(Default, Debug)]
pub(super) struct Target {
    pin: Option<Source>,
    // An ordinary queue can change decoders between tracks. Never route
    // a control to another session while its own output is reopening.
    missing: Option<Instant>,
    pub(super) open: Option<Picker>,
    /// Acknowledgement and roster can be delivered in either order.
    moved: Option<(DeviceKey, Option<Uuid>, Instant)>,
}

pub(super) fn choices(state: &State) -> &[PlaybackChoice] {
    if state.remote.roster.is_none() {
        return &[];
    }
    &state.remote.controller.sources
}

/// Resolve a seat through the same deduplicated roster used by the menu.
/// A stale owner report can still mention a session without controlling it.
pub(super) fn source_id(state: &State, key: DeviceKey) -> Option<Source> {
    choices(state)
        .iter()
        .find(|entry| entry.devices.contains(&key))
        .map(|entry| entry.id)
}

pub(super) fn seat(state: &State, key: DeviceKey) -> Option<&Device> {
    let me = state.remote.you?;
    if me.account_id != key.account_id {
        return None;
    }
    state
        .remote
        .roster
        .as_ref()?
        .devices
        .iter()
        .find(|d| d.key == key && d.presence != Presence::Offline)
}

fn output<'a>(state: &'a State, entry: &PlaybackChoice) -> Option<&'a Device> {
    let explicit = state
        .remote
        .controller
        .selected_screen
        .filter(|key| entry.devices.contains(key))
        .and_then(|key| seat(state, key))
        .filter(|d| d.presence == Presence::Online);
    explicit.or_else(|| seat(state, entry.source))
}

pub(super) fn selected_device(state: &State) -> Option<&Device> {
    let me = state.remote.you?;
    let ctl = &state.remote.controller;
    let choices = choices(state);
    if let Some(key) = ctl.target.pin {
        return output(state, choices.iter().find(|c| c.id == key)?);
    }
    // During admission, don't substitute an unrelated session if the
    // device roster has not caught up with the local room or decoder.
    if let Some(room) = &party::view(state).current {
        let here = seat(state, me)?;
        return here
            .group()
            .is_some_and(|g| g.room == room.room)
            .then_some(here);
    }
    if let Some(session) = ctl.followed
        && let Some(entry) =
            choices.iter().find(|c| c.id == Source::Session { session })
    {
        return output(state, entry);
    }
    if let Some(local) = state.remote.state.session.as_ref() {
        let here = seat(state, me)?;
        let reported = here.state.session.as_ref()?;
        return (here.group().is_none()
            && reported.role == Role::Leader
            && DeviceSession::from(local) == DeviceSession::from(reported))
        .then_some(here);
    }
    output(state, choices.first()?)
}

pub(super) fn choose(state: &mut State, id: Source, screen: DeviceKey) {
    let c = &mut state.remote.controller;
    c.target = Target {
        pin: Some(id),
        ..Target::default()
    };
    c.selected_screen = Some(screen);
    c.followed = match id {
        Source::Session { session } => Some(session),
        Source::Group { .. } => None,
    };
    c.notice = None;
    c.queue_offset = None;
    c.queue_open = false;
    c.last_lineup_read = None;
    c.inspect = None;
}

pub(super) fn clear(state: &mut State) {
    let c = &mut state.remote.controller;
    c.target = Default::default();
    c.followed = None;
    c.selected_screen = None;
    c.queue_offset = None;
    c.queue_open = false;
    c.last_lineup_read = None;
}

pub(super) fn routed(state: &mut State, key: DeviceKey, room: Option<Uuid>) {
    if !state
        .remote
        .you
        .is_some_and(|me| me.account_id == key.account_id)
    {
        return;
    }
    if let Some(id) = arrival(state, key, room) {
        choose(state, id, key);
    } else {
        state.remote.controller.target.moved =
            Some((key, room, Instant::now()));
    }
}

fn arrival(
    state: &State,
    key: DeviceKey,
    room: Option<Uuid>,
) -> Option<Source> {
    let device = seat(state, key)?;
    if device.presence != Presence::Online {
        return None;
    }
    let group = device.group()?;
    room.is_none_or(|expected| group.room == expected)
        .then_some(Source::Group { room: group.room })
}

pub(super) fn refresh(state: &mut State) {
    // Group and sort once per roster revision. The playback bar can be
    // drawn at video frame rate even with the device picker closed.
    state.remote.controller.sources = state
        .remote
        .you
        .zip(state.remote.roster.as_ref())
        .map(|(you, r)| playback_choices(you, &r.devices))
        .unwrap_or_default();
    // A different screen may publish a roster revision between the
    // acknowledgement and the arrival of the selected destination.
    if let Some(pending @ (key, expected, since)) =
        state.remote.controller.target.moved.take()
        && since.elapsed() < std::time::Duration::from_secs(4)
    {
        if let Some(id) = arrival(state, key, expected) {
            choose(state, id, key);
        } else {
            state.remote.controller.target.moved = Some(pending);
        }
    }
    let pin = state.remote.controller.target.pin;
    let held = matches!(pin, Some(Source::Session { .. }))
        && state
            .remote
            .controller
            .selected_screen
            .is_some_and(|screen| {
                seat(state, screen).is_some()
                    && source_id(state, screen).is_none()
            })
        && !choices(state).iter().any(|choice| Some(choice.id) == pin);
    if held {
        let target = &mut state.remote.controller.target;
        target.open = None;
        target.missing.get_or_insert_with(Instant::now);
        expire(state);
        return;
    }
    state.remote.controller.target.missing = None;
    let c = &state.remote.controller;
    if c.target.pin.is_none() && c.target.open.is_none() {
        return;
    }
    let all = choices(state);
    if c.target
        .pin
        .is_some_and(|id| all.iter().all(|c| c.id != id))
    {
        // During promotion a solo leader can disappear one revision
        // before the new room arrives. Keep only the pending route.
        let pending = state.remote.controller.target.moved;
        clear(state);
        state.remote.controller.target.moved = pending;
        if pending.is_none() && is_open(state) {
            state.remote.controller.notice =
                Some("The previous session ended.".into());
        }
    } else if c.target.open.is_some_and(|p| !multiple(state, p)) {
        state.remote.controller.target.open = None;
    }
}

/// Keep an idle controller asleep until a selected output's grace period
/// ends. A roster with no subsequent changes must also release the pin.
pub(super) fn deadline(state: &State) -> Option<Instant> {
    state
        .remote
        .controller
        .target
        .missing
        .map(|since| since + Duration::from_secs(4))
}

pub(super) fn expire(state: &mut State) {
    if deadline(state).is_some_and(|until| Instant::now() >= until) {
        let pending = state.remote.controller.target.moved;
        clear(state);
        state.remote.controller.target.moved = pending;
        if pending.is_none() && is_open(state) {
            state.remote.controller.notice =
                Some("The previous session ended.".into());
        }
    }
}

pub(super) fn hide(state: &mut State) -> bool {
    state.remote.controller.target.open.take().is_some()
}

pub(super) fn pinned(state: &State) -> bool {
    state.remote.controller.target.pin.is_some()
}

fn trigger(picker: Picker) -> &'static str {
    match picker {
        Picker::Bar => "playing-switch",
        Picker::Devices => "remote-switch",
    }
}

fn restore_focus(picker: Picker) -> Task<DomainMessage> {
    iced::advanced::widget::operate(
        iced::advanced::widget::operation::focusable::focus(
            iced::widget::Id::from(trigger(picker)),
        ),
    )
}

fn changed(state: &mut State) {
    state.remote.controller.notice =
        Some("Playback changed. Choose a device again.".into());
}

pub(super) fn apply(
    state: &mut State,
    input: PlaybackInput,
) -> Task<DomainMessage> {
    use PlaybackInput::*;
    if matches!(input, Close) {
        return state
            .remote
            .controller
            .target
            .open
            .take()
            .map(restore_focus)
            .unwrap_or_else(Task::none);
    }
    // Dismissing a remote control changes only the local presentation.
    // This is useful even after a disconnect. A queued press must not
    // hide a more recent choice or close the Devices dialog.
    if let Dismiss(id) = &input {
        if !is_open(state) && state.remote.controller.target.pin == Some(*id) {
            clear(state);
        }
        return Task::none();
    }
    if busy(state)
        || confirming(state)
        || state.remote.controller.staged.is_some()
        || !state.remote.linked
        || !state.is_authenticated
        || party::is_open(state)
    {
        hide(state);
        return Task::none();
    }
    match input {
        Open(where_) => {
            if (where_ == Picker::Devices) == is_open(state)
                && multiple(state, where_)
            {
                state.remote.controller.target.open = Some(where_);
            }
        }
        Here { attempt } => {
            if state.remote.controller.target.open != Some(Picker::Bar) {
                return Task::none();
            }
            hide(state);
            if local_attempt(state, Picker::Bar) == Some(attempt) {
                clear(state);
            } else {
                changed(state);
            }
            return restore_focus(Picker::Bar);
        }
        Pick { picker, id, source } => {
            if state.remote.controller.target.open != Some(picker) {
                return Task::none();
            }
            hide(state);
            if choices(state)
                .iter()
                .any(|c| c.id == id && c.devices.contains(&source))
            {
                choose(state, id, source);
            } else {
                changed(state);
            }
            return restore_focus(picker);
        }
        SelectSeat { id, screen } => {
            if is_open(state)
                && seat(state, screen).is_some_and(|d| {
                    d.presence == Presence::Online
                        && source_id(state, d.key) == Some(id)
                })
            {
                choose(state, id, screen);
            } else {
                changed(state);
            }
        }
        Command {
            device,
            expected,
            action,
        } => {
            if selected_device(state).is_some_and(|d| {
                d.key == device
                    && d.presence == Presence::Online
                    && d.group().is_none()
                    && d.state.session.as_ref().is_some_and(|s| {
                        s.role == Role::Leader
                            && DeviceSession::from(s) == expected
                            && s.rendering.steady()
                    })
            }) {
                submit(
                    state,
                    Intent::Control {
                        session: expected.id,
                        action,
                    },
                );
            } else {
                changed(state);
            }
        }
        Group {
            device,
            action,
            request,
        } => {
            if selected_device(state)
                .filter(|d| d.key == device && d.presence == Presence::Online)
                .and_then(|d| group_control(d, action))
                .as_ref()
                == Some(request.as_ref())
            {
                return party::group_control(state, *request);
            }
            changed(state);
        }
        Close | Dismiss(_) => {}
    }
    Task::none()
}

pub(super) fn details(state: &State, device: &Device) -> String {
    if let Some(group) = device.group() {
        return group
            .title
            .as_ref()
            .map(|t| t.as_str().to_owned())
            .unwrap_or_else(|| "Playback group".into());
    }
    let Some(session) = device.state.session.as_ref() else {
        return "Playback".into();
    };
    if session.control_only {
        // The other device's item is a per-playback token. It must
        // never be resolved through this account's video catalog.
        if state.remote.you == Some(device.key)
            && crate::domains::ui::catalog::remote_item(state)
                .is_some_and(|live| live.id == session.item.id)
            && let Some(name) = state
                .domains
                .player
                .state
                .display_title()
                .filter(|name| !name.trim().is_empty())
        {
            return name.to_owned();
        }
        return match session.item.kind {
            Kind::Audio => "Audio",
            Kind::Video => "Video",
        }
        .into();
    }
    if let Some(channel) = &session.channel {
        return channel.title.as_str().to_owned();
    }
    title(state, &session.item)
}

/// Distinguish simultaneous players, including two copies of the same
/// track. Use the timeline already sent for this device or group.
pub(super) fn choice_line(state: &State, d: &Device) -> String {
    if d.presence == Presence::Reconnecting {
        return "Reconnecting…".into();
    }
    let name = details(state, d);
    let (status, time) = if let Some(group) = d.group() {
        (
            if group.playing { "Playing" } else { "Paused" },
            group.transport.as_ref().map(|t| t.timeline),
        )
    } else if let Some(s) = &d.state.session {
        let status = match s.rendering {
            Rendering::Loading => "Opening",
            Rendering::Buffering => "Buffering",
            Rendering::Playing => "Playing",
            Rendering::Paused => "Paused",
        };
        (status, Some(s.timeline))
    } else {
        return name;
    };
    if let Some(t) = time {
        let at =
            server_now(state).map_or(t.position_us, |now| t.position_at(now));
        format!("{status} · {} · {name}", devices::clock(at / 1_000_000))
    } else {
        format!("{status} · {name}")
    }
}

fn tell(input: PlaybackInput) -> DomainMessage {
    msg(Message::Playback(input))
}

// Live TV and downloaded media can have local controls without a
// remotely addressable session. Keep those controls in the bar's
// selector. They never create a roster entry or an Add/Move target.
fn local_attempt(state: &State, picker: Picker) -> Option<u64> {
    if picker != Picker::Bar
        || !state.is_authenticated
        || state.endpoint.draining()
        || !crate::domains::ui::playback_ui::background::browsing(state)
        || party::view(state).current.is_some()
    {
        return None;
    }
    let you = state.remote.you?;
    let p = &state.domains.player.state;
    (p.has_internal_session()
        && !choices(state).iter().any(|c| c.devices.contains(&you)))
    .then_some(p.playback_attempt)
}

fn multiple(state: &State, picker: Picker) -> bool {
    let count = choices(state).len();
    count > 1 || (count == 1 && local_attempt(state, picker).is_some())
}

pub(crate) fn switcher<'a>(
    state: &State,
    picker: Picker,
) -> Option<Element<'a, DomainMessage>> {
    use ferrex_player_kit::{Icon, action, item, menu, popup};
    if state.interface_mode.is_tenfoot() || !multiple(state, picker) {
        return None;
    }
    let all = choices(state);
    let here = state.remote.you?;
    let local = local_attempt(state, picker);
    let compact = picker == Picker::Bar;
    let selected = if local.is_some() {
        state
            .remote
            .controller
            .target
            .pin
            .filter(|id| all.iter().any(|choice| choice.id == *id))
    } else {
        Some(source_id(state, selected_device(state)?.key)?)
    };
    let entry = all.iter().find(|v| Some(v.id) == selected);
    let k = state.domains.ui.state.size_provider.kit();
    let name = entry.map_or("This device", |c| c.name.as_str());
    let title = if compact {
        format!("Switch playback · {name}")
    } else {
        name.to_owned()
    };
    let trigger = action(&k, title)
        .quiet()
        .id(trigger(picker))
        .on_press_maybe(
            (!busy(state) && state.remote.linked && !confirming(state))
                .then(|| tell(PlaybackInput::Open(picker))),
        );
    let trigger = if compact {
        trigger.only_icon(Icon::ChevronDown)
    } else {
        trigger.icon(Icon::ChevronDown)
    };
    let inner = (state.remote.controller.target.open == Some(picker)
        && is_open(state) != compact)
        .then(|| {
            let personal = local.map(|attempt| {
                item(&k, "This device")
                    .icon(Icon::Play)
                    .remark("Local playback")
                    .selected(selected.is_none())
                    .id("playback-source-local")
                    .on_press(tell(PlaybackInput::Here { attempt }))
            });
            let lines = all.iter().filter_map(|choice| {
                let d = seat(state, choice.source)?;
                let glyph = if d.group().is_some() {
                    Icon::Users
                } else {
                    devices::device_type(d).0
                };
                let label = if choice.devices.contains(&here) {
                    format!("This device · {}", choice.name)
                } else {
                    choice.name.clone()
                };
                let detail = choice_line(state, d);
                Some(
                    item(&k, label)
                        .icon(glyph)
                        .remark(detail)
                        .selected(selected == Some(choice.id))
                        .id(format!(
                            "playback-source-{}",
                            d.key.client_device_id
                        ))
                        .on_press(tell(PlaybackInput::Pick {
                            picker,
                            id: choice.id,
                            source: d.key,
                        })),
                )
            });
            menu(&k, personal.into_iter().chain(lines))
                .width(330.)
                .into()
        });
    let focus = entry.map_or_else(
        || "playback-source-local".to_owned(),
        |e| format!("playback-source-{}", e.source.client_device_id),
    );
    Some(
        popup(&k, trigger, inner, tell(PlaybackInput::Close))
            .initial_focus(focus)
            .into(),
    )
}

pub(super) fn group_action(
    device: &Device,
    action: GroupAction,
) -> Option<Message> {
    let request = group_control(device, action.clone())?;
    Some(Message::Playback(PlaybackInput::Group {
        device: device.key,
        action,
        request: Box::new(request),
    }))
}

pub(super) fn direct(
    device: &Device,
    session: &Session,
    action: Action,
) -> Message {
    Message::Playback(PlaybackInput::Command {
        device: device.key,
        expected: session.into(),
        action,
    })
}

/// Keep the compact surface in its existing position. Merely signing in on
/// another screen never inserts a new strip into Home.
pub(crate) fn remote_strip<'a>(
    state: &State,
) -> Option<Element<'a, DomainMessage>> {
    use ferrex_player_kit::{Icon, Ink, action, entry, panel, tone};
    use iced::{Alignment, Length, widget::row};
    if state.interface_mode.is_tenfoot()
        || !state.is_authenticated
        || state.endpoint.draining()
    {
        return None;
    }
    let you = state.remote.you?;
    let ctl = &state.remote.controller;
    let pin = ctl.target.pin?;
    let dismiss = || {
        // Only remote controls need a way to disappear on an idle desktop.
        // Never replace a local Stop, or make a new Home control on sign-in.
        (state.domains.player.state.idle()
            || !state.remote.linked
            || state.remote.roster.is_none()
            || ctl.target.missing.is_some())
        .then(|| {
            let k = state.domains.ui.state.size_provider.kit();
            action(&k, "Hide remote controls")
                .only_icon(Icon::X)
                .quiet()
                .id("playing-remote-hide")
                .on_press(tell(PlaybackInput::Dismiss(pin)))
        })
    };
    // Keep the remote target visible until it returns or actually expires.
    // Falling through to the ordinary bar would turn the same Play button
    // into a local command during the gap between two decoders.
    if ctl.selected_screen != Some(you)
        && (ctl.target.missing.is_some() || state.remote.roster.is_none())
    {
        let k = state.domains.ui.state.size_provider.kit();
        let identity = entry(&k, "Reconnecting…")
            .first()
            .detail("Waiting for the selected device", Ink::Soft)
            .id("playing-devices")
            .on_press(msg(Message::OpenController));
        let devices = action(&k, "Devices")
            .only_icon(Icon::Cast)
            .quiet()
            .id("playing-remote-devices")
            .on_press(msg(Message::OpenController));
        let line =
            row![identity, devices, dismiss()].align_y(Alignment::Center);
        return Some(
            panel(line)
                .height(Length::Shrink)
                .padding(iced::Padding::ZERO.right(k.px(12.)))
                .edge(ferrex_player_kit::paint::Side::Top, tone::seam_strong())
                .into(),
        );
    }
    let source = selected_device(state)?;
    let entry_id = source_id(state, source.key)?;
    if pin != entry_id {
        return None;
    }
    let all = choices(state);
    let selected = all.iter().find(|entry| entry.id == entry_id)?;
    if selected.devices.contains(&you) {
        return None;
    }
    // A local decoder can also drop out of the roster briefly. The
    // remote control stays put. Only the selector depends on the count.
    let selector = switcher(state, Picker::Bar);
    let k = state.domains.ui.state.size_provider.kit();
    let playing = source.group().map(|g| g.playing).unwrap_or_else(|| {
        source
            .state
            .session
            .as_ref()
            .is_some_and(|s| s.rendering == Rendering::Playing)
    });
    let name = if source.presence == Presence::Reconnecting {
        "Reconnecting"
    } else if playing {
        "Playing"
    } else {
        "Paused"
    };
    let identity = entry(&k, details(state, source))
        .first()
        .detail(format!("{name} on {}", selected.name), Ink::Soft)
        .id("playing-devices")
        .on_press(msg(Message::OpenController));
    let mut line = row![identity, selector]
        .spacing(k.px(5.))
        .align_y(Alignment::Center);
    let ready = source.presence == Presence::Online
        && !busy(state)
        && !confirming(state)
        && state.remote.linked;
    let toggle = if source.group().is_some() {
        group_action(
            source,
            if playing {
                GroupAction::Pause
            } else {
                GroupAction::Play
            },
        )
    } else {
        source
            .state
            .session
            .as_ref()
            .filter(|s| s.rendering.steady())
            .map(|s| {
                direct(
                    source,
                    s,
                    if playing { Action::Pause } else { Action::Play },
                )
            })
    };
    if let Some(toggle) = toggle {
        let (word, glyph) = if playing {
            ("Pause", Icon::Pause)
        } else {
            ("Play", Icon::Play)
        };
        line = line.push(
            action(&k, format!("{word} on {}", selected.name))
                .only_icon(glyph)
                .lead()
                .id("playing-remote-toggle")
                .on_press_maybe(ready.then(|| msg(toggle))),
        );
    }
    line = line.push(
        action(&k, "Devices")
            .only_icon(Icon::Cast)
            .quiet()
            .id("playing-remote-devices")
            .on_press(msg(Message::OpenController)),
    );
    if let Some(hide) = dismiss() {
        line = line.push(hide);
    }
    let panel = panel(line)
        .height(Length::Shrink)
        .padding(iced::Padding::ZERO.right(k.px(12.)))
        .edge(ferrex_player_kit::paint::Side::Top, tone::seam_strong());
    Some(panel.into())
}
