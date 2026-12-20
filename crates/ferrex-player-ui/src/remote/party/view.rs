//! One measured focus scope for mouse, keyboard, gamepad and couch mode.
use super::*;
use crate::{
    domains::ui::{
        shell_ui::remote_scope,
        theme::{self, Button, MediaServerTheme as Palette},
        views::components::primitives::PinnedPanel,
        widgets::keyboard_action::{
            keyboard_action_with_id, keyboard_action_with_id_and_focus_ring,
        },
    },
    infra::design_tokens::{SizeProvider, SurfaceTokens},
};
use iced::{
    Alignment, Element, Length,
    widget::{
        self, Space, button, column, container, row, scrollable, text,
        text_input,
    },
};

fn msg(input: Input) -> DomainMessage {
    DomainMessage::Remote(Message::Party(Box::new(input)))
}

fn health(health: PartyHealth) -> &'static str {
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

fn status_detail(health: PartyHealth) -> &'static str {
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
            "This screen follows the party clock, but the player can’t verify precise timing."
        }
        PartyHealth::Buffering => {
            "This player needs more video. A sustained stall can pause the party."
        }
        PartyHealth::Reconnecting => {
            "This screen is paused while it reconnects to the server."
        }
    }
}

fn problem(reason: PartyProblem) -> &'static str {
    match reason {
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

struct Style<'s> {
    sizes: &'s SizeProvider,
    colors: SurfaceTokens,
    body: f32,
    title: f32,
    secondary: iced::Color,
}

impl<'s> Style<'s> {
    fn new(state: &'s State) -> Self {
        let sizes = &state.domains.ui.state.size_provider;
        let colors = SurfaceTokens::from_sizes(sizes);
        let tv = state.interface_mode.is_tenfoot();
        Self {
            sizes,
            colors,
            body: if tv {
                sizes.font.subtitle
            } else {
                sizes.font.body
            },
            title: if tv {
                sizes.font.display
            } else {
                sizes.font.title
            },
            secondary: colors.secondary(Palette::TEXT_SECONDARY),
        }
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
        let message = msg(message);
        let primary = matches!(role, Button::Primary);
        let b = button(text(label.into()).size(self.body))
            .width(width)
            .on_press(message.clone())
            .padding([self.sizes.scale(10.), self.sizes.scale(15.)])
            .style(theme::resolved_button_style(self.colors, role));
        if primary {
            keyboard_action_with_id_and_focus_ring(
                b,
                message,
                self.sizes.scale,
                id,
                Palette::BLACK,
            )
        } else {
            keyboard_action_with_id(b, message, self.sizes.scale, id)
        }
    }

    fn detail<'a>(
        &self,
        copy: impl Into<String>,
    ) -> Element<'a, DomainMessage> {
        text(copy.into())
            .size(self.body)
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
    if playing_here(state).is_some() {
        body = body.push(style.action(
            "Start a party here", Input::Start, "party-start", Button::Primary,
        ))
            .push(style.detail("Pauses this scene while people join. Everyone can control playback until you switch to host only."));
    } else if v.continuous
        && state.domains.player.state.current_media_id.is_none()
    {
        body = body
            .push(style.action(
                "Start a party",
                Input::Start,
                "party-start",
                Button::Primary,
            ))
            .push(style.detail(
                "Invite people first, then pick a movie, episode or channel.",
            ));
    } else {
        body = body.push(
            style.detail("Play a movie or episode here to host a party."),
        );
    }
    if !v.rooms.is_empty() {
        body = body.push(text("On your devices").size(style.body));
        for room in &v.rooms {
            body = body.push(style.action(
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
    body = body
        .push(text("Join with a code").size(style.sizes.font.title))
        .push(style.detail("Use the host’s six characters on this server."));
    let code = &state.remote.party.code;
    if state.interface_mode.is_tenfoot() {
        let mut characters = code
            .chars()
            .chain(std::iter::repeat('·'))
            .take(6)
            .collect::<Vec<_>>();
        characters.insert(3, ' ');
        let characters: String = characters.into_iter().collect();
        body = body.push(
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
                style.action(
                    "Join",
                    Input::Join,
                    "party-join",
                    Button::Primary
                )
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
                .width(style.sizes.scale(58.))
                .padding(style.sizes.scale(10.))
                .style(theme::resolved_button_style(
                    style.colors,
                    Button::Secondary,
                ))
                .on_press(message.clone());
                keys = keys.push(keyboard_action_with_id(
                    button,
                    message,
                    style.sizes.scale,
                    format!("party-key-{key}"),
                ));
            }
            body = body.push(keys.wrap());
        }
    } else {
        body = body.push(
            row![
                text_input("Party code", code)
                    .id("party-code")
                    .style(theme::resolved_input_style(
                        style.colors,
                        theme::TextInput::style(),
                    ))
                    .on_input(|v| msg(Input::Code(v)))
                    .on_submit(msg(Input::Join))
                    .font(iced::Font::MONOSPACE)
                    .size(style.body)
                    .padding(style.sizes.scale(12.)),
                style.action(
                    "Join",
                    Input::Join,
                    "party-join",
                    Button::Primary
                )
            ]
            .align_y(Alignment::Center)
            .spacing(gap),
        );
    }
    body.push(style.action(
        "Refresh my devices",
        Input::Refresh,
        "party-refresh",
        Button::Text,
    ))
}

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
        && !matches!(state.remote.party.page, Page::People | Page::Queue)
    {
        return choices(state, room, programme, style, body);
    }
    let status = if disconnected {
        "Reconnecting… Playback is paused on this screen."
    } else if room.programme.as_ref().is_some_and(|p| p.blocked) {
        "The next title couldn’t play on every screen. Check the queue or choose another title."
    } else if room.media.is_none() {
        "Everyone stays in the party between titles."
    } else if room.waiting {
        "Waiting for buffering to finish. Playback will resume together."
    } else if state.remote.party.loading.is_some() {
        "Opening this title on your screen…"
    } else if running {
        "Playing together"
    } else {
        "Paused"
    };
    if let Some(p) = &room.programme {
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
        if let Some(name) = &p.channel {
            body =
                body.push(style.detail(format!("Channel · {}", name.as_str())));
        }
    }
    body = body.push(
        row![
            text(
                room.media
                    .as_ref()
                    .map_or("Nothing playing", |m| m.title.as_str())
            )
            .size(style.sizes.font.title),
            style.detail(status),
        ]
        .spacing(style.sizes.spacing.md)
        .align_y(Alignment::Center)
        .wrap(),
    );
    if !disconnected && room.media.is_some() && room.programme.is_some() {
        let mut actions = row![].spacing(gap);
        if view(state).browsing {
            actions = actions.push(style.action(
                "Return to playback",
                Input::Watch,
                "party-return",
                Button::Primary,
            ));
        }
        if room.host() {
            actions = actions.push(style.action(
                "Stop for everyone",
                Input::Stop,
                "party-stop",
                Button::Secondary,
            ));
        }
        if view(state).browsing || room.host() {
            body = body.push(actions.wrap());
        }
    }
    if let Some(p) = &room.programme
        && matches!(state.remote.party.page, Page::Queue)
    {
        return choices(state, room, p, style, body);
    }
    if let Some(code) =
        room.code.as_ref().and_then(|v| normalized_code(v.as_str()))
        && !disconnected
    {
        body = body
            .push(
                row![
                    text(format!("{}  {}", &code[..3], &code[3..]))
                        .font(iced::Font::MONOSPACE)
                        .size(style.title * 1.3),
                    style.action(
                        if state.remote.party.copied {
                            "Copied"
                        } else {
                            "Copy code"
                        },
                        Input::Copy,
                        "party-copy",
                        Button::Secondary
                    )
                ]
                .spacing(gap)
                .align_y(Alignment::Center)
                .wrap(),
            )
            .push(style.detail("Share this code with people on your server."));
    }
    if !disconnected && room.media.is_some() {
        let mut actions = row![].spacing(gap);
        if room.can_control() {
            actions = actions.push(style.action(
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
        if state.remote.party.bound.is_some() {
            actions = actions.push(style.action(
                "Resync here",
                Input::Resync,
                "party-resync",
                Button::Secondary,
            ));
            if let Some(me) = room.members.iter().find(|m| m.yours) {
                actions = actions.push(style.detail(health(me.health)));
            }
        }
        body = body.push(actions.align_y(Alignment::Center).wrap());
    }
    body = body.push(style.detail(if room.shared {
        "Everyone can play, pause and seek."
    } else {
        "Only the host can control playback."
    }));
    if room.host() && !disconnected {
        body = body.push(style.action(
            if room.shared {
                "Switch to host only"
            } else {
                "Let everyone control playback"
            },
            Input::Share,
            "party-share",
            Button::Secondary,
        ));
    }
    body = body.push(
        text(format!("Screens  ·  {} of 10", room.members.len()))
            .size(style.body),
    );
    for (index, m) in room.members.iter().enumerate() {
        let name = format!(
            "{}{}{}",
            m.name.as_str(),
            if m.yours { " · You" } else { "" },
            if m.host { " · Host" } else { "" }
        );
        let details = column![
            text(name).size(style.body),
            style.detail(format!(
                "{} {}  ·  {}",
                m.platform.as_str(),
                index + 1,
                health(m.health)
            ))
        ]
        .spacing(3)
        .width(Length::Fill);
        if !m.yours
            && m.can_host
            && room.host()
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
            body = body
                .push(container(line).padding([gap, 0.0]).width(Length::Fill));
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
                content = content.push(style.detail(status_detail(m.health)));
            }
            let message = msg(Input::Details(m.id));
            let row = button(content)
                .on_press(message.clone())
                .padding(gap)
                .width(Length::Fill)
                .style(theme::resolved_button_style(
                    style.colors,
                    Button::Text,
                ));
            body = body.push(keyboard_action_with_id(
                row,
                message,
                style.sizes.scale,
                format!("party-screen-{}", m.id),
            ));
        }
    }
    body = body
        .push(style.detail("Audio, subtitles and volume stay on this screen."));
    if room.host() {
        if room.members.len() > 1 {
            body = body.push(style.detail(
                if room.members.iter().any(|m| !m.yours && m.can_host) {
                    "If you leave, another screen will host."
                } else {
                    "Leaving ends the party. No other screen can host."
                },
            ));
        }
        if !disconnected {
            body = body.push(style.action(
                "End for everyone…",
                Input::End,
                "party-end",
                Button::Danger,
            ));
        }
    }
    body
}

pub(in crate::remote) fn panel<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let style = Style::new(state);
    let sizes = style.sizes;
    let v = view(state);
    let party = &state.remote.party;
    let mut body = column![]
        .spacing(if state.interface_mode.is_tenfoot() {
            sizes.spacing.sm
        } else {
            sizes.spacing.md
        })
        .padding(sizes.spacing.sm)
        .width(Length::Fill);
    let mut footer =
        row![].spacing(sizes.spacing.sm).align_y(Alignment::Center);
    if let Some(confirm) = &party.confirm {
        let (question, answer) = match confirm {
            Confirm::End(_) => (
                "End the party and pause playback on every screen?".to_string(),
                "End party",
            ),
            Confirm::Transfer { member, .. } => {
                let name = current(state)
                    .and_then(|room| {
                        room.members
                            .iter()
                            .enumerate()
                            .find(|(_, m)| m.id == *member)
                    })
                    .map_or_else(
                        || "the selected screen".into(),
                        |(index, m)| {
                            format!(
                                "{} on {} {}",
                                m.name.as_str(),
                                m.platform.as_str(),
                                index + 1
                            )
                        },
                    );
                (
                    format!(
                        "Make {name} the host? They’ll control invites and can end the party."
                    ),
                    "Make host",
                )
            }
            Confirm::Replace(_) => (
                "Replace what’s playing here and join the party?".into(),
                "Replace and join",
            ),
        };
        body = body.push(text(question).size(style.body));
        footer = footer
            .push(style.action(
                "Cancel",
                Input::Back,
                "remote-close",
                Button::Secondary,
            ))
            .push(style.action(
                answer,
                Input::Confirm,
                "party-confirm",
                Button::Primary,
            ));
    } else {
        if let Some(message) = party.notice.or_else(|| v.problem.map(problem)) {
            body = body.push(text(message).size(style.body));
        }
        body = if let Some(room) = &v.current {
            if admitting(state) {
                body.push(style.detail(if v.reconnecting {
                    "Reconnecting…"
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
        if v.current.is_some()
            && !admitting(state)
            && matches!(party.page, Page::People)
        {
            footer = footer.push(style.action(
                "Leave party",
                Input::Leave,
                "party-leave",
                Button::Text,
            ));
        }
    }
    let mut header = row![
        text("Watch party").size(style.title),
        Space::new().width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(sizes.spacing.sm);
    if party.confirm.is_none() && !admitting(state) {
        header = header.push(style.action(
            "Close",
            Input::Close,
            "party-close",
            Button::Secondary,
        ));
    }
    let dialog = container(
        PinnedPanel::new(
            scrollable(body).id("party-body").height(Length::Shrink),
            footer.wrap(),
        )
        .header(header)
        .spacing(sizes.spacing.md),
    )
    .id("party-dialog")
    .width(sizes.scale(if state.interface_mode.is_tenfoot() {
        680.
    } else {
        540.
    }))
    .max_height((state.window_size.height - sizes.spacing.lg * 2.).max(1.))
    .padding(sizes.spacing.lg)
    .style(theme::resolved_modal_style(style.colors));
    let modal = widget::opaque(
        container(dialog)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(sizes.spacing.md)
            .style(theme::resolved_modal_backdrop(style.colors)),
    );
    widget::stack![content, remote_scope::controller_scope(state, modal)].into()
}

pub(in crate::remote) fn indicator<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some(room) = current(state) else {
        return content;
    };
    let v = view(state);
    let p = &state.domains.player.state;
    if v.browsing {
        return content;
    }
    let important = v.reconnecting || room.waiting;
    if !important && !p.controls {
        return content;
    }
    let status = if v.reconnecting {
        "Reconnecting…"
    } else if room.waiting {
        "Waiting for buffering…"
    } else {
        room.members
            .iter()
            .find(|m| m.yours)
            .map_or("Opening…", |m| health(m.health))
    };
    let style = Style::new(state);
    let badge = style.action(
        format!("Watch party  ·  {}  ·  {}", room.members.len(), status),
        Input::Open,
        "party-status",
        Button::Secondary,
    );
    widget::stack![
        content,
        container(badge)
            .center_x(Length::Fill)
            .padding([style.sizes.spacing.md, style.sizes.spacing.sm])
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
        return body.push(style.detail("Reconnecting…"));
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
            // Up from the start of the TV keyboard should submit the query.
            // In the editor Left and Right move the caret.
            let controls = if state.interface_mode.is_tenfoot() {
                row![submit, field]
            } else {
                row![field, submit]
            };
            body = body.push(controls.align_y(Alignment::Center).spacing(gap));
            if state.interface_mode.is_tenfoot() {
                for row in
                    ["ABCDEFGH", "IJKLMNOP", "QRSTUVWX", "YZ012345", "6789"]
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
        }
        Page::Results => {
            if v.searching && !state.remote.party.show_previous {
                return body.push(style.detail("Finding titles…"));
            }
            let Some(page) = programme::page(state) else {
                return body;
            };
            let heading = match &page.catalog {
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
                    } else {
                        "No playable titles found. Try another search."
                    },
                ));
            }
            for (index, item) in page.results.iter().enumerate() {
                let label = match item.choice {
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
            if room.host() {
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
            } else {
                body = body.push(style.action(
                    "Add to queue",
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
