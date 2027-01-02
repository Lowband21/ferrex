//! A watch party on the television, and the words that both it and the desktop
//! show. One measured focus scope serves mouse, keyboard, gamepad and couch.
use super::super::surface::{self, semibold};
use super::*;
use crate::activity::{Activity, activity};
use crate::common::ui_utils::icon_text_with_size as icon;
use crate::{
    domains::ui::{
        shell_ui::remote_scope,
        theme::{self, Button},
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle, PinnedPanel,
            form_scrollbar,
        },
        views::library_surface::card_text::{self, Treatment},
    },
    infra::design_tokens::{SizeProvider, SurfaceTokens},
};
use ferrex_player_kit::{tone, word};
use iced::{
    Alignment, Element, Length,
    widget::{
        self, Space, button, column, container, row, scrollable, text,
        text_input,
    },
};
use lucide_icons::Icon;
use std::borrow::Cow;

fn msg(input: Input) -> DomainMessage {
    DomainMessage::Remote(Message::Party(Box::new(input)))
}

pub(super) fn health(health: PartyHealth) -> &'static str {
    match health {
        PartyHealth::Browsing => "Browsing",
        PartyHealth::Loading => "Opening…",
        PartyHealth::Aligning => "Syncing…",
        PartyHealth::Ready => "In sync",
        PartyHealth::BestEffort => "Best effort",
        PartyHealth::Buffering => "Buffering…",
        PartyHealth::Reconnecting => "Reconnecting…",
    }
}

/// A party only knows that a screen browses. This screen also knows whether it
/// plays something of its own meanwhile.
fn elsewhere(state: &State, member: &PartyMember) -> bool {
    member.yours
        && member.health == PartyHealth::Browsing
        && !matches!(activity(state), Activity::Idle | Activity::Party)
}

pub(super) fn standing(state: &State, member: &PartyMember) -> &'static str {
    if elsewhere(state, member) {
        "Watching something else"
    } else {
        health(member.health)
    }
}

pub(super) fn standing_detail(
    state: &State,
    member: &PartyMember,
) -> &'static str {
    if elsewhere(state, member) {
        "This screen plays on its own. The other screens do not follow it."
    } else {
        status_detail(member.health)
    }
}

pub(super) fn status_detail(health: PartyHealth) -> &'static str {
    match health {
        PartyHealth::Browsing => {
            "Still in the room. The next title opens on this screen, too."
        }
        PartyHealth::Loading => "This screen is opening its copy of the title.",
        PartyHealth::Aligning => {
            "The player is matching its position to the party clock."
        }
        PartyHealth::Ready => {
            "Recent playback positions match the party clock."
        }
        PartyHealth::BestEffort => {
            "Playback may drift while this screen follows the party clock."
        }
        PartyHealth::Buffering => {
            "This screen is buffering. Other screens can keep watching."
        }
        PartyHealth::Reconnecting => {
            "This screen is reconnecting to the party."
        }
    }
}

pub(in crate::remote) fn problem(reason: PartyProblem) -> &'static str {
    match reason {
        PartyProblem::NoProgramme => {
            "There’s nothing to play in this channel yet. Check again when more titles are available."
        }
        PartyProblem::Unavailable => {
            "Check the code, your watch party permissions and access to this title on the same server."
        }
        PartyProblem::Busy => {
            "Finish the current device transfer or leave your other party first."
        }
        PartyProblem::CannotShare => {
            "Every screen needs access to this title. Check the channel or try another choice."
        }
        PartyProblem::QueueFull => {
            "The queue is full. Remove an item before adding another."
        }
        PartyProblem::Full => "This party already has ten screens.",
        PartyProblem::TooManyAttempts => {
            "Too many tries. Wait a minute and try again."
        }
        PartyProblem::HostOnly => {
            "Only the host can change playback right now."
        }
        PartyProblem::Changed => "Playback just changed. Try again.",
        PartyProblem::Ended => {
            "The watch party ended. You can continue on this screen."
        }
        PartyProblem::Disconnected => {
            "The server didn’t respond. Check your connection and try again."
        }
    }
}

pub(super) fn panel_title(state: &State) -> &'static str {
    if current(state).and_then(PartySnapshot::order).is_some() {
        return "Group queue";
    }
    if current(state)
        .and_then(PartySnapshot::live)
        .is_some_and(|l| l.playlist.is_some())
        || pending_listener(state).is_some()
    {
        "Group listening"
    } else {
        "Watch party"
    }
}

pub(super) fn source_name(room: &PartySnapshot, name: &str) -> String {
    match room.live().and_then(|l| l.playlist) {
        Some(list) if list.personal_queue => format!("My devices · {name}"),
        Some(_) => format!("Playlist · {name}"),
        None => format!("Channel · {name}"),
    }
}

pub(super) fn leave_label(room: &PartySnapshot) -> &'static str {
    if room.live().is_some_and(|live| live.playlist.is_some()) {
        "Leave group"
    } else if room.live().is_some() {
        "Leave channel playback"
    } else {
        "Leave party"
    }
}

pub(super) fn controls_description(room: &PartySnapshot) -> &'static str {
    if let Some(m) = room.live().and_then(|l| l.playlist) {
        if m.personal_queue {
            return if m.record_listens {
                "My queue · One listening history across my devices."
            } else {
                "My queue · Independent · no library history."
            };
        }
        return match (m.individual, m.record_listens) {
            (true, true) => {
                "First listener controls playback. Each account earns its own listens."
            }
            (true, false) => {
                "First listener controls playback. Independent · no library history."
            }
            (false, true) => {
                "Shared controls. Each account earns its own listens."
            }
            (false, false) => {
                "Shared controls. Independent · no library history."
            }
        };
    }
    match (room.live().is_some(), room.shared) {
        (true, true) => "Everyone watching can pause, seek or change titles.",
        (true, false) => {
            "Individual progress · You’re following the host. Your own place stays saved."
        }
        (false, true) => "Everyone can play, pause and seek.",
        (false, false) => "Only the host can control playback.",
    }
}

/// Why this screen waits for the party.
pub(super) fn away(state: &State) -> &'static str {
    if restart::ongoing(state) {
        "The server is restarting…"
    } else {
        "Reconnecting…"
    }
}

/// What a room does right now.
pub(super) fn state_of(state: &State, room: &PartySnapshot) -> &'static str {
    if view(state).reconnecting && restart::ongoing(state) {
        away(state)
    } else if view(state).reconnecting {
        "Reconnecting to the party…"
    } else if room.order().is_some_and(|o| o.waiting_for_access) {
        "This item is unavailable to you. You’ll rejoin at the next available item."
    } else if room.order().is_some()
        && room.programme.as_ref().is_some_and(|p| p.blocked)
    {
        if room.host() {
            "Playback paused. The next item isn’t available to everyone."
        } else {
            "Playback paused while the host checks access."
        }
    } else if room.programme.as_ref().is_some_and(|p| p.blocked) {
        "The next title couldn’t play on every screen. Check the queue or choose another title."
    } else if room.media.is_none() {
        "Everyone stays in the party between titles."
    } else if room.waiting {
        "Waiting for buffering to finish. Playback will resume together."
    } else if state.remote.party.loading.is_some() {
        "Opening this title on your screen…"
    } else if room.timeline.rate_ppm > 0 {
        "Playing together"
    } else {
        "Paused"
    }
}

/// How a party starts from here, and what the action is called if it can.
pub(super) fn hosting(state: &State) -> (&'static str, Option<&'static str>) {
    if playing_here(state).is_some() {
        (
            "Pause this title while people join. You decide who controls playback.",
            Some("Start a party here"),
        )
    } else if view(state).continuous
        && state.domains.player.state.current_media_id.is_none()
    {
        (
            "Invite people first, then pick a movie, episode or channel.",
            Some("Start a party"),
        )
    } else {
        ("Play a movie or episode here to host a party.", None)
    }
}

/// Parties of the same account to join. One that Devices already shows has its
/// own Add action there, so only those of older hosts are left.
pub(super) fn own_rooms(state: &State) -> Vec<&PartyListing> {
    let shown = |room: &PartyListing| {
        state.remote.roster.as_ref().is_some_and(|roster| {
            roster.devices.iter().any(|d| {
                d.routing.as_ref().is_some_and(|cap| cap.supported)
                    && d.group().is_some_and(|g| g.room == room.room)
            })
        })
    };
    let rooms = view(state).rooms.iter();
    rooms.filter(|room| !shown(room)).collect()
}

/// A person and the screen, for a question about one of them.
pub(super) fn member_name(state: &State, member: Uuid) -> String {
    let mut members = current(state)
        .into_iter()
        .flat_map(|room| room.members.iter().enumerate());
    members.find(|(_, m)| m.id == member).map_or_else(
        || "the selected screen".into(),
        |(index, m)| {
            format!(
                "{} on {} {}",
                m.name.as_str(),
                m.platform.as_str(),
                index + 1
            )
        },
    )
}

/// What happens to the others when the host leaves.
pub(super) fn others(room: &PartySnapshot) -> Option<&'static str> {
    if !room.host() || room.members.len() < 2 {
        None
    } else if room.members.iter().any(|m| !m.yours && m.can_host) {
        Some("If you leave, another screen will host.")
    } else {
        Some("Leaving ends the party. No other screen can host.")
    }
}

pub(super) fn platform(member: &PartyMember) -> Icon {
    match member.platform.as_str() {
        "TV" => Icon::Tv,
        "Android" | "iOS" => Icon::Smartphone,
        _ => Icon::Monitor,
    }
}

struct Style<'s> {
    sizes: Cow<'s, SizeProvider>,
    pause: bool,
    narrow: bool,
    accent: iced::Color,
    pad: f32,
    small: f32,
    colors: SurfaceTokens,
    body: f32,
    title: f32,
    secondary: iced::Color,
}

impl<'s> Style<'s> {
    fn new(state: &'s State) -> Self {
        let sizes = surface::panel_sizes(state);
        let colors = SurfaceTokens::from_sizes(&sizes);
        let narrow = state.window_size.width < sizes.scale(965.);
        let tight = state.window_size.width < sizes.scale(500.)
            || state.window_size.height < sizes.scale(380.);
        Self {
            colors,
            pause: view(state).current.as_ref().is_some_and(|room| {
                room.timeline.rate_ppm > 0 && !room.waiting
            }),
            narrow,
            body: sizes.font.subtitle,
            small: sizes.font.body_lg,
            title: if tight {
                sizes.font.body
            } else {
                sizes.font.display
            },
            pad: if tight {
                sizes.spacing.sm
            } else {
                sizes.spacing.lg
            },
            secondary: colors.secondary(word::soft()),
            accent: colors.focus(theme::design_accent()),
            sizes,
        }
    }

    fn card<'a>(
        &self,
        content: impl Into<Element<'a, DomainMessage>>,
        width: Length,
        active: bool,
    ) -> Element<'a, DomainMessage> {
        let fill = surface::card_color(self.colors, self.accent, active);
        let edge = if active {
            self.accent.scale_alpha(0.32)
        } else {
            self.colors.border(tone::seam_strong()).scale_alpha(0.4)
        };
        let radius = self.colors.card_radius(0.0);
        container(content.into())
            .width(width)
            .padding(self.sizes.spacing.md)
            .style(move |_| container::Style {
                background: Some(fill.into()),
                border: iced::Border {
                    color: edge,
                    width: 1.,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn heading<'a>(
        &self,
        glyph: Icon,
        title: &'static str,
    ) -> Element<'a, DomainMessage> {
        let size = self.sizes.font.title;
        row![
            icon(glyph, size).color(self.accent),
            text(title).size(size).font(semibold())
        ]
        .spacing(self.sizes.spacing.sm)
        .align_y(Alignment::Center)
        .into()
    }

    fn action<'a>(
        &self,
        label: impl Into<String>,
        message: Input,
        id: impl Into<widget::Id>,
        role: Button,
    ) -> Element<'a, DomainMessage> {
        // Give each result the same horizontal centre. Otherwise spatial
        // navigation can jump past a long series title to a shorter button.
        let width = match &message {
            Input::Select(_) => Length::Fill,
            Input::Find => Length::FillPortion(3),
            Input::Catalog(..) if matches!(role, Button::Text) => Length::Fill,
            Input::Catalog(PartyCatalog::Channels, _) => Length::FillPortion(2),
            _ => Length::Shrink,
        };
        let label = label.into();
        let glyph = match &message {
            Input::People | Input::Open => Some(Icon::Users),
            Input::Queue => Some(Icon::ListVideo),
            Input::Copy => Some(Icon::Copy),
            Input::Start => Some(Icon::Plus),
            Input::Join | Input::JoinOwn(_) => Some(Icon::LogIn),
            Input::Watch => Some(Icon::MonitorPlay),
            Input::Toggle => {
                Some(if self.pause { Icon::Pause } else { Icon::Play })
            }
            Input::Catalog(PartyCatalog::Channels, _) => Some(Icon::Tv),
            Input::Catalog(PartyCatalog::Titles { .. }, 0) => {
                Some(Icon::Search)
            }
            Input::Stop => Some(Icon::Square),
            Input::End => Some(Icon::CircleStop),
            Input::Leave => Some(Icon::LogOut),
            Input::Share => Some(Icon::SlidersHorizontal),
            Input::Transfer(_) => Some(Icon::Crown),
            Input::Refresh | Input::Resync => Some(Icon::RefreshCw),
            Input::Back => Some(Icon::ArrowLeft),
            Input::Erase => Some(Icon::Delete),
            Input::Choose(true) => Some(Icon::Play),
            Input::Choose(false) => Some(Icon::Plus),
            Input::Edit(_, PartyEdit::Earlier) => Some(Icon::ArrowUp),
            Input::Edit(_, PartyEdit::Later) => Some(Icon::ArrowDown),
            Input::Edit(_, PartyEdit::Remove) => Some(Icon::Minus),
            Input::Close => Some(Icon::X),
            Input::Find => Some(Icon::Search),
            Input::Confirm | Input::ConfirmTrack(_) => Some(Icon::Check),
            _ => None,
        };
        let tab = matches!(message, Input::People | Input::Queue);
        let message = msg(message);
        let primary = matches!(role, Button::Primary);
        let size = self.body;
        let label = text(label).size(size).font(semibold());
        let content: Element<'a, DomainMessage> = match glyph {
            Some(glyph) => row![icon(glyph, size * 1.12), label]
                .spacing(self.sizes.spacing.sm)
                .align_y(Alignment::Center)
                .into(),
            None => label.into(),
        };
        let b = button(content)
            .width(width)
            .on_press(message.clone())
            .padding([size * 0.62, size * 0.82]);
        let (b, outline) = if tab {
            let style = ControlStyle::couch(&self.sizes).button(
                ControlRole::Secondary,
                ControlState {
                    selected: primary,
                    focused: false,
                },
            );
            (b.style(style), self.accent)
        } else {
            let action = match role {
                Button::Primary => Some(ControlRole::Primary),
                Button::Secondary => Some(ControlRole::Secondary),
                Button::Text => Some(ControlRole::Quiet),
                _ => None,
            };
            if let Some(action) = action {
                surface::control(b, action, &self.sizes, self.accent)
            } else {
                (
                    b.style(theme::resolved_button_style(self.colors, role)),
                    self.accent,
                )
            }
        };
        surface::action(b, message, id, &self.sizes, outline)
    }

    fn detail<'a>(
        &self,
        copy: impl Into<String>,
    ) -> Element<'a, DomainMessage> {
        text(copy.into())
            .size(self.small)
            .color(self.secondary)
            .into()
    }
}

type Body<'a> = widget::Column<'a, DomainMessage>;

fn lobby<'a>(
    state: &'a State,
    style: &Style<'_>,
    mut body: Body<'a>,
) -> Body<'a> {
    let v = view(state);
    let gap = style.sizes.spacing.sm;
    if !v.available {
        return body.push(style.detail(if state.remote.linked {
            "This server doesn’t support watch parties yet."
        } else {
            "Waiting for a connection to the server…"
        }));
    }
    if v.joining {
        return body.push(style.detail("Checking access to this title…"));
    }
    let (words, start) = hosting(state);
    let mut host = column![
        style.heading(Icon::Users, "Invite people"),
        style.detail(words)
    ]
    .spacing(gap * 1.5)
    .width(Length::Fill);
    if let Some(start) = start {
        host = host.push(style.action(
            start,
            Input::Start,
            "party-start",
            Button::Secondary,
        ));
    }
    let mut join = column![
        style.heading(Icon::LogIn, "Join with a code"),
        style.detail("Enter the six characters from your host.")
    ]
    .spacing(gap * 1.5)
    .width(Length::Fill);
    let rooms = own_rooms(state);
    if !rooms.is_empty() {
        host = host.push(text("Other watch parties").size(style.body));
        for room in rooms {
            host = host.push(style.action(
                format!(
                    "Join {}  ·  {} watching",
                    room.device.as_str(),
                    room.screens
                ),
                Input::JoinOwn(room.room),
                format!("party-own-{}", room.room),
                Button::Secondary,
            ));
        }
    }
    let code = &state.remote.party.code;
    let mut characters = code
        .chars()
        .chain(std::iter::repeat('·'))
        .take(6)
        .collect::<Vec<_>>();
    characters.insert(3, ' ');
    let characters: String = characters.into_iter().collect();
    join = join.push(
        row![
            text(characters)
                .font(iced::Font::MONOSPACE)
                .size(style.title),
            style.action(
                "Erase",
                Input::Erase,
                "party-erase",
                Button::Secondary
            ),
            style.action("Join", Input::Join, "party-join", Button::Primary)
        ]
        .spacing(gap)
        .align_y(Alignment::Center)
        .wrap(),
    );
    for band in ["ABCDEFGH", "JKLMNPQR", "STUVWXYZ", "23456789"] {
        let mut keys = row![].spacing(gap);
        for key in band.chars() {
            let message = msg(Input::Key(key));
            let button = button(
                text(key.to_string())
                    .font(iced::Font::MONOSPACE)
                    .size(style.body)
                    .width(Length::Fill)
                    .center(),
            )
            .width(style.sizes.scale(52.))
            .padding(style.sizes.scale(10.))
            .style(theme::resolved_button_style(
                style.colors,
                Button::Secondary,
            ))
            .on_press(message.clone());
            keys = keys.push(surface::action(
                button,
                message,
                format!("party-key-{key}"),
                &style.sizes,
                style.accent,
            ));
        }
        join = join.push(keys.wrap());
    }
    if style.narrow {
        body = body.push(style.card(host, Length::Fill, false));
        body.push(style.card(join, Length::Fill, true))
    } else {
        body.push(
            row![
                style.card(host, Length::FillPortion(2), false),
                style.card(join, Length::FillPortion(4), true)
            ]
            .spacing(gap * 1.5),
        )
    }
}

pub(super) const ORDER_STEPS: [(OrderAction, &str, &str); 4] = [
    (
        OrderAction::Previous,
        "Previous item",
        "party-order-previous",
    ),
    (OrderAction::Next, "Next item", "party-order-next"),
    (OrderAction::Skip, "Skip for everyone", "party-order-skip"),
    (
        OrderAction::Continue,
        "Continue with eligible viewers",
        "party-order-continue",
    ),
];

fn in_room<'a>(
    state: &'a State,
    room: &'a PartySnapshot,
    style: &Style<'_>,
    mut body: Body<'a>,
) -> Body<'a> {
    let gap = style.sizes.spacing.sm;
    let running = room.timeline.rate_ppm > 0;
    let disconnected = view(state).reconnecting;
    if let Some(programme) = &room.programme
        && (!room.listed() || supports_programme_share(state))
        && (programme.live.is_none()
            || (programme.live.is_some_and(|c| c.playlist.is_some())
                && matches!(state.remote.party.page, Page::Results)))
        && !matches!(state.remote.party.page, Page::People | Page::Queue)
    {
        return choices(state, room, programme, style, body);
    }
    if let Some(p) = &room.programme {
        if room.listed() {
            body = body.push(style.detail(
                "Listed for eligible readers of the saved collection.",
            ));
        }
        if p.live.is_none()
            && (!room.listed() || supports_programme_share(state))
        {
            let people = matches!(state.remote.party.page, Page::People);
            body = body.push(
                row![
                    style.action(
                        format!("People · {}", room.members.len()),
                        Input::People,
                        "party-people",
                        if people {
                            Button::Primary
                        } else {
                            Button::Secondary
                        }
                    ),
                    style.action(
                        format!("Queue · {}", p.queue.len()),
                        Input::Queue,
                        "party-queue",
                        if !people {
                            Button::Primary
                        } else {
                            Button::Secondary
                        }
                    ),
                ]
                .spacing(gap)
                .wrap(),
            );
        }
        if let Some(name) = &p.channel {
            body = body.push(style.detail(source_name(room, name.as_str())));
        }
    }
    let playing = column![
        card_text::styled(
            None,
            room.media
                .as_ref()
                .map_or("Nothing playing", |m| m.title.as_str())
                .to_owned(),
            style.sizes.font.title_lg,
            2,
            style.colors.primary(word::text()),
            Treatment::Heading
        ),
        style.detail(state_of(state, room)),
    ]
    .spacing(gap * 0.5)
    .width(Length::Fill);
    let queue = (!room.listed() || supports_programme_share(state))
        && matches!(state.remote.party.page, Page::Queue);
    let mut transport = Vec::new();
    if room.order().is_some() && room.media.is_some() && !disconnected {
        transport.push(style.action(
            "Play on my devices",
            Input::OrderDevices(room.room, room.revision),
            "party-devices",
            Button::Secondary,
        ));
    }
    if !disconnected && room.media.is_some() {
        for (action, words, id) in ORDER_STEPS {
            if let Some(command) = room.order_step(action) {
                transport.push(style.action(
                    words,
                    Input::OrderStep(command),
                    id,
                    Button::Secondary,
                ));
            }
        }
        if view(state).browsing && room.programme.is_some() {
            transport.push(style.action(
                if room.live().is_some_and(|l| l.playlist.is_some()) {
                    "Listen here"
                } else {
                    "Watch here"
                },
                Input::Watch,
                "party-return",
                Button::Secondary,
            ));
        }
        if !queue && room.can_control() {
            transport.push(style.action(
                if room.waiting {
                    "Play anyway"
                } else if running {
                    "Pause for all"
                } else {
                    "Play for all"
                },
                Input::Toggle,
                "party-toggle",
                Button::Primary,
            ));
        }
        if let Some(live) = room.live().filter(|live| live.playlist.is_some())
            && let Some(occurrence) = room.occurrence()
        {
            transport.push(style.action(
                "Group playlist",
                Input::Catalog(
                    PartyCatalog::Playlist {
                        channel: live.channel,
                        occurrence,
                    },
                    u32::MAX,
                ),
                "party-playlist",
                Button::Secondary,
            ));
        }
        if let Some(channel) = room.live()
            && (room.shared || (room.host() && channel.playlist.is_some()))
        {
            if channel.previous {
                transport.push(style.action(
                    if channel.playlist.is_some() {
                        "Previous track"
                    } else {
                        "Previous title"
                    },
                    Input::ChannelStep(LiveNavigation::Previous),
                    "channel-previous",
                    Button::Secondary,
                ));
            }
            if channel.next {
                transport.push(style.action(
                    if channel.playlist.is_some() {
                        "Next track"
                    } else {
                        "Next title"
                    },
                    Input::ChannelStep(LiveNavigation::Next),
                    "channel-next",
                    Button::Secondary,
                ));
            }
            if channel.next_turn {
                transport.push(style.action(
                    "Next turn",
                    Input::ChannelStep(LiveNavigation::NextTurn),
                    "channel-next-turn",
                    Button::Secondary,
                ));
            }
        }
        if room.can_stop() {
            transport.push(style.action(
                "Stop for everyone",
                Input::Stop,
                "party-stop",
                Button::Secondary,
            ));
        }
    }
    let panel: Element<'a, DomainMessage> = if transport.is_empty() {
        playing.into()
    } else if style.narrow || transport.len() > 2 {
        column![
            playing,
            widget::Row::with_children(transport).spacing(gap).wrap()
        ]
        .spacing(gap)
        .into()
    } else {
        row![playing, widget::Row::with_children(transport).spacing(gap)]
            .align_y(Alignment::Center)
            .spacing(gap)
            .into()
    };
    body = body.push(style.card(panel, Length::Fill, true));
    if let Some(p) = &room.programme
        && queue
    {
        return choices(state, room, p, style, body);
    }
    if let Some(code) =
        room.code.as_ref().and_then(|v| normalized_code(v.as_str()))
        && !disconnected
    {
        let invitation = column![
            style.heading(Icon::Ticket, "Invite code"),
            style.detail("Share with people on your server.")
        ]
        .width(Length::Fill)
        .spacing(gap * 0.5);
        let value = text(format!("{} {}", &code[..3], &code[3..]))
            .font(iced::Font::MONOSPACE)
            .size(style.title * 1.12)
            .color(style.accent);
        let copy = style.action(
            if state.remote.party.copied {
                "Copied"
            } else {
                "Copy code"
            },
            Input::Copy,
            "party-copy",
            Button::Secondary,
        );
        let code: Element<'a, DomainMessage> = if style.narrow {
            column![
                invitation,
                row![value, copy]
                    .spacing(gap)
                    .align_y(Alignment::Center)
                    .wrap()
            ]
            .spacing(gap)
            .into()
        } else {
            row![invitation, value, copy]
                .spacing(gap * 2.)
                .align_y(Alignment::Center)
                .into()
        };
        body = body.push(style.card(code, Length::Fill, false));
    }
    let access = style.detail(controls_description(room));
    if room.host() && room.live().is_none() && !disconnected {
        let share = style.action(
            if room.shared {
                "Switch to host only"
            } else {
                "Let everyone control playback"
            },
            Input::Share,
            "party-share",
            Button::Secondary,
        );
        if style.narrow {
            body = body.push(column![access, share].spacing(gap));
        } else {
            body = body.push(
                row![access, Space::new().width(Length::Fill), share]
                    .align_y(Alignment::Center)
                    .spacing(gap),
            );
        }
    } else {
        body = body.push(access);
    }
    if !disconnected
        && room.media.is_some()
        && state.remote.party.bound.is_some()
    {
        let mut controls = row![style.action(
            "Resync here",
            Input::Resync,
            "party-resync",
            Button::Secondary
        )]
        .spacing(gap);
        if let Some(me) = room.members.iter().find(|m| m.yours) {
            controls = controls.push(style.detail(standing(state, me)));
        }
        body = body.push(controls.align_y(Alignment::Center).wrap());
    }
    body = body.push(
        text(format!("Screens · {} of 10", room.members.len()))
            .size(style.small)
            .color(style.secondary)
            .font(semibold()),
    );
    for (index, m) in room.members.iter().enumerate() {
        let name = format!(
            "{}{}{}",
            m.name.as_str(),
            if m.yours { " · You" } else { "" },
            if m.host { " · Host" } else { "" }
        );
        let glyph = platform(m);
        let details = row![
            icon(glyph, style.body * 1.25).color(if m.host {
                style.colors.focus(theme::design_accent())
            } else {
                style.secondary
            }),
            column![
                text(name).size(style.body).font(semibold()),
                style.detail(format!(
                    "{} {}  ·  {}",
                    m.platform.as_str(),
                    index + 1,
                    standing(state, m)
                ))
            ]
            .spacing(3)
            .width(Length::Fill)
        ]
        .spacing(gap * 1.5)
        .align_y(Alignment::Center)
        .width(Length::Fill);
        if !m.yours
            && m.can_host
            && room.host()
            && room.live().is_none()
            && m.health != PartyHealth::Reconnecting
            && !disconnected
        {
            let action = style.action(
                "Make host",
                Input::Transfer(m.id),
                format!("party-host-{}", m.id),
                Button::Secondary,
            );
            let line = row![details, action]
                .spacing(gap)
                .align_y(Alignment::Center);
            body = body.push(
                container(style.card(line, Length::Fill, false))
                    .width(Length::Fill)
                    .id(controller::member_card_id(m.id)),
            );
        } else {
            // A viewer has no transfer buttons. Give every row a real action
            // so D-pad movement can reveal the full roster, including guests.
            let expanded = state.remote.party.details == Some(m.id);
            let line = row![
                details,
                style.detail(if expanded { "Less" } else { "Details" })
            ]
            .spacing(gap)
            .align_y(Alignment::Center);
            let mut content = column![line].spacing(gap);
            if expanded {
                content = content.push(style.detail(standing_detail(state, m)));
            }
            let message = msg(Input::Details(m.id));
            let row = button(style.card(content, Length::Fill, m.yours))
                .on_press(message.clone())
                .padding(0)
                .width(Length::Fill)
                .style(theme::resolved_button_style(
                    style.colors,
                    Button::Text,
                ));
            body = body.push(surface::action(
                row,
                message,
                format!("party-screen-{}", m.id),
                &style.sizes,
                style.accent,
            ));
        }
    }
    body = body
        .push(style.detail("Audio, subtitles and volume stay on this screen."));
    if let Some(leaving) = others(room) {
        body = body.push(style.detail(leaving));
    }
    if room.host() && room.live().is_none() && !disconnected {
        body = body.push(style.action(
            "End for everyone…",
            Input::End,
            "party-end",
            Button::Danger,
        ));
    }
    body
}

pub(in crate::remote) fn panel<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    if !state.interface_mode.is_tenfoot() {
        return desktop::panel(state, content);
    }
    let style = Style::new(state);
    let sizes = style.sizes.as_ref();
    let v = view(state);
    let party = &state.remote.party;
    let mut body = column![]
        .spacing(sizes.spacing.sm * 1.4)
        .padding(2.)
        .width(Length::Fill);
    let mut footer =
        row![].spacing(sizes.spacing.sm).align_y(Alignment::Center);
    if let Some(Confirm::Groups { choices, .. }) = &party.confirm {
        body = body.push(style.heading(Icon::Users, "Choose a group"));
        for group in choices {
            body = body.push(style.action(
                listed::label(group),
                Input::ChooseGroup(group.ticket),
                format!("party-group-{}", group.ticket),
                Button::Primary,
            ));
        }
        footer = footer.push(style.action(
            "Cancel",
            Input::Back,
            "remote-close",
            Button::Secondary,
        ));
    } else if let Some(confirm) = &party.confirm {
        let (question, answer) = match confirm {
            Confirm::Groups{..}=>unreachable!(),
            Confirm::Insert{..}=>("Play this item once after the current item?".into(),"Add once for everyone"),
            Confirm::Playlist { question, .. } => {
                (question.clone(), "Play for everyone")
            }
            Confirm::End(_) => (
                "End the party and pause playback on every screen?".to_string(),
                "End party",
            ),
            Confirm::Transfer { member, .. } => {
                let name = member_name(state, *member);
                (
                    format!(
                        "Make {name} the host? They’ll control invites and can end the party."
                    ),
                    "Make host",
                )
            }
            Confirm::Receiver { offer, .. } => (offer.question().into(), offer.action()),
            Confirm::Replace(PartyRequest::JoinOrder{..}) => (
                "Some items are unavailable to you. Join and wait during those items?".into(),
                "Join anyway",
            ),
            Confirm::Replace(_) => (
                "Replace what’s playing here and join the party?".into(),
                "Replace and join",
            ),
        };
        body = body.push(text(question).size(style.body));
        footer = footer.push(style.action(
            "Cancel",
            Input::Back,
            "remote-close",
            Button::Secondary,
        ));
        if let Confirm::Insert { id, .. } = confirm
            && current(state).is_some_and(orders::can_leave)
        {
            footer = footer.push(style.action(
                "Play on my own",
                Input::OwnOrder(*id),
                "party-own",
                Button::Secondary,
            ));
        }
        if !matches!(confirm, Confirm::Insert { .. })
            || current(state).is_some_and(PartySnapshot::can_control)
        {
            footer = footer.push(style.action(
                answer,
                match confirm {
                    Confirm::Insert { id, .. }
                    | Confirm::Receiver { id, .. }
                    | Confirm::Playlist { id, .. } => Input::ConfirmTrack(*id),
                    _ => Input::Confirm,
                },
                "party-confirm",
                Button::Primary,
            ));
        }
    } else {
        let message = party.notice.or_else(|| v.problem.map(problem));
        body = body
            .push(ferrex_player_kit::field::guidance(&sizes.kit(), message));
        body = if let Some(room) = &v.current {
            if admitting(state) {
                body.push(style.detail(if v.reconnecting {
                    away(state)
                } else {
                    "Opening this title on your screen…"
                }))
            } else {
                in_room(state, room, &style, body)
            }
        } else {
            lobby(state, &style, body)
        };
        footer = footer.push(style.action(
            if admitting(state) {
                "Cancel"
            } else if !matches!(party.page, Page::People) {
                "Back"
            } else {
                "Back to devices"
            },
            Input::Back,
            "remote-close",
            Button::Secondary,
        ));
        if v.current.is_none() && v.available && !admitting(state) {
            footer = footer.push(style.action(
                "Refresh parties",
                Input::Refresh,
                "party-refresh",
                Button::Text,
            ));
        }
        if let Some(room) = v.current.as_ref()
            && !admitting(state)
            && matches!(party.page, Page::People)
        {
            footer = footer.push(style.action(
                leave_label(room),
                Input::Leave,
                "party-leave",
                Button::Text,
            ));
        }
    }
    let mut header = row![
        icon(Icon::Users, style.title).color(style.accent),
        text(panel_title(state)).size(style.title).font(semibold()),
        Space::new().width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(sizes.spacing.sm);
    if party.confirm.is_none() && !admitting(state) {
        header = header.push(style.action(
            "Close",
            Input::Close,
            "party-close",
            Button::Text,
        ));
    }
    let dialog = container(
        PinnedPanel::new(
            scrollable(body)
                .id("party-body")
                .direction(form_scrollbar(sizes))
                .height(Length::Shrink),
            footer.wrap(),
        )
        .header(header)
        .spacing(sizes.spacing.sm * 1.5),
    )
    .id("party-dialog")
    .width(sizes.scale(if party.confirm.is_some() || admitting(state) {
        610.
    } else {
        930.
    }))
    .max_height((state.window_size.height - style.pad * 2.).max(1.))
    .padding(style.pad)
    .style(theme::resolved_modal_style(style.colors));
    let modal = widget::opaque(
        container(dialog)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(style.pad)
            .style(theme::resolved_modal_backdrop(style.colors)),
    );
    widget::stack![content, remote_scope::controller_scope(state, modal)].into()
}

pub(in crate::remote) fn indicator<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let v = view(state);
    let p = &state.domains.player.state;
    if v.joining
        && let Some((token, label)) = pending_listener(state)
    {
        let sizes = surface::panel_sizes(state);
        let cancel = ferrex_player_kit::action(&sizes.kit(), label)
            .id("cancel-listening-check")
            .on_press(msg(Input::CancelChannel(token)));
        return with_line(state, content, cancel);
    }
    if v.joining
        && let Some(pending) = state.remote.party.tuning.as_ref()
    {
        let sizes = surface::panel_sizes(state);
        let cancel = ferrex_player_kit::action(
            &sizes.kit(),
            "Checking playback…  Cancel",
        )
        .id("cancel-channel-check")
        .on_press(msg(Input::CancelChannel(pending.token)));
        return with_line(state, content, cancel);
    }
    if v.channel_viewers > 0 && p.controls && !active(state) {
        let sizes = surface::panel_sizes(state);
        // As large as the party's own line, but bare.
        let size = if state.interface_mode.is_tenfoot() {
            sizes.font.subtitle
        } else {
            sizes.scale(14.)
        };
        let words = text(format!(
            "You’re hosting  ·  {} watching",
            v.channel_viewers + 1
        ));
        return with_line(state, content, words.size(size).font(semibold()));
    }
    let Some(room) = current(state) else {
        return content;
    };
    if v.browsing {
        return content;
    }
    // A film that goes on needs no word about the connection.
    let important =
        room.waiting || v.reconnecting && restart::stands_still(state);
    if !important && !p.controls {
        return content;
    }
    let status = if v.reconnecting {
        away(state)
    } else if room.waiting {
        "Waiting for buffering…"
    } else {
        room.members
            .iter()
            .find(|m| m.yours)
            .map_or("Opening…", |m| health(m.health))
    };
    let title = match room.live().and_then(|l| l.playlist) {
        Some(list) if list.personal_queue => "My devices",
        Some(_) => "Group listening",
        None => match (room.live().is_some(), room.shared) {
            (true, true) => "Watching together",
            (true, false) => "Following host",
            (false, _) => "Watch party",
        },
    };
    let words = format!("{title}  ·  {}  ·  {}", room.members.len(), status);
    let sizes = surface::panel_sizes(state);
    let badge = if state.interface_mode.is_tenfoot() {
        Style::new(state).action(
            words,
            Input::Open,
            "party-status",
            Button::Secondary,
        )
    } else {
        ferrex_player_kit::action(&sizes.kit(), words)
            .icon(Icon::Users)
            .id("party-status")
            .on_press(msg(Input::Open))
            .into()
    };
    with_line(state, content, badge)
}

/// Puts a line over the player. In a window the title of the film is at the
/// top, with the note about the film below it when there is one, so the line
/// comes after both. It stays there while the controls are hidden, so that it
/// does not jump. A short notice about the tracks shows in the same place for
/// a few seconds, and the line waits until it is gone.
fn with_line<'a>(
    state: &State,
    content: Element<'a, DomainMessage>,
    line: impl Into<Element<'a, DomainMessage>>,
) -> Element<'a, DomainMessage> {
    let p = &state.domains.player.state;
    let sizes = surface::panel_sizes(state);
    let top = if state.interface_mode.is_tenfoot() {
        sizes.spacing.md
    } else {
        // An open menu keeps such a notice out of sight.
        let menu = p.menu_is_open() && !p.show_quality_scale;
        if p.track_notification.is_some() && !menu {
            // Still a stack, so that the player keeps its place in it.
            return widget::stack![content].into();
        }
        sizes.scale(56. + p.film_note().map_or(0., |_| 20.))
    };
    let place = iced::Padding::from([0., sizes.spacing.sm]).top(top);
    widget::stack![
        content,
        container(line).center_x(Length::Fill).padding(place)
    ]
    .into()
}

fn choices<'a>(
    state: &'a State,
    room: &'a PartySnapshot,
    programme: &'a PartyProgramme,
    style: &Style<'_>,
    mut body: Body<'a>,
) -> Body<'a> {
    let v = view(state);
    let gap = style.sizes.spacing.sm;
    if v.reconnecting {
        return body.push(style.detail(away(state)));
    }
    match &state.remote.party.page {
        Page::Queue => {
            body = body.push(
                row![
                    style.action(
                        "Find a title",
                        Input::Find,
                        "party-find",
                        Button::Primary
                    ),
                    style.action(
                        "Channels",
                        Input::Catalog(PartyCatalog::Channels, 0),
                        "party-channels",
                        Button::Secondary
                    ),
                ]
                .spacing(gap),
            );
            if programme.queue.is_empty() {
                return body.push(style.detail("The queue is empty. Anyone can add a title. The host chooses when to start."));
            }
            for (i, item) in programme.queue.iter().enumerate() {
                let title = item
                    .title
                    .clone()
                    .unwrap_or_else(|| Text::new("Unavailable title").unwrap());
                let label = format!(
                    "{}  ·  {}{}",
                    i + 1,
                    if item.channel { "Channel · " } else { "" },
                    title.as_str()
                );
                body = body.push(style.action(
                    label,
                    Input::Select(PartyResult {
                        title,
                        choice: PartyChoice::Queued { entry: item.id },
                    }),
                    format!("party-entry-{}", item.id),
                    Button::Secondary,
                ));
            }
            body = body.push(style.detail(if room.host() {
                "Select a title to play, move or remove it. The queue advances when playback finishes."
            } else {"Everyone can add titles. The host manages the order."}));
        }
        Page::Find => {
            let query = &state.remote.party.query;
            let search = Input::Catalog(
                PartyCatalog::Titles {
                    query: Text::new(query.trim()).unwrap(),
                },
                0,
            );
            body = body
                .push(text("Find a movie, series or episode").size(style.body));
            let field = text_input("Title", query)
                .id("party-query")
                .on_input(|t| msg(Input::Query(t)))
                .style(theme::resolved_input_style(
                    style.colors,
                    theme::TextInput::style(),
                ))
                .size(style.body)
                .padding(style.sizes.scale(12.));
            let field = if query.trim().is_empty() {
                field
            } else {
                field.on_submit(msg(search.clone()))
            };
            let submit =
                style.action("Search", search, "party-search", Button::Primary);
            // Up from the start of the keyboard should submit the query.
            let controls = row![submit, field];
            body = body.push(controls.align_y(Alignment::Center).spacing(gap));
            for row in ["ABCDEFGH", "IJKLMNOP", "QRSTUVWX", "YZ012345", "6789"]
            {
                let mut letters = row![].spacing(gap);
                for c in row.chars() {
                    letters = letters.push(style.action(
                        c.to_string(),
                        Input::Letter(c),
                        format!("party-letter-{c}"),
                        Button::Secondary,
                    ));
                }
                if row == "6789" {
                    letters = letters
                        .push(style.action(
                            "Space",
                            Input::Letter(' '),
                            "party-space",
                            Button::Secondary,
                        ))
                        .push(style.action(
                            "Delete",
                            Input::Letter('\u{8}'),
                            "party-delete",
                            Button::Secondary,
                        ));
                }
                body = body.push(letters.wrap());
            }
        }
        Page::Results => {
            if v.searching && !state.remote.party.show_previous {
                return body.push(style.detail("Finding titles…"));
            }
            let Some(page) = programme::page(state) else {
                return body;
            };
            let heading = match &page.catalog {
                PartyCatalog::Playlist { .. } => "Group playlist".into(),
                PartyCatalog::Channels => "Your channels".into(),
                PartyCatalog::Episodes { .. } => "Choose an episode".into(),
                PartyCatalog::Titles { query } => {
                    format!("Results for “{}”", query.as_str())
                }
            };
            body = body.push(text(heading).size(style.sizes.font.title));
            if page.results.is_empty() {
                body = body.push(style.detail(
                    if matches!(page.catalog, PartyCatalog::Channels) {
                        "No saved channels are available on this account."
                    } else if matches!(
                        page.catalog,
                        PartyCatalog::Playlist { .. }
                    ) {
                        "No tracks are available on this page."
                    } else {
                        "No playable titles found. Try another search."
                    },
                ));
            }
            for (index, item) in page.results.iter().enumerate() {
                let label = match item.choice {
                    PartyChoice::Queued { entry }
                        if room
                            .live()
                            .and_then(|v| v.playlist)
                            .is_some_and(|v| v.entry == entry) =>
                    {
                        format!("{}  ·  Now playing", item.title.as_str())
                    }
                    PartyChoice::Series { .. } => {
                        format!("{}  ·  Episodes ›", item.title.as_str())
                    }
                    _ => item.title.as_str().to_owned(),
                };
                body = body.push(style.action(
                    label,
                    Input::Select(item.clone()),
                    format!("party-result-{index}"),
                    Button::Secondary,
                ));
            }
            if page.offset > 0 {
                body = body.push(style.action(
                    "Previous page",
                    Input::Catalog(
                        page.catalog.clone(),
                        page.offset.saturating_sub(PARTY_PAGE_SIZE as u32),
                    ),
                    "party-previous",
                    Button::Text,
                ));
            }
            if page.more {
                body = body.push(style.action(
                    "Next page",
                    Input::Catalog(
                        page.catalog.clone(),
                        page.offset + PARTY_PAGE_SIZE as u32,
                    ),
                    "party-next",
                    Button::Text,
                ));
            }
        }
        Page::Selection(result) => {
            body = body
                .push(text(result.title.as_str()).size(style.sizes.font.title));
            if v.choosing {
                return body
                    .push(style.detail("Checking access on every screen…"));
            }
            let queued = if let PartyChoice::Queued { entry } = result.choice {
                let Some(index) =
                    programme.queue.iter().position(|e| e.id == entry)
                else {
                    return body.push(
                        style.detail("That title is no longer in the queue."),
                    );
                };
                Some((index, entry))
            } else {
                None
            };
            if matches!(result.choice, PartyChoice::Channel { .. })
                || queued.is_some_and(|(i, _)| programme.queue[i].channel)
            {
                body = body.push(style.detail(
                    "This party uses its own copy of the channel lineup.",
                ));
            }
            if let Some(action) = orders::solo_action(room, &result.choice) {
                body = body.push(style.action(
                    "Play on my own",
                    action,
                    "party-own",
                    Button::Secondary,
                ));
            }
            if room.host() && room.order().is_none() {
                body = body.push(style.action(
                    "Play for everyone",
                    Input::Choose(true),
                    "party-play-now",
                    Button::Primary,
                ));
            }
            if let Some((index, entry)) = queued {
                if room.host() {
                    let mut actions = row![].spacing(gap);
                    if index > 0 {
                        actions = actions.push(style.action(
                            "Move up",
                            Input::Edit(entry, PartyEdit::Earlier),
                            "party-earlier",
                            Button::Secondary,
                        ));
                    }
                    if index + 1 < programme.queue.len() {
                        actions = actions.push(style.action(
                            "Move down",
                            Input::Edit(entry, PartyEdit::Later),
                            "party-later",
                            Button::Secondary,
                        ));
                    }
                    body = body.push(actions.wrap()).push(style.action(
                        "Remove from queue",
                        Input::Edit(entry, PartyEdit::Remove),
                        "party-remove",
                        Button::Text,
                    ));
                } else {
                    body = body.push(
                        style.detail("The host controls playback order."),
                    );
                }
            } else if room.order().is_none()
                || (room.can_control()
                    && matches!(result.choice, PartyChoice::Item { .. }))
            {
                body = body.push(style.action(
                    if room.order().is_some() {
                        "Add once for everyone"
                    } else {
                        "Add to queue"
                    },
                    Input::Choose(false),
                    "party-add",
                    Button::Secondary,
                ));
            }
        }
        Page::People => {}
    }
    body
}
