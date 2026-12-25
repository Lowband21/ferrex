//! Device picker shared by the desktop and ten-foot players. Only Play on
//! has one action for an entire row. With two choices, every press is explicit.
use super::super::surface::{self, semibold};
use super::*;
use crate::{
    common::ui_utils::icon_text_with_size as icon,
    domains::ui::{
        shell_ui::remote_scope,
        theme::MediaServerTheme as Palette,
        views::{
            components::primitives::{
                ControlRole, PinnedPanel, form_scrollbar,
            },
            library_surface::card_text::{self, Treatment},
        },
    },
    infra::design_tokens::{SizeProvider, SurfaceTokens},
};
use ferrex_remote_core::{devices::DeviceControls, party::PartyHealth};
use iced::{
    Alignment, Border, Color,
    widget::{self, button, column, row, scrollable, text},
};
use lucide_icons::Icon;

type Body<'a> = widget::Column<'a, DomainMessage>;
type View<'a> = Element<'a, DomainMessage>;

struct Layout<'s> {
    sizes: &'s SizeProvider,
    colors: SurfaceTokens,
    couch: bool,
    stack: bool,
    tight: bool,
    width: f32,
    pad: f32,
    gap: f32,
    body: f32,
    small: f32,
    heading: f32,
    text: Color,
    muted: Color,
    focus: Color,
}

impl<'s> Layout<'s> {
    fn new(state: &State, sizes: &'s SizeProvider) -> Self {
        let colors = SurfaceTokens::from_sizes(sizes);
        let couch = state.interface_mode.is_tenfoot();
        let tight = state.window_size.height < sizes.scale(380.)
            || state.window_size.width < sizes.scale(490.);
        let pad = if tight {
            sizes.spacing.sm
        } else if couch {
            sizes.spacing.lg
        } else {
            sizes.scale(20.)
        };
        let width = sizes.scale(if couch { 930. } else { 750. });
        let body = if couch {
            sizes.font.subtitle
        } else {
            sizes.font.body
        };
        Self {
            sizes,
            colors,
            couch,
            stack: (state.window_size.width - pad * 2.).min(width) - pad * 2.
                < body * 32.,
            tight,
            width,
            pad,
            gap: if tight {
                sizes.scale(6.)
            } else {
                sizes.spacing.sm
            },
            body,
            small: if couch {
                sizes.font.body_lg
            } else {
                sizes.font.caption
            },
            heading: if couch {
                sizes.font.display
            } else {
                sizes.font.title
            },
            text: colors.primary(Palette::TEXT_PRIMARY),
            muted: colors.secondary(Palette::TEXT_SECONDARY),
            focus: colors.focus(crate::infra::theme::accent::focus_on_slate(
                theme::design_accent(),
            )),
        }
    }

    fn action<'a>(
        &self,
        glyph: Icon,
        label: impl Into<String>,
        message: Message,
        id: impl Into<widget::Id>,
        role: ControlRole,
    ) -> View<'a> {
        let message = msg(message);
        let size = if self.couch { self.body } else { self.small };
        let content = row![
            icon(glyph, size * 1.12),
            text(label.into()).size(size).font(semibold())
        ]
        .spacing(self.gap * 0.8)
        .align_y(Alignment::Center);
        let control = button(content)
            .padding(if self.tight {
                [size * 0.52, size * 0.6]
            } else {
                [size * 0.67, size * 0.85]
            })
            .on_press(message.clone());
        let (control, ring) =
            surface::control(control, role, self.sizes, self.focus, self.couch);
        surface::action(control, message, id, self.sizes, ring, self.couch)
    }

    fn label<'a>(&self, copy: impl Into<String>) -> View<'a> {
        text(copy.into()).size(self.small).color(self.muted).into()
    }

    fn zone<'a>(&self, content: impl Into<View<'a>>, active: bool) -> View<'a> {
        let color = surface::card_color(self.colors, self.focus, active);
        let edge = if active {
            self.focus.scale_alpha(0.32)
        } else {
            self.colors.border(Palette::BORDER_COLOR).scale_alpha(0.4)
        };
        let radius = self
            .colors
            .card_radius(surface::corner(self.sizes, 12., self.couch));
        container(content.into())
            .width(Length::Fill)
            .padding(if self.tight { self.gap } else { self.gap * 1.5 })
            .style(move |_| container::Style {
                background: Some(color.into()),
                border: Border {
                    color: edge,
                    width: 1.,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn header<'a>(&self, title: &'static str) -> View<'a> {
        let size = if self.tight { self.body } else { self.heading };
        row![
            icon(Icon::Cast, size).color(self.focus),
            text(title).size(size).font(semibold()).width(Length::Fill),
            self.action(
                Icon::X,
                "Close",
                Message::CloseController,
                "remote-close",
                ControlRole::Quiet
            ),
        ]
        .align_y(Alignment::Center)
        .spacing(self.gap * 1.5)
        .into()
    }

    fn hint<'a>(&self, glyph: Icon, copy: impl Into<String>) -> View<'a> {
        row![icon(glyph, self.body).color(self.focus), self.label(copy)]
            .spacing(self.gap)
            .align_y(Alignment::Center)
            .into()
    }

    fn section<'a>(&self, label: &'static str) -> View<'a> {
        container(
            text(label)
                .font(semibold())
                .size(self.small)
                .color(self.muted),
        )
        .padding(iced::Padding::new(0.).top(self.gap))
        .into()
    }
}

fn party_action(input: party::Input) -> Message {
    Message::Party(Box::new(input))
}

fn clock(seconds: u64) -> String {
    if seconds < 3600 {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    }
}

fn device_badge<'a>(ui: &Layout<'_>, device: &Device, tint: Color) -> View<'a> {
    let glyph = device_type(device).0;
    let disk = surface::tint(
        ui.colors.surface(Palette::BACKGROUND_DARK),
        tint,
        if tint == ui.focus { 0.25 } else { 0.13 },
    );
    let radius = surface::corner(ui.sizes, 100., ui.couch);
    container(icon(glyph, ui.body * 1.42).color(tint))
        .center_x(ui.body * 2.65)
        .center_y(ui.body * 2.65)
        .style(move |_| container::Style {
            background: Some(disk.into()),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn playback<'a>(
    state: &'a State,
    ui: &Layout<'_>,
    device: &Device,
) -> Option<View<'a>> {
    let session = device.state.session.as_ref();
    let room = party::view(state).current.as_ref();
    let group = device.group();
    let title = if let Some(room) = room {
        room.media.as_ref().map_or_else(
            || "Choose a title".into(),
            |m| m.title.as_str().to_owned(),
        )
    } else if let Some(group) = group {
        group
            .title
            .as_ref()
            .map_or_else(|| "Between titles".into(), |t| t.as_str().to_owned())
    } else {
        let s = session?;
        if s.control_only {
            "Now playing".into()
        } else if let Some(channel) = &s.channel {
            channel.title.as_str().to_owned()
        } else {
            title(state, &s.item)
        }
    };
    let together = room
        .map(|r| r.members.len())
        .or_else(|| group.map(|g| g.screens as usize));
    let output = match together {
        Some(n) if n > 1 => format!("{n} screens · {}", device_name(device)),
        _ => device_name(device),
    };
    let playing = room
        .map(|r| r.timeline.rate_ppm > 0)
        .or_else(|| group.map(|g| g.playing))
        .unwrap_or_else(|| {
            session.is_some_and(|s| s.rendering == Rendering::Playing)
        });
    let (glyph, label) = if playing {
        (Icon::Pause, "Pause")
    } else {
        (Icon::Play, "Play")
    };
    let showing = room.is_none_or(|r| r.media.is_some())
        && group.is_none_or(|g| g.title.is_some());
    let status = if device.presence == Presence::Reconnecting {
        "Reconnecting…"
    } else if !showing {
        "Ready"
    } else if playing {
        "Playing"
    } else if together.is_some() {
        "Paused"
    } else {
        match session?.rendering {
            Rendering::Loading => "Opening…",
            Rendering::Buffering => "Buffering…",
            _ => "Paused",
        }
    };
    let mut identity = column![
        card_text::styled(
            None,
            title,
            if ui.couch {
                ui.sizes.font.title_lg
            } else {
                ui.sizes.font.subtitle
            },
            2,
            ui.text,
            Treatment::Heading
        ),
        card_text::bounded_text(
            None,
            format!("{status} · {output}"),
            ui.small,
            1,
            ui.muted
        ),
    ]
    .width(Length::Fill)
    .spacing(ui.gap * 0.5);
    let mut actions = row![].spacing(ui.gap).align_y(Alignment::Center);
    let mut available = false;
    let timeline = room
        .map(|r| r.timeline)
        .or_else(|| session.map(|s| s.timeline));
    let position = timeline
        .map(|t| {
            server_now(state).map_or(t.position_us, |at| t.position_at(at))
        })
        .unwrap_or_default();
    let duration = room
        .and_then(|r| r.media.as_ref()?.duration_us)
        .or_else(|| session.and_then(|s| s.duration_us));
    if showing && let Some(end) = duration.filter(|end| *end > 0) {
        identity = identity.push(
            row![
                ui.label(clock(position.min(end) / 1_000_000)),
                widget::progress_bar(
                    0.0..=1.0,
                    (position as f32 / end as f32).min(1.)
                )
                .girth(ui.sizes.scale(4.)),
                ui.label(clock(end / 1_000_000))
            ]
            .spacing(ui.gap)
            .align_y(Alignment::Center),
        );
    }
    if let Some(room) = room {
        if showing && !busy(state) && room.can_control() {
            actions = actions.push(ui.action(
                glyph,
                label,
                party_action(party::Input::Toggle),
                "remote-toggle",
                ControlRole::Primary,
            ));
            available = true;
        }
        if !busy(state) && party::view(state).browsing && room.media.is_some() {
            actions = actions.push(ui.action(
                Icon::MonitorPlay,
                "Watch here",
                party_action(party::Input::Watch),
                "remote-watch",
                ControlRole::Secondary,
            ));
            available = true;
        }
        if room.programme.is_some() {
            actions = actions.push(ui.action(
                Icon::ListVideo,
                "Queue",
                party_action(party::Input::Queue),
                "remote-up-next",
                ControlRole::Secondary,
            ));
            available = true;
        }
    } else if let Some(s) = session.filter(|s| {
        s.rendering.steady()
            && device.presence == Presence::Online
            && showing
            && !busy(state)
    }) {
        let command = |action| {
            Message::SubmitIntent(Intent::Control {
                session: s.id,
                action,
            })
        };
        let seek = |us| {
            command(Action::Seek {
                item: s.item.id,
                us,
            })
        };
        actions = actions
            .push(ui.action(
                Icon::Rewind,
                "10 s",
                seek(position.saturating_sub(10_000_000)),
                "remote-back",
                ControlRole::Quiet,
            ))
            .push(ui.action(
                glyph,
                label,
                command(if playing { Action::Pause } else { Action::Play }),
                "remote-toggle",
                ControlRole::Primary,
            ))
            .push(
                ui.action(
                    Icon::FastForward,
                    "30 s",
                    seek(
                        position
                            .saturating_add(30_000_000)
                            .min(duration.unwrap_or(u64::MAX)),
                    ),
                    "remote-forward",
                    ControlRole::Quiet,
                ),
            );
        available = true;
        if group.is_none() && !s.control_only {
            actions = actions.push(ui.action(
                Icon::ListVideo,
                if s.channel.is_some() {
                    "Lineup"
                } else {
                    "Up next"
                },
                Message::OpenQueue,
                "remote-up-next",
                ControlRole::Secondary,
            ));
        }
    }
    let identity = row![device_badge(ui, device, ui.focus), identity]
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(ui.gap * 1.5);
    let hero: View<'a> = if !available {
        identity.into()
    } else if ui.stack {
        column![identity, actions.wrap()].spacing(ui.gap).into()
    } else {
        row![identity, actions]
            .spacing(ui.gap)
            .align_y(Alignment::Center)
            .into()
    };
    Some(ui.zone(hero, together.is_none()))
}

fn device_type(device: &Device) -> (Icon, &'static str) {
    match device.platform.as_str() {
        "android-phone" => (Icon::Smartphone, "Android phone"),
        "ios" => (Icon::Smartphone, "iPhone or iPad"),
        "android-tv" | "tv" => (Icon::Tv, "TV"),
        "tablet" | "ipad" => (Icon::Tablet, "Tablet"),
        "laptop" => (Icon::Laptop, "Laptop"),
        _ => (Icon::Monitor, "Desktop"),
    }
}

fn status(state: &State, device: &Device, active: bool) -> String {
    let here = Some(device.key) == state.remote.you;
    let platform = if here {
        "This device"
    } else {
        device_type(device).1
    };
    let state_label = match device.presence {
        Presence::Offline => {
            let days = device.last_seen_unix_ms.and_then(|seen| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_millis() as u64;
                Some(now.saturating_sub(seen) / 86_400_000)
            });
            if let Some(days) = days.filter(|d| *d > 0) {
                if days == 1 {
                    "Offline · last seen yesterday".into()
                } else {
                    format!("Offline · last seen {days} days ago")
                }
            } else {
                "Offline".into()
            }
        }
        Presence::Reconnecting => "Reconnecting…".into(),
        Presence::Online => {
            if let Some(g) = device.group() {
                let health = match g.health {
                    PartyHealth::Loading => "Opening…",
                    PartyHealth::Aligning => "Syncing…",
                    PartyHealth::Ready => "In sync",
                    PartyHealth::BestEffort => "Best effort",
                    PartyHealth::Buffering => "Buffering…",
                    PartyHealth::Browsing => "Browsing",
                    PartyHealth::Reconnecting => "Reconnecting…",
                };
                if active {
                    format!("{}{}", if g.host { "Host · " } else { "" }, health)
                } else {
                    format!("Watching together · {health}")
                }
            } else if let Some(s) = &device.state.session {
                let label = match s.rendering {
                    Rendering::Loading => "Opening…",
                    Rendering::Playing => "Playing",
                    Rendering::Paused => "Paused",
                    Rendering::Buffering => "Buffering…",
                };
                if s.control_only || active {
                    label.into()
                } else {
                    format!("{label} · {}", title(state, &s.item))
                }
            } else if !device.caps.video {
                if device.caps.audio {
                    "Audio only".into()
                } else {
                    "Video unavailable".into()
                }
            } else if !device.state.accepts_remote_start {
                if device.platform.as_str() == "ios" {
                    "Join from this device".into()
                } else {
                    "Open Ferrex to play here".into()
                }
            } else {
                "Ready".into()
            }
        }
    };
    format!("{platform} · {state_label}")
}

fn device_row<'a>(
    state: &'a State,
    ui: &Layout<'_>,
    device: &'a Device,
    source: Option<&Device>,
    controls: DeviceControls,
) -> View<'a> {
    let key = device.key;
    let id = key.client_device_id;
    let name = device_name(device);
    let staged = &state.remote.controller.staged;
    let active = controls.active && staged.is_none();
    let expanded = state.remote.controller.inspect == Some(key);
    let muted = device.presence != Presence::Online;
    let tint = if active {
        ui.focus
    } else if muted {
        ui.muted
    } else {
        ui.text
    };
    let badge = device_badge(ui, device, tint);
    let mut detail = status(state, device, active);
    if active
        && source.is_some_and(|d| d.key == key)
        && device.group().is_some_and(|g| g.screens > 1)
    {
        detail = format!("Selected · {detail}");
    }
    let play = staged
        .as_ref()
        .is_some_and(|(item, _)| {
            !muted
                && device.state.accepts_remote_start
                && device.caps.supports(item.kind)
                && device.group().is_none()
                && device
                    .state
                    .session
                    .as_ref()
                    .is_none_or(|s| !s.control_only)
        })
        .then_some(Message::ChooseDevice(key));
    let mut buttons = Vec::new();
    if let Some(message) = play.clone() {
        buttons.push(ui.action(
            Icon::Play,
            "Play here",
            message,
            format!("remote-device:{id}"),
            ControlRole::Primary,
        ));
    } else if staged.is_none() && !busy(state) {
        if selectable_group(state, device)
            && source.is_none_or(|d| d.key != device.key)
        {
            buttons.push(ui.action(
                Icon::MonitorPlay,
                "Select",
                Message::SelectScreen(key),
                format!("remote-select:{id}"),
                ControlRole::Quiet,
            ));
        } else if let Some(session) = device.state.session.as_ref()
            && !active
            && !muted
            && !party::active(state)
            && session.role == Role::Leader
        {
            buttons.push(ui.action(
                Icon::MonitorPlay,
                "Controls",
                Message::FollowSession(session.id),
                format!("remote-follow:{id}"),
                ControlRole::Quiet,
            ));
        }
        if let Some(route) = controls.remove {
            buttons.push(ui.action(
                Icon::Minus,
                "Remove",
                Message::Route(route),
                format!("remote-remove:{id}"),
                ControlRole::Secondary,
            ));
        }
        if let Some(route) = controls.add {
            buttons.push(ui.action(
                Icon::Plus,
                "Add",
                Message::Route(route),
                format!("remote-add:{id}"),
                ControlRole::Secondary,
            ));
        }
        let moving = controls.move_group.map(Message::Route).or_else(|| {
            let s = source?.state.session.as_ref()?;
            (controls.transfer == Some(s.id)).then(|| Message::MoveTo {
                to: key,
                expected: s.into(),
            })
        });
        if let Some(message) = moving {
            buttons.push(ui.action(
                Icon::ArrowRight,
                "Move",
                message,
                format!("remote-device:{id}"),
                ControlRole::Secondary,
            ));
        }
    }
    // A scrollable row without a button is unreachable by keyboard or D-pad.
    // Make its full name, status and next step available on every platform.
    let inspect = buttons.is_empty();
    let expanded = expanded && inspect;
    if inspect {
        buttons.push(ui.action(
            if expanded {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            if expanded { "Less" } else { "Details" },
            Message::InspectDevice(key),
            format!("remote-inspect:{id}"),
            ControlRole::Quiet,
        ));
    }
    let label = |copy: String, size: f32, color: Color| -> View<'a> {
        if expanded {
            text(copy).size(size).color(color).into()
        } else {
            card_text::bounded_text(None, copy, size, 2, color)
        }
    };
    let identity = row![
        badge,
        column![
            label(
                name,
                ui.sizes.font.body_lg,
                if muted { ui.muted } else { ui.text }
            ),
            label(detail, ui.small, if active { ui.focus } else { ui.muted }),
        ]
        .width(Length::Fill)
        .spacing(ui.gap * 0.4),
    ]
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .spacing(ui.gap * 1.5);
    let actions = widget::Row::with_children(buttons)
        .spacing(ui.gap)
        .align_y(Alignment::Center);
    let line: View<'a> = if ui.stack {
        column![identity, actions.wrap()].spacing(ui.gap).into()
    } else {
        row![identity, actions]
            .align_y(Alignment::Center)
            .spacing(ui.gap)
            .into()
    };
    let mut content = column![line].spacing(ui.gap);
    if expanded {
        let help = if device.presence != Presence::Online {
            "Open Ferrex on this device and sign in to the same account."
        } else if device
            .state
            .session
            .as_ref()
            .is_some_and(|s| s.control_only)
        {
            "This title can play only on its current device."
        } else if device
            .state
            .session
            .as_ref()
            .is_some_and(|s| s.channel.is_some())
        {
            "Move switches screens and keeps your channel."
        } else if active && device.group().is_none() {
            "Add another device to watch together. Move switches playback to that device."
        } else if device.group().is_some() {
            "Use Watch party on this screen to manage guests."
        } else if !device.state.accepts_remote_start {
            "Start playback from this device to use it as an output."
        } else {
            "Start a title to see playback actions for this device."
        };
        content = content.push(ui.label(help));
    }
    let card = container(ui.zone(content, active))
        .id(card_id(key))
        .width(Length::Fill);
    if let Some(message) = play {
        widget::mouse_area(card).on_press(msg(message)).into()
    } else {
        card.into()
    }
}

fn list<'a>(state: &'a State, ui: &Layout<'_>, mut body: Body<'a>) -> Body<'a> {
    let staged = state.remote.controller.staged.is_some();
    let source = (!staged).then(|| selected_device(state)).flatten();
    let mut rows = Vec::new();
    let mut offline = 0;
    let mut choices = false;
    let mut can_move = false;
    if let Some(roster) = &state.remote.roster {
        for device in &roster.devices {
            if state
                .remote
                .you
                .is_some_and(|k| k.account_id != device.key.account_id)
            {
                continue;
            }
            let controls = state
                .remote
                .you
                .map(|you| device_controls(you, source, device, false))
                .unwrap_or_default();
            // The transport already identifies a solo source. Keep separate
            // rows for groups so each screen can be selected or removed.
            if source.is_some_and(|d| {
                d.key == device.key
                    && d.group().is_none()
                    && d.state.session.is_some()
            }) && !party::active(state)
                && device.presence != Presence::Offline
            {
                continue;
            }
            choices |= controls.add.is_some();
            can_move |=
                controls.move_group.is_some() || controls.transfer.is_some();
            let group = if device.presence == Presence::Offline {
                offline += 1;
                3
            } else if controls.active {
                0
            } else if controls.add.is_some()
                || controls.transfer.is_some()
                || controls.move_group.is_some()
                || (device.presence == Presence::Online
                    && device.caps.video
                    && device.state.accepts_remote_start
                    && device.group().is_none()
                    && device.state.session.as_ref().is_none_or(|s| {
                        !s.control_only && s.rendering.steady()
                    }))
            {
                1
            } else {
                2
            };
            rows.push((group, device, controls));
        }
    }
    rows.sort_by_cached_key(|(group, device, _)| {
        (
            *group,
            Some(device.key) != state.remote.you,
            device_name(device).to_lowercase(),
            device.key,
        )
    });
    if rows.is_empty() {
        return body.push(ui.zone(
            ui.hint(
                Icon::Monitor,
                if !state.remote.linked {
                    "Connecting to your devices…"
                } else {
                    "Open Ferrex on another device with this account."
                },
            ),
            false,
        ));
    }
    let mut previous = None;
    for (group, device, controls) in rows {
        if previous != Some(group) {
            if group == 3 {
                let expanded = state.remote.controller.offline;
                body = body.push(ui.action(
                    if expanded {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    },
                    format!("Offline ({offline})"),
                    Message::ToggleOffline,
                    "remote-offline",
                    ControlRole::Quiet,
                ));
                if !expanded {
                    break;
                }
            } else {
                let heading = ui.section(match group {
                    0 => {
                        if device.group().is_some() || party::active(state) {
                            "Watching together"
                        } else {
                            "Current playback"
                        }
                    }
                    1 if source.is_some() || staged => "Available devices",
                    1 => "Your devices",
                    _ => "Other devices",
                });
                if group == 1
                    && !busy(state)
                    && source.is_some_and(|d| d.group().is_none())
                    && can_move
                {
                    let copy = if choices {
                        "Add to watch together. Move to switch screens."
                    } else if source.is_some_and(|d| {
                        d.state
                            .session
                            .as_ref()
                            .is_some_and(|s| s.channel.is_some())
                    }) {
                        "Move keeps your place in the channel."
                    } else {
                        "Move to switch screens."
                    };
                    if ui.tight {
                        body = body.push(ui.label(copy));
                    } else if ui.stack {
                        body = body.push(
                            column![heading, ui.label(copy)]
                                .spacing(ui.gap * 0.5),
                        );
                    } else {
                        body = body.push(
                            row![
                                heading,
                                widget::Space::new().width(Length::Fill),
                                ui.label(copy)
                            ]
                            .spacing(ui.gap)
                            .align_y(Alignment::End),
                        );
                    }
                } else {
                    body = body.push(heading);
                }
            }
            previous = Some(group);
        }
        body = body.push(device_row(state, ui, device, source, controls));
    }
    body
}

fn named(state: &State, key: DeviceKey) -> Option<&Device> {
    state
        .remote
        .roster
        .as_ref()?
        .devices
        .iter()
        .find(|d| d.key == key)
}

fn operation<'a>(state: &State, ui: &Layout<'_>) -> Option<View<'a>> {
    let v = party::view(state);
    if let Some(route) = v.routing {
        let target = named(state, route.to)
            .map(device_name)
            .unwrap_or_else(|| "device".into());
        let action = match route.action {
            DeviceOperation::Add => "Adding",
            DeviceOperation::Move => "Moving to",
            DeviceOperation::Remove => "Removing",
        };
        return Some(ui.hint(Icon::RefreshCw, format!("{action} {target}…")));
    }
    if let Some(problem) = v.problem {
        return Some(ui.hint(Icon::CircleAlert, party::problem(problem)));
    }
    if let Some(notice) = &state.remote.controller.notice {
        return Some(ui.hint(Icon::Info, notice.clone()));
    }
    let (_, intent, status) = state.remote.controller.operation.as_ref()?;
    match status {
        Status::Accepted => {
            let label = match intent {
                Intent::Play { to, .. } | Intent::Move { to, .. } => {
                    let name = named(state, *to)
                        .map(device_name)
                        .unwrap_or_else(|| "device".into());
                    if matches!(intent, Intent::Move { .. }) {
                        format!("Moving to {name}…")
                    } else {
                        format!("Preparing on {name}…")
                    }
                }
                _ => return None,
            };
            Some(
                row![
                    ui.hint(Icon::RefreshCw, label),
                    ui.action(
                        Icon::X,
                        "Cancel",
                        Message::CancelIntent,
                        "remote-cancel",
                        ControlRole::Secondary
                    )
                ]
                .align_y(Alignment::Center)
                .spacing(ui.gap)
                .wrap()
                .into(),
            )
        }
        Status::Failed { reason } if *reason != FailedReason::Superseded => {
            Some(ui.hint(Icon::CircleAlert, failure(reason)))
        }
        _ => None,
    }
}

fn replace<'a>(state: &State, ui: &Layout<'_>) -> View<'a> {
    let c = &state.remote.controller;
    let (target, expected, label, confirm, cancel) = if let Some(route) =
        c.confirm_route
    {
        (
            named(state, route.to),
            route.replacing,
            if route.action == DeviceOperation::Add {
                "Replace and add"
            } else {
                "Replace and move"
            },
            Message::ConfirmRoute,
            Message::CloseController,
        )
    } else {
        let target =
            c.operation
                .as_ref()
                .and_then(|(_, intent, _)| match intent {
                    Intent::Play { to, .. } | Intent::Move { to, .. } => {
                        named(state, *to)
                    }
                    _ => None,
                });
        let expected = c.replacement.filter(|(id, s)|
            matches!(c.operation,Some((active,_,Status::Confirm{replacing})) if *id == active && replacing == s.id));
        let label = if matches!(c.operation, Some((_, Intent::Play { .. }, _)))
        {
            "Replace and play"
        } else {
            "Replace and move"
        };
        (
            target,
            expected.map(|(_, s)| s),
            label,
            Message::ConfirmIntent,
            Message::CancelIntent,
        )
    };
    let session = target
        .filter(|d| d.presence == Presence::Online)
        .and_then(|d| d.state.session.as_ref())
        .filter(|s| Some(DeviceSession::from(*s)) == expected);
    let mut actions = row![ui.action(
        Icon::X,
        "Cancel",
        cancel,
        "remote-close",
        ControlRole::Secondary
    )]
    .spacing(ui.gap);
    let question = if let Some(s) = session
        && let Some(target) = target
    {
        actions = actions.push(ui.action(
            Icon::Check,
            label,
            confirm,
            "remote-confirm",
            ControlRole::Primary,
        ));
        let name = device_name(target);
        if let Some(title) = known_title(state, &s.item) {
            format!("This will stop “{title}” on {name}.")
        } else {
            format!("This will stop what’s playing on {name}.")
        }
    } else {
        "Playback changed. Choose the device again.".into()
    };
    column![
        row![
            icon(Icon::CircleAlert, ui.heading).color(ui.focus),
            text("Replace playback?")
                .size(if ui.tight { ui.body } else { ui.heading })
                .font(semibold())
        ]
        .spacing(ui.gap)
        .align_y(Alignment::Center),
        text(question).size(ui.body).color(ui.muted),
        actions.wrap(),
    ]
    .spacing(ui.pad)
    .into()
}

pub(super) fn panel<'a>(state: &'a State, content: View<'a>) -> View<'a> {
    let sizes = surface::panel_sizes(state);
    let ui = Layout::new(state, &sizes);
    let staged = state.remote.controller.staged.as_ref();
    let room = party::view(state).current.as_ref();
    let inner: View<'a> = if confirming(state) {
        scrollable(replace(state, &ui))
            .id("remote-replacement-scroll")
            .height(Length::Shrink)
            .into()
    } else {
        let mut body =
            column![].spacing(ui.gap).padding(2.).width(Length::Fill);
        let source = selected_device(state);
        if let Some((item, _)) = staged {
            body = body.push(card_text::styled(
                None,
                title(state, item),
                ui.body,
                2,
                ui.text,
                Treatment::Heading,
            ));
        } else if let Some(now) = source.and_then(|d| playback(state, &ui, d)) {
            body = body.push(now);
        } else if state.remote.roster.is_some() {
            body = body.push(ui.hint(
                Icon::Play,
                "Choose a title to play, or open a watch party.",
            ));
        }
        if let Some(feedback) = operation(state, &ui) {
            body = body.push(feedback);
        } else if let Some(source) = source.filter(|d| {
            staged.is_none() && d.group().is_some_and(|g| g.screens > 1)
        }) {
            body = body.push(ui.hint(Icon::ArrowRight, format!("Move switches playback from {}. Other screens keep playing.",device_name(source))));
        }
        body = list(state, &ui, body);
        let mut footer = row![].spacing(ui.gap).align_y(Alignment::Center);
        if staged.is_none()
            && !state
                .remote
                .state
                .session
                .as_ref()
                .is_some_and(|s| s.control_only)
        {
            footer = footer.push(ui.action(
                Icon::Users,
                "Watch party",
                party_action(party::Input::Open),
                "party-open",
                ControlRole::Secondary,
            ));
            if !ui.stack && !ui.tight {
                let hint = if room.is_some() {
                    "Guests, invite code and host controls"
                } else {
                    "Invite people or join with a code"
                };
                footer = footer.push(ui.label(hint));
            }
        }
        let list = scrollable(body)
            .id("remote-devices-scroll")
            .direction(form_scrollbar(ui.sizes))
            .height(Length::Shrink);
        PinnedPanel::new(list, footer.wrap())
            .header(ui.header(if staged.is_some() {
                "Play on…"
            } else {
                "Devices"
            }))
            .spacing(if ui.tight { ui.gap } else { ui.gap * 1.5 })
            .into()
    };
    let dialog = container(inner)
        .width(if confirming(state) {
            ui.sizes.scale(if ui.couch { 610. } else { 472. })
        } else {
            ui.width
        })
        .max_height((state.window_size.height - ui.pad * 2.).max(1.))
        .padding(ui.pad)
        .style(theme::resolved_modal_style(ui.colors));
    let layer = widget::opaque(
        container(dialog)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(ui.pad)
            .style(theme::resolved_modal_backdrop(ui.colors)),
    );
    widget::stack![content, remote_scope::controller_scope(state, layer)].into()
}
