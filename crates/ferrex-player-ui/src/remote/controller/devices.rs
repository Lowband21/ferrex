//! Device picker shared by the desktop and ten-foot players, which draw its
//! parts each in their own way. Only Play on has one action for an entire row.
//! With two choices, every press is explicit.
use super::super::surface::{self, semibold};
use super::*;
use crate::{
    common::ui_utils::icon_text_with_size as icon,
    domains::ui::{
        shell_ui::remote_scope,
        theme,
        views::{
            components::primitives::{
                ControlRole, PinnedPanel, form_scrollbar,
            },
            library_surface::card_text::{self, Treatment},
        },
    },
    infra::design_tokens::{SizeProvider, SurfaceTokens},
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, dialog, dialog::Dialog, instrument::meter,
    label, prose, space, tone, word,
};
use ferrex_remote_core::{
    devices::{DeviceControls, GroupAction},
    party::PartyHealth,
};
use iced::{
    Alignment, Border, Color, Length,
    widget::{self, button, column, container, row, scrollable, text},
};

type Body<'a> = widget::Column<'a, DomainMessage>;
type View<'a> = Element<'a, DomainMessage>;

struct Layout<'s> {
    sizes: &'s SizeProvider,
    /// The parts of the desktop. Everything else here is the television's.
    kit: Option<Kit>,
    colors: SurfaceTokens,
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
        } else {
            sizes.spacing.lg
        };
        let width = sizes.scale(930.);
        let body = sizes.font.subtitle;
        Self {
            sizes,
            kit: (!couch).then(|| sizes.kit()),
            colors,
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
            small: sizes.font.body_lg,
            heading: sizes.font.display,
            text: colors.primary(word::text()),
            muted: colors.secondary(word::soft()),
            focus: colors.focus(theme::design_accent()),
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
        if let Some(kit) = &self.kit {
            let glyph = Some(glyph);
            return surface::step(kit, glyph, label, role, message, id).into();
        }
        let size = self.body;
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
            surface::control(control, role, self.sizes, self.focus);
        surface::action(control, message, id, self.sizes, ring)
    }

    /// What an ink is on the television.
    fn color(&self, ink: Ink) -> Color {
        match ink {
            Ink::Live => self.focus,
            Ink::Dim => self.muted,
            _ => self.text,
        }
    }

    /// Words of a row. The television cuts them unless they are asked for in
    /// full.
    fn words<'a>(
        &self,
        copy: String,
        size: Type,
        ink: Ink,
        in_full: bool,
    ) -> View<'a> {
        if let Some(kit) = &self.kit {
            let words = prose(kit, copy, size, ink);
            return if size == Type::Body {
                words.font(Kit::font(iced::font::Weight::Semibold)).into()
            } else {
                words.into()
            };
        }
        let size = if size == Type::Small {
            self.small
        } else {
            self.sizes.font.body_lg
        };
        if in_full {
            text(copy).size(size).color(self.color(ink)).into()
        } else {
            card_text::bounded_text(None, copy, size, 2, self.color(ink))
        }
    }

    fn label<'a>(&self, copy: impl Into<String>) -> View<'a> {
        if let Some(kit) = &self.kit {
            return prose(kit, copy.into(), Type::Small, Ink::Dim).into();
        }
        text(copy.into()).size(self.small).color(self.muted).into()
    }

    fn zone<'a>(&self, content: impl Into<View<'a>>, active: bool) -> View<'a> {
        if let Some(kit) = &self.kit {
            return surface::line(kit, content).selected(active).into();
        }
        let color = surface::card_color(self.colors, self.focus, active);
        let edge = if active {
            self.focus.scale_alpha(0.32)
        } else {
            self.colors.border(tone::seam_strong()).scale_alpha(0.4)
        };
        let radius = self.colors.card_radius(0.0);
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
        if let Some(kit) = &self.kit {
            let words = surface::remark(kit, glyph, copy);
            return surface::line(kit, words).into();
        }
        row![icon(glyph, self.body).color(self.focus), self.label(copy)]
            .spacing(self.gap)
            .align_y(Alignment::Center)
            .into()
    }

    /// The heading of some rows, with what can be done with them.
    fn section<'a>(
        &self,
        label: &'static str,
        remark: Option<&'static str>,
    ) -> View<'a> {
        if let Some(kit) = &self.kit {
            return surface::group(kit, label, remark.map(Into::into));
        }
        let heading = container(
            text(label)
                .font(semibold())
                .size(self.small)
                .color(self.muted),
        )
        .padding(iced::Padding::new(0.).top(self.gap));
        let Some(remark) = remark else {
            return heading.into();
        };
        if self.tight {
            self.label(remark)
        } else if self.stack {
            column![heading, self.label(remark)]
                .spacing(self.gap * 0.5)
                .into()
        } else {
            row![
                heading,
                widget::Space::new().width(Length::Fill),
                self.label(remark)
            ]
            .spacing(self.gap)
            .align_y(Alignment::End)
            .into()
        }
    }
}

fn party_action(input: party::Input) -> Message {
    Message::Party(Box::new(input))
}

pub(super) fn clock(seconds: u64) -> String {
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

/// The sign of a device, in a column of its own.
fn device_badge<'a>(ui: &Layout<'_>, device: &Device, ink: Ink) -> View<'a> {
    let glyph = device_type(device).0;
    if let Some(kit) = &ui.kit {
        let sign = ferrex_player_kit::icon(kit, glyph).size(22.0).ink(ink);
        return container(sign).width(kit.px(30.0)).into();
    }
    let tint = ui.color(ink);
    let ground = surface::tint(
        ui.colors.surface(tone::panel()),
        tint,
        if tint == ui.focus { 0.25 } else { 0.13 },
    );
    container(icon(glyph, ui.body * 1.42).color(tint))
        .center_x(ui.body * 2.65)
        .center_y(ui.body * 2.65)
        .style(move |_| container::background(ground))
        .into()
}

fn playback<'a>(
    state: &'a State,
    ui: &Layout<'_>,
    device: &Device,
) -> Option<View<'a>> {
    let session = device.state.session.as_ref();
    let group = device.group();
    let room = party::view(state)
        .current
        .as_ref()
        .filter(|r| group.is_some_and(|g| g.room == r.room));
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
        session?;
        targeting::details(state, device)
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
    let (glyph, turn) = if playing {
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
    let words: [View<'a>; 2] = if let Some(kit) = &ui.kit {
        let said = label(kit, format!("{status} · {output}"));
        [
            prose(kit, title, Type::Heading, Ink::Text).into(),
            said.size(Type::Small).ink(Ink::Dim).fill().into(),
        ]
    } else {
        let size = ui.sizes.font.title_lg;
        let said = format!("{status} · {output}");
        [
            card_text::styled(
                None,
                title,
                size,
                2,
                ui.text,
                Treatment::Heading,
            ),
            card_text::bounded_text(None, said, ui.small, 1, ui.muted),
        ]
    };
    let mut identity = widget::Column::with_children(words)
        .width(Length::Fill)
        .spacing(ui.gap * 0.5);
    let mut actions = row![].spacing(ui.gap).align_y(Alignment::Center);
    let mut available = false;
    let timeline = room
        .map(|r| r.timeline)
        .or_else(|| group?.transport.as_ref().map(|t| t.timeline))
        .or_else(|| session.filter(|_| group.is_none()).map(|s| s.timeline));
    let position = timeline
        .map(|t| {
            server_now(state).map_or(t.position_us, |at| t.position_at(at))
        })
        .unwrap_or_default();
    let duration = room
        .and_then(|r| r.media.as_ref()?.duration_us)
        .or_else(|| group?.transport.as_ref()?.duration_us)
        .or_else(|| {
            session
                .filter(|_| group.is_none())
                .and_then(|s| s.duration_us)
        });
    if showing && let Some(end) = duration.filter(|end| *end > 0) {
        let share = (position as f32 / end as f32).min(1.);
        let far: View<'a> = match &ui.kit {
            Some(kit) => meter(kit, share),
            None => widget::progress_bar(0.0..=1.0, share)
                .style(theme::Progress::style())
                .girth(ui.sizes.scale(4.))
                .into(),
        };
        identity = identity.push(
            row![
                ui.label(clock(position.min(end) / 1_000_000)),
                far,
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
                turn,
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
        if room.programme.is_some() && room.live().is_none() {
            actions = actions.push(ui.action(
                Icon::ListVideo,
                "Queue",
                party_action(party::Input::Queue),
                "remote-up-next",
                ControlRole::Secondary,
            ));
            available = true;
        }
    } else if let Some(g) = group {
        // An off-device group has its own transport. Never use the local
        // party or send an ordinary session command to one of its members.
        if !busy(state) && showing && device.presence == Presence::Online {
            let toggle = if playing {
                GroupAction::Pause
            } else {
                GroupAction::Play
            };
            if let Some(event) = targeting::group_action(device, toggle) {
                if let Some(command) = duration.and_then(|_| {
                    targeting::group_action(
                        device,
                        GroupAction::Seek {
                            us: position.saturating_sub(10_000_000),
                        },
                    )
                }) {
                    actions = actions.push(ui.action(
                        Icon::Rewind,
                        "10 s",
                        command,
                        "remote-back",
                        ControlRole::Quiet,
                    ));
                }
                actions = actions.push(ui.action(
                    glyph,
                    turn,
                    event,
                    "remote-toggle",
                    ControlRole::Primary,
                ));
                if let Some(command) = duration.and_then(|end| {
                    targeting::group_action(
                        device,
                        GroupAction::Seek {
                            us: position.saturating_add(30_000_000).min(end),
                        },
                    )
                }) {
                    actions = actions.push(ui.action(
                        Icon::FastForward,
                        "30 s",
                        command,
                        "remote-forward",
                        ControlRole::Quiet,
                    ));
                }
                available = true;
            } else if g.transport.is_none() {
                identity = identity
                    .push(ui.label("Controls unavailable for this group."));
            }
        }
    } else if let Some(s) = session.filter(|s| {
        s.rendering.steady()
            && device.presence == Presence::Online
            && showing
            && !busy(state)
    }) {
        let command = |action| targeting::direct(device, s, action);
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
                turn,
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
    let identity = row![device_badge(ui, device, Ink::Live), identity]
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(ui.gap * 1.5);
    if let Some(kit) = &ui.kit {
        let actions = available.then(|| actions.wrap());
        let content = column![identity, actions].spacing(kit.px(space::GAP));
        return Some(surface::stage(kit, content));
    }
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

pub(super) fn device_type(device: &Device) -> (Icon, &'static str) {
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
                    format!("Playing together · {health}")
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
    let ink = if active {
        Ink::Live
    } else if muted {
        Ink::Dim
    } else {
        Ink::Text
    };
    let badge = device_badge(ui, device, ink);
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
        buttons.push(if let Some(kit) = &ui.kit {
            // The row itself is the action there, for the keyboard as well.
            row![
                ferrex_player_kit::icon(kit, Icon::Play).ink(Ink::Soft),
                label(kit, "Play here").size(Type::Small).ink(Ink::Soft),
            ]
            .spacing(ui.gap)
            .align_y(Alignment::Center)
            .into()
        } else {
            ui.action(
                Icon::Play,
                "Play here",
                message,
                format!("remote-device:{id}"),
                ControlRole::Primary,
            )
        });
    } else if staged.is_none() && !busy(state) {
        if let Some(playback) = targeting::source_id(state, device.key)
            && !muted
            && source.is_none_or(|d| d.key != key)
            && (active && device.group().is_some() || source.is_none())
        {
            let label = if active { "Select" } else { "Controls" };
            buttons.push(ui.action(
                Icon::MonitorPlay,
                label,
                Message::Playback(PlaybackInput::SelectSeat {
                    id: playback,
                    screen: key,
                }),
                format!("remote-select:{id}"),
                ControlRole::Quiet,
            ));
        }
        if let Some(route) = controls.remove {
            buttons.push(ui.action(
                Icon::Minus,
                "Remove",
                Message::Route(route),
                format!("remote-remove:{id}"),
                ControlRole::Quiet,
            ));
        }
        if let Some(route) = controls.add {
            buttons.push(ui.action(
                Icon::Plus,
                if Some(key) == state.remote.you {
                    "Add here"
                } else {
                    "Add"
                },
                Message::Route(route),
                format!("remote-add:{id}"),
                ControlRole::Quiet,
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
                ControlRole::Quiet,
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
    let named = if muted { Ink::Dim } else { Ink::Text };
    let said = if active { Ink::Live } else { Ink::Dim };
    let words = [
        ui.words(name, Type::Body, named, expanded),
        ui.words(detail, Type::Small, said, expanded),
    ];
    let identity = row![
        badge,
        widget::Column::with_children(words)
            .width(Length::Fill)
            .spacing(ui.gap * 0.4),
    ]
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .spacing(ui.gap * 1.5);
    let actions = widget::Row::with_children(buttons)
        .spacing(ui.gap)
        .align_y(Alignment::Center);
    let line: View<'a> = if let Some(kit) = &ui.kit {
        surface::apart(kit, identity, actions.wrap()).into()
    } else if ui.stack {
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
        } else if !active && device.group().is_some() && source.is_some() {
            "Select its current group and remove this device before adding it here."
        } else if device
            .state
            .session
            .as_ref()
            .is_some_and(|s| s.control_only)
        {
            "Only compatible online screens can join this playback."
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
    if let Some(kit) = &ui.kit {
        let line = surface::line(kit, content)
            .selected(active)
            .on_press_maybe(play.map(msg))
            .id(format!("remote-device:{id}"));
        return container(line).id(card_id(key)).into();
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
            }) && device.presence != Presence::Offline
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
        let words = if !state.remote.linked {
            "Connecting to your devices…"
        } else {
            "Open Ferrex on another device with this account."
        };
        return body.push(match &ui.kit {
            // Then there is nothing above it.
            Some(kit) if state.remote.roster.is_none() && !staged => {
                surface::stage(kit, surface::remark(kit, Icon::Monitor, words))
            }
            Some(_) => ui.hint(Icon::Monitor, words),
            None => ui.zone(ui.hint(Icon::Monitor, words), false),
        });
    }
    let mut previous = None;
    for (group, device, controls) in rows {
        if previous != Some(group) {
            if group == 3 {
                let expanded = state.remote.controller.offline;
                let glyph = if expanded {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                };
                let words = format!("Offline ({offline})");
                body = body.push(if let Some(kit) = &ui.kit {
                    let content = row![
                        ferrex_player_kit::icon(kit, glyph).ink(Ink::Dim),
                        label(kit, words).size(Type::Small).ink(Ink::Dim),
                    ]
                    .spacing(ui.gap)
                    .align_y(Alignment::Center);
                    surface::line(kit, content)
                        .on_press(msg(Message::ToggleOffline))
                        .id("remote-offline")
                        .into()
                } else {
                    ui.action(
                        glyph,
                        words,
                        Message::ToggleOffline,
                        "remote-offline",
                        ControlRole::Quiet,
                    )
                });
                if !expanded {
                    break;
                }
            } else {
                let heading = match group {
                    0 => {
                        if device.group().is_some() {
                            "Playing together"
                        } else {
                            "Current playback"
                        }
                    }
                    1 if source.is_some() || staged => "Available devices",
                    1 => "Your devices",
                    _ => "Other devices",
                };
                let moves = group == 1
                    && !busy(state)
                    && source.is_some_and(|d| d.group().is_none())
                    && can_move;
                // Let narrow panes keep the whole heading. The actions
                // in each row carry their own Add and Move labels.
                let remark =
                    (moves && (ui.kit.is_none() || !ui.stack)).then(|| {
                        if choices {
                            "Add to play together. Move to switch screens."
                        } else if source.is_some_and(|d| {
                            d.state
                                .session
                                .as_ref()
                                .is_some_and(|s| s.channel.is_some())
                        }) {
                            "Move keeps your place in the channel."
                        } else {
                            "Move to switch screens."
                        }
                    });
                body = body.push(ui.section(heading, remark));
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
            let cancel = ui.action(
                Icon::X,
                "Cancel",
                Message::CancelIntent,
                "remote-cancel",
                ControlRole::Quiet,
            );
            Some(if let Some(kit) = &ui.kit {
                let words = surface::remark(kit, Icon::RefreshCw, label);
                surface::line(kit, surface::apart(kit, words, cancel)).into()
            } else {
                row![ui.hint(Icon::RefreshCw, label), cancel]
                    .align_y(Alignment::Center)
                    .spacing(ui.gap)
                    .wrap()
                    .into()
            })
        }
        Status::Failed { reason } if *reason != FailedReason::Superseded => {
            Some(ui.hint(Icon::CircleAlert, failure(reason)))
        }
        _ => None,
    }
}

/// The question before something else stops on another device: what stops, the
/// answer that goes ahead while that is still true, and the one that does not.
fn replacing(
    state: &State,
) -> (String, Option<(&'static str, Message)>, Message) {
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
    let (Some(session), Some(target)) = (session, target) else {
        let words = "Playback changed. Choose the device again.";
        return (words.into(), None, cancel);
    };
    let name = device_name(target);
    let question = if session.control_only && c.confirm_route.is_some() {
        format!("Save the current queue and replace playback on {name}?")
    } else if let Some(title) = known_title(state, &session.item) {
        format!("This will stop “{title}” on {name}.")
    } else {
        format!("This will stop what’s playing on {name}.")
    };
    (question, Some((label, confirm)), cancel)
}

/// The same question on the television.
fn replace<'a>(state: &State, ui: &Layout<'_>) -> View<'a> {
    let (question, answer, cancel) = replacing(state);
    let mut actions = row![ui.action(
        Icon::X,
        "Cancel",
        cancel,
        "remote-close",
        ControlRole::Secondary
    )]
    .spacing(ui.gap);
    if let Some((label, confirm)) = answer {
        actions = actions.push(ui.action(
            Icon::Check,
            label,
            confirm,
            "remote-confirm",
            ControlRole::Primary,
        ));
    }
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

/// The picker on the desktop.
fn desktop<'a>(
    state: &'a State,
    ui: &Layout<'_>,
    kit: &Kit,
) -> Dialog<'a, DomainMessage> {
    if confirming(state) {
        let (question, answer, cancel) = replacing(state);
        let cancel = msg(cancel);
        let ask = dialog(kit, "Replace what is playing?", cancel.clone())
            .say(question)
            .scrolls("remote-replacement-scroll")
            .action(action(kit, "Cancel").id("remote-close").on_press(cancel));
        return match answer {
            Some((word, confirm)) => ask.action(
                action(kit, word)
                    .lead()
                    .id("remote-confirm")
                    .on_press(msg(confirm)),
            ),
            None => ask,
        };
    }
    let staged = state.remote.controller.staged.is_some();
    let title = if staged { "Play on…" } else { "Devices" };
    let close = action(kit, "Close")
        .only_icon(Icon::X)
        .id("remote-close")
        .on_press(msg(Message::CloseController));
    let picker = dialog(kit, title, msg(Message::CloseController))
        .corner(close)
        .push(rows(state, ui))
        .flush()
        .scrolls("remote-devices-scroll")
        .width(720.0);
    let picker =
        if !staged && crate::domains::ui::playback_ui::orders::offered(state) {
            picker.action(
                action(kit, "Recent queues")
                    .icon(Icon::ListMusic)
                    .id("recent-queues")
                    .on_press(
                        crate::domains::ui::playback_ui::orders::from_devices(),
                    ),
            )
        } else {
            picker
        };
    if !offers_party(state) {
        return picker;
    }
    picker.action(
        action(kit, "Watch party")
            .icon(Icon::Users)
            .explained(party_hint(state))
            .id("party-open")
            .on_press(msg(party_action(party::Input::Open))),
    )
}

/// What there is to do about a watch party.
fn party_hint(state: &State) -> &'static str {
    if party::view(state).current.is_some() {
        "Guests, invite code and host controls"
    } else {
        "Invite people or join with a code"
    }
}

/// A watch party starts from here, unless the title may only play on this
/// device.
fn offers_party(state: &State) -> bool {
    let session = state.remote.state.session.as_ref();
    state.remote.controller.staged.is_none()
        && !session.is_some_and(|session| session.control_only)
}

/// What plays now, what goes on, and the devices.
fn rows<'a>(state: &'a State, ui: &Layout<'_>) -> Body<'a> {
    let staged = state.remote.controller.staged.as_ref();
    let mut body = column![].width(Length::Fill);
    if ui.kit.is_none() {
        body = body.spacing(ui.gap).padding(2.);
    }
    let source = selected_device(state);
    if staged.is_none() {
        if let Some(selector) = switcher(state, Picker::Devices) {
            body = body.push(selector);
        } else if ui.kit.is_none()
            && !busy(state)
            && targeting::choices(state).len() > 1
            && let Some(current) =
                source.and_then(|d| targeting::source_id(state, d.key))
            && let Some(active) =
                targeting::choices(state).iter().find(|c| c.id == current)
        {
            // Keep this list in the existing measured controller scope.
            // Back collapses it before the Devices dialog can close.
            let open =
                state.remote.controller.target.open == Some(Picker::Devices);
            let toggle = if open {
                PlaybackInput::Close
            } else {
                PlaybackInput::Open(Picker::Devices)
            };
            body = body.push(ui.action(
                if open {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                active.name.clone(),
                Message::Playback(toggle),
                "remote-switch",
                ControlRole::Secondary,
            ));
            if open {
                for option in targeting::choices(state) {
                    let Some(device) = targeting::seat(state, option.source)
                    else {
                        continue;
                    };
                    let glyph = if current == option.id {
                        Icon::Check
                    } else {
                        device_type(device).0
                    };
                    let pick = PlaybackInput::Pick {
                        picker: Picker::Devices,
                        id: option.id,
                        source: option.source,
                    };
                    let label = format!(
                        "{} · {}",
                        option.name,
                        targeting::choice_line(state, device)
                    );
                    body = body.push(ui.action(
                        glyph,
                        label,
                        Message::Playback(pick),
                        format!(
                            "playback-source-{}",
                            device.key.client_device_id
                        ),
                        ControlRole::Quiet,
                    ));
                }
                return body;
            }
        }
    }
    if let Some((item, _)) = staged {
        let name = title(state, item);
        body = body.push(match &ui.kit {
            Some(kit) => {
                let name = prose(kit, name, Type::Heading, Ink::Text);
                surface::stage(kit, name)
            }
            None => card_text::styled(
                None,
                name,
                ui.body,
                2,
                ui.text,
                Treatment::Heading,
            ),
        });
    } else if let Some(now) = source.and_then(|d| playback(state, ui, d)) {
        body = body.push(now);
    } else if state.remote.roster.is_some() {
        let words = "Choose a title to play, or open a watch party.";
        body = body.push(match &ui.kit {
            Some(kit) => {
                surface::stage(kit, surface::remark(kit, Icon::Play, words))
            }
            None => ui.hint(Icon::Play, words),
        });
    }
    // Show feedback inside the current picker. The compact dialog needs
    // the first available screen to be in reach even with the selector.
    let feedback = operation(state, ui).or_else(|| {
        let source = source.filter(|d| {
            staged.is_none() && d.group().is_some_and(|g| g.screens > 1)
        })?;
        Some(ui.hint(
            Icon::ArrowRight,
            format!(
                "Move switches playback from {}. Other screens keep playing.",
                device_name(source)
            ),
        ))
    });
    if ui.kit.is_some() {
        if let Some(words) = feedback {
            body = body.push(words);
        }
    } else {
        // The couch layout keeps the same D-pad targets while a route
        // is pending and after its acknowledgement.
        let words: View<'_> =
            feedback.unwrap_or_else(|| widget::Space::new().into());
        body = body
            .push(scrollable(words).height(ui.body * 3.6).width(Length::Fill));
    }
    list(state, ui, body)
}

pub(super) fn panel<'a>(state: &'a State, content: View<'a>) -> View<'a> {
    let sizes = surface::panel_sizes(state);
    let ui = Layout::new(state, &sizes);
    if let Some(kit) = &ui.kit {
        let picker = desktop(state, &ui, kit);
        return surface::over(state, content, "devices", picker);
    }
    let inner: View<'a> = if confirming(state) {
        scrollable(replace(state, &ui))
            .id("remote-replacement-scroll")
            .height(Length::Shrink)
            .into()
    } else {
        let mut footer = row![].spacing(ui.gap).align_y(Alignment::Center);
        if offers_party(state) {
            footer = footer.push(ui.action(
                Icon::Users,
                "Watch party",
                party_action(party::Input::Open),
                "party-open",
                ControlRole::Secondary,
            ));
            if !ui.stack && !ui.tight {
                footer = footer.push(ui.label(party_hint(state)));
            }
        }
        let list = scrollable(rows(state, &ui))
            .id("remote-devices-scroll")
            .direction(form_scrollbar(ui.sizes))
            .height(Length::Shrink);
        let staged = state.remote.controller.staged.is_some();
        PinnedPanel::new(list, footer.wrap())
            .header(ui.header(if staged { "Play on…" } else { "Devices" }))
            .spacing(if ui.tight { ui.gap } else { ui.gap * 1.5 })
            .into()
    };
    let dialog = container(inner)
        .width(if confirming(state) {
            ui.sizes.scale(610.)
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
