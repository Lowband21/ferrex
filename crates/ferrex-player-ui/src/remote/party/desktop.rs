//! A watch party on the desktop. It says and offers the same as on the
//! television.
use super::view::{
    away, hosting, member_name, others, own_rooms, platform, state_of,
};
use super::*;
use crate::remote::surface::{apart, fact, group, line, over, remark, stage};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action,
    action::Action,
    actions, cell, dialog,
    dialog::Dialog,
    entry, field, icon, label,
    notice::working,
    paint::{Paint, Side},
    pin, prose, space, surface, switch, tabs, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{self, Column, Row, container},
};

type View<'a> = Element<'a, DomainMessage>;

fn msg(input: Input) -> DomainMessage {
    DomainMessage::Remote(Message::Party(Box::new(input)))
}

fn step<'a>(
    kit: &Kit,
    words: impl Into<String>,
    input: Input,
    id: impl Into<widget::Id>,
) -> Action<'a, DomainMessage> {
    action(kit, words.into()).id(id).on_press(msg(input))
}

pub(super) fn panel<'a>(state: &'a State, content: View<'a>) -> View<'a> {
    let kit = state.domains.ui.state.size_provider.kit();
    let party = &state.remote.party;
    let dialog = if let Some(confirm) = &party.confirm {
        asking(state, &kit, confirm)
    } else if admitting(state) {
        opening(state, &kit)
    } else if let Some(room) = current(state) {
        in_room(state, &kit, room)
    } else {
        lobby(state, &kit)
    };
    let dialog = container(Element::from(dialog)).id("party-dialog");
    let name = match party.page {
        Page::People => "party-people",
        Page::Results if view(state).searching => "party-searching",
        // Whoever looks at a title comes back to where it is in its list.
        _ => "party-titles",
    };
    over(state, content, name, dialog)
}

/// What is asked before something happens on more screens than this one, or
/// before a party takes the place of what plays here.
fn asking<'a>(
    state: &State,
    kit: &Kit,
    confirm: &Confirm,
) -> Dialog<'a, DomainMessage> {
    if let Confirm::Groups { choices, .. } = confirm {
        let mut panel = dialog(kit, "Choose a group", msg(Input::Back))
            .scrolls("party-body")
            .action(step(kit, "Cancel", Input::Back, "remote-close"));
        for group in choices {
            panel = panel.push(step(
                kit,
                listed::label(group),
                Input::ChooseGroup(group.ticket),
                format!("party-group-{}", group.ticket),
            ));
        }
        return panel;
    }
    if let Confirm::Insert { id, .. } = confirm {
        let mut dialog=dialog(kit,"Play this item?",msg(Input::Back))
            .say("An addition plays once after the current item. It won’t change the original collection.")
            .scrolls("party-body")
            .action(step(kit,"Cancel",Input::Back,"remote-close"));
        if current(state).is_some_and(orders::can_leave) {
            dialog = dialog.action(step(
                kit,
                "Play on my own",
                Input::OwnOrder(*id),
                "party-own",
            ));
        }
        if current(state).is_some_and(PartySnapshot::can_control) {
            dialog = dialog.action(
                step(
                    kit,
                    "Add once for everyone",
                    Input::ConfirmTrack(*id),
                    "party-confirm",
                )
                .lead(),
            );
        }
        return dialog;
    }
    let (title, words, answer) = match confirm {
        Confirm::Groups { .. } | Confirm::Insert { .. } => unreachable!(),
        Confirm::Receiver { offer, id, .. } => (
            if matches!(offer, orders::Offer::Promote(..)) {
                "Add a device?"
            } else if matches!(offer, orders::Offer::List(..)) {
                "Play together?"
            } else {
                "Join the group?"
            }
            .to_owned(),
            offer.question(),
            step(
                kit,
                offer.action(),
                Input::ConfirmTrack(*id),
                "party-confirm",
            )
            .lead(),
        ),
        Confirm::Playlist {
            question,
            id,
            request: PartyRequest::OrderStep { .. },
        } => (
            question.clone(),
            "This changes the item on every participating screen.",
            step(
                kit,
                "Play for everyone",
                Input::ConfirmTrack(*id),
                "party-confirm",
            )
            .lead(),
        ),
        Confirm::Playlist { question, id, .. } => (
            question.clone(),
            "Everyone will move to this track.",
            step(
                kit,
                "Play for everyone",
                Input::ConfirmTrack(*id),
                "party-confirm",
            )
            .lead(),
        ),
        Confirm::End(_) => (
            "End the party?".to_owned(),
            "Playback pauses on every screen.",
            step(kit, "End for everyone", Input::Confirm, "party-confirm")
                .danger(),
        ),
        Confirm::Transfer { member, .. } => (
            format!("Make {} the host?", member_name(state, *member)),
            "They control invites and can end the party.",
            step(kit, "Make host", Input::Confirm, "party-confirm").lead(),
        ),
        Confirm::Replace(PartyRequest::JoinOrder { .. }) => (
            "Join with limited access?".to_owned(),
            "Some items are unavailable to you. If the group plays one, you’ll wait until the next available item.",
            step(kit, "Join anyway", Input::Confirm, "party-confirm").lead(),
        ),
        Confirm::Replace(_) => (
            "Join the party?".to_owned(),
            "It takes the place of what is playing here.",
            step(kit, "Replace and join", Input::Confirm, "party-confirm")
                .lead(),
        ),
    };
    dialog(kit, title, msg(Input::Back))
        .say(words)
        .scrolls("party-body")
        .action(step(kit, "Cancel", Input::Back, "remote-close"))
        .action(answer)
}

/// The server or the player is still busy letting this screen in.
fn opening<'a>(state: &State, kit: &Kit) -> Dialog<'a, DomainMessage> {
    let v = view(state);
    let words = if v.reconnecting {
        away(state)
    } else if v.current.is_some() {
        "Opening this title on your screen…"
    } else {
        "Checking access to this title…"
    };
    dialog(kit, super::view::panel_title(state), msg(Input::Back))
        .push(waiting(kit, words))
        .scrolls("party-body")
        .action(step(kit, "Cancel", Input::Back, "remote-close"))
}

fn waiting<'a>(kit: &Kit, words: &'static str) -> View<'a> {
    Row::new()
        .push(working(kit))
        .push(prose(kit, words, Type::Body, Ink::Soft).width(Length::Fill))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center)
        .into()
}

/// The frame of every page, with the way back as its first action.
fn page<'a>(state: &'a State, kit: &Kit) -> Dialog<'a, DomainMessage> {
    let party = &state.remote.party;
    let back = if matches!(party.page, Page::People) {
        "Back to devices"
    } else {
        "Back"
    };
    let close = step(kit, "Close", Input::Close, "party-close");
    let wrong = party.notice.or_else(|| view(state).problem.map(problem));
    dialog(kit, super::view::panel_title(state), msg(Input::Back))
        .corner(close.only_icon(Icon::X))
        .problem(wrong)
        .flush()
        .scrolls("party-body")
        .width(620.0)
        .action(step(kit, back, Input::Back, "remote-close"))
}

fn lobby<'a>(state: &'a State, kit: &Kit) -> Dialog<'a, DomainMessage> {
    let page = page(state, kit).width(540.0);
    if !view(state).available {
        let words = if state.remote.linked {
            "This server doesn’t support watch parties yet."
        } else {
            "Waiting for a connection to the server…"
        };
        return page.push(stage(kit, remark(kit, Icon::Info, words)));
    }
    let (words, start) = hosting(state);
    let start = start.map(|words| {
        step(kit, words, Input::Start, "party-start").icon(Icon::Plus)
    });
    let code = state.remote.party.code.as_str();
    let join = step(kit, "Join", Input::Join, "party-join").lead();
    let join = if code.len() < 6 {
        join.on_press_maybe(None)
    } else {
        join
    };
    let code = pin(kit, code, 6..=6)
        .code()
        .id("party-code")
        .on_input(|code| msg(Input::Code(code)))
        .on_submit(msg(Input::Join))
        .then(join);
    let mut page = page
        .push(stage(kit, way(kit, "Invite people", words, start)))
        .push(line(
            kit,
            way(
                kit,
                "Join with a code",
                "Enter the six characters from your host.",
                Some(code),
            ),
        ));
    let rooms = own_rooms(state);
    if !rooms.is_empty() {
        page = page.push(group(kit, "Other watch parties", None));
    }
    for room in rooms {
        let join = Input::JoinOwn(room.room);
        let row = entry(kit, format!("Join {}", room.device.as_str()))
            .icon(Icon::LogIn)
            .detail(format!("{} watching", room.screens), Ink::Dim)
            .id(format!("party-own-{}", room.room))
            .on_press(msg(join));
        page = page.push(row);
    }
    page.action(step(
        kit,
        "Refresh parties",
        Input::Refresh,
        "party-refresh",
    ))
}

/// One way into a party: what it is, and what to do for it.
fn way<'a>(
    kit: &Kit,
    name: &'static str,
    words: &'static str,
    control: Option<impl Into<View<'a>>>,
) -> View<'a> {
    let words = Column::new()
        .push(label(kit, name).strong())
        .push(prose(kit, words, Type::Small, Ink::Soft))
        .spacing(kit.px(2.0));
    Column::new()
        .push(words)
        .push(control)
        .spacing(kit.px(space::GAP))
        .padding(kit.pad(4.0, 0.0))
        .into()
}

fn in_room<'a>(
    state: &'a State,
    kit: &Kit,
    room: &'a PartySnapshot,
) -> Dialog<'a, DomainMessage> {
    let page = page(state, kit);
    if room.live().is_some_and(|l| l.playlist.is_some())
        && matches!(state.remote.party.page, Page::Results)
    {
        return results(state, kit, page);
    }
    if room.live().is_some()
        || (room.listed() && !supports_programme_share(state))
    {
        return people(state, kit, room, page);
    }
    let Some(programme) = &room.programme else {
        return people(state, kit, room, page);
    };
    match &state.remote.party.page {
        Page::People => people(state, kit, room, page)
            .above(sections(kit, room, programme, true)),
        Page::Queue => queue(state, kit, room, programme, page)
            .above(sections(kit, room, programme, false)),
        Page::Find | Page::Results if view(state).reconnecting => {
            page.push(stage(kit, waiting(kit, away(state))))
        }
        Page::Find => page.above(search(state, kit)).push(stage(
            kit,
            remark(kit, Icon::Search, "Find a movie, series or episode."),
        )),
        Page::Results => results(state, kit, page),
        Page::Selection(result) => {
            selection(state, kit, room, programme, result, page)
        }
    }
}

fn sections<'a>(
    kit: &Kit,
    room: &PartySnapshot,
    programme: &PartyProgramme,
    people: bool,
) -> View<'a> {
    let here = room.members.len().to_string();
    let next = programme.queue.len().to_string();
    tabs(
        kit,
        [
            cell(kit, "People")
                .icon(Icon::Users)
                .note(here, Ink::Dim)
                .selected(people)
                .id("party-people")
                .on_press(msg(Input::People)),
            cell(
                kit,
                if room.order().is_some() {
                    "Play next"
                } else {
                    "Queue"
                },
            )
            .icon(Icon::ListVideo)
            .note(next, Ink::Dim)
            .selected(!people)
            .id("party-queue")
            .on_press(msg(Input::Queue)),
        ],
    )
    .into()
}

/// What plays for everyone, and what can be done with it.
fn playing<'a>(
    state: &'a State,
    kit: &Kit,
    room: &'a PartySnapshot,
) -> View<'a> {
    let title = room
        .media
        .as_ref()
        .map_or("Nothing playing", |media| media.title.as_str());
    let channel = room.programme.as_ref().and_then(|p| p.channel.as_ref());
    let channel = channel.map(|name| {
        label(kit, super::view::source_name(room, name.as_str()))
            .size(Type::Small)
            .ink(Ink::Dim)
            .fill()
    });
    let words = Column::new()
        .push(prose(kit, title, Type::Heading, Ink::Text))
        .push(channel)
        .push(prose(kit, state_of(state, room), Type::Small, Ink::Soft))
        .spacing(kit.px(2.0));
    let words = words.push(room.order().map(|o| {
        prose(
            kit,
            if o.record_history {
                "Each account keeps its own history."
            } else {
                "Independent · No library history."
            },
            Type::Small,
            Ink::Dim,
        )
    }));
    let mut steps = Vec::new();
    if room.order().is_some()
        && room.media.is_some()
        && !view(state).reconnecting
    {
        steps.push(step(
            kit,
            "Play on my devices",
            Input::OrderDevices(room.room, room.revision),
            "party-devices",
        ));
    }
    if room.media.is_some() && !view(state).reconnecting {
        for (action, words, id) in view::ORDER_STEPS {
            if let Some(command) = room.order_step(action) {
                steps.push(step(kit, words, Input::OrderStep(command), id));
            }
        }
        if room.can_control() {
            let running = room.timeline.rate_ppm > 0;
            let (sign, words) = if room.waiting {
                (Icon::Play, "Play anyway")
            } else if running {
                (Icon::Pause, "Pause for all")
            } else {
                (Icon::Play, "Play for all")
            };
            let toggle = step(kit, words, Input::Toggle, "party-toggle");
            steps.push(toggle.icon(sign).lead());
        }
        if room.programme.is_some() {
            if view(state).browsing
                && !room.programme.as_ref().is_some_and(|p| p.blocked)
            {
                let watch = step(
                    kit,
                    if room.listening().is_some() {
                        "Listen here"
                    } else {
                        "Watch here"
                    },
                    Input::Watch,
                    "party-return",
                );
                steps.push(watch.icon(Icon::MonitorPlay));
            }
            if let Some(live) =
                room.live().filter(|live| live.playlist.is_some())
                && let Some(occurrence) = room.occurrence()
            {
                steps.push(step(
                    kit,
                    "Group playlist",
                    Input::Catalog(
                        PartyCatalog::Playlist {
                            channel: live.channel,
                            occurrence,
                        },
                        u32::MAX,
                    ),
                    "party-playlist",
                ));
            }
            if let Some(channel) = room.live().filter(|l| {
                room.shared || (room.host() && l.playlist.is_some())
            }) {
                if channel.previous {
                    steps.push(step(
                        kit,
                        if channel.playlist.is_some() {
                            "Previous track"
                        } else {
                            "Previous title"
                        },
                        Input::ChannelStep(LiveNavigation::Previous),
                        "channel-previous",
                    ));
                }
                if channel.next {
                    steps.push(step(
                        kit,
                        if channel.playlist.is_some() {
                            "Next track"
                        } else {
                            "Next title"
                        },
                        Input::ChannelStep(LiveNavigation::Next),
                        "channel-next",
                    ));
                }
                if channel.next_turn {
                    steps.push(step(
                        kit,
                        "Next turn",
                        Input::ChannelStep(LiveNavigation::NextTurn),
                        "channel-next-turn",
                    ));
                }
            }
            if room.can_stop() {
                let stop =
                    step(kit, "Stop for everyone", Input::Stop, "party-stop");
                steps.push(stop.icon(Icon::Square));
            }
        }
    }
    let steps = (!steps.is_empty()).then(|| side_by_side(kit, steps));
    let content = Column::new()
        .push(words)
        .push(steps)
        .spacing(kit.px(space::GAP));
    stage(kit, content)
}

/// Actions beside each other, on several lines where there is too little room.
fn side_by_side<'a>(
    kit: &Kit,
    steps: impl IntoIterator<Item = Action<'a, DomainMessage>>,
) -> View<'a> {
    let gap = kit.px(space::SMALL);
    Row::with_children(steps.into_iter().map(Element::from))
        .spacing(gap)
        .wrap()
        .vertical_spacing(gap)
        .into()
}

fn people<'a>(
    state: &'a State,
    kit: &Kit,
    room: &'a PartySnapshot,
    page: Dialog<'a, DomainMessage>,
) -> Dialog<'a, DomainMessage> {
    let party = &state.remote.party;
    let connected = !view(state).reconnecting;
    let mut page = page.push(playing(state, kit, room));
    if room.listed() {
        page = page.push(line(
            kit,
            remark(
                kit,
                Icon::Info,
                "Listed for eligible readers of the saved collection.",
            ),
        ));
    }
    let code = room.code.as_ref();
    if let Some(code) = code.and_then(|code| normalized_code(code.as_str()))
        && connected
    {
        let word = if party.copied { "Copied" } else { "Copy code" };
        let copy = step(kit, word, Input::Copy, "party-copy");
        let code = format!("{} {}", &code[..3], &code[3..]);
        let code = label(kit, code).size(Type::Title).mono().ink(Ink::Live);
        let control = Row::new()
            .push(code)
            .push(copy.icon(Icon::Copy))
            .spacing(kit.px(space::EDGE))
            .align_y(Alignment::Center);
        let words = "For people on your server.";
        page = page.push(fact(kit, "Invite code", words, control));
    }
    page = if room.host() && room.live().is_none() && connected {
        let share = switch(kit, room.shared, |_| msg(Input::Share));
        page.push(fact(
            kit,
            "Everyone controls playback",
            "When it is off, only the host can play, pause and seek.",
            share.id("party-share"),
        ))
    } else {
        let words = view::controls_description(room);
        page.push(line(kit, remark(kit, Icon::Info, words)))
    };
    if connected && room.media.is_some() && party.bound.is_some() {
        let me = room.members.iter().find(|member| member.yours);
        let me =
            me.map_or("Opening…", |member| view::standing(state, member));
        let resync = step(kit, "Resync here", Input::Resync, "party-resync");
        let resync = resync.icon(Icon::RefreshCw);
        page = page.push(fact(kit, "This screen", me, resync));
    }
    page = page.push(group(
        kit,
        "Screens",
        Some(format!("{} of 10", room.members.len())),
    ));
    for (index, member) in room.members.iter().enumerate() {
        page = page.push(screen(state, kit, room, index, member));
    }
    let own = "Audio, subtitles and volume stay on this screen.";
    let words = match others(room) {
        Some(leaving) => format!("{own} {leaving}"),
        None => own.to_owned(),
    };
    page = page
        .push(line(kit, prose(kit, words, Type::Small, Ink::Dim)))
        .action(step(
            kit,
            view::leave_label(room),
            Input::Leave,
            "party-leave",
        ));
    if room.host() && room.live().is_none() && connected {
        let end = step(kit, "End for everyone…", Input::End, "party-end");
        page = page.action(end.danger());
    }
    page
}

/// One screen that watches. The host can hand the party over to it, and
/// otherwise a press explains how it is doing.
fn screen<'a>(
    state: &State,
    kit: &Kit,
    room: &PartySnapshot,
    index: usize,
    member: &PartyMember,
) -> View<'a> {
    let mut name = member.name.as_str().to_owned();
    if member.yours {
        name.push_str(" · You");
    }
    if member.host {
        name.push_str(" · Host");
    }
    let chosen = state.remote.party.details == Some(member.id);
    let transfer = !member.yours
        && member.can_host
        && room.host()
        && room.live().is_none()
        && member.health != PartyHealth::Reconnecting
        && !view(state).reconnecting;
    let detail = format!(
        "{} {} · {}",
        member.platform.as_str(),
        index + 1,
        view::standing(state, member)
    );
    let more = (chosen && !transfer).then(|| {
        prose(
            kit,
            view::standing_detail(state, member),
            Type::Small,
            Ink::Soft,
        )
    });
    let words = Column::new()
        .push(label(kit, name).strong().fill())
        .push(label(kit, detail).size(Type::Small).ink(Ink::Dim).fill())
        .push(more)
        .width(Length::Fill);
    let sign = icon(kit, platform(member)).size(22.0);
    let sign = sign.ink(if member.host { Ink::Live } else { Ink::Dim });
    let row = Row::new()
        .push(container(sign).width(kit.px(30.0)))
        .push(words)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    if transfer {
        let host = format!("party-host-{}", member.id);
        let host = step(kit, "Make host", Input::Transfer(member.id), host);
        let row = apart(kit, row, host.bare().icon(Icon::Crown));
        return container(line(kit, row))
            .id(controller::member_card_id(member.id))
            .into();
    }
    let turn = if chosen {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    line(kit, row.push(icon(kit, turn).ink(Ink::Dim)))
        .on_press(msg(Input::Details(member.id)))
        .id(format!("party-screen-{}", member.id))
        .into()
}

fn queue<'a>(
    state: &'a State,
    kit: &Kit,
    room: &'a PartySnapshot,
    programme: &'a PartyProgramme,
    page: Dialog<'a, DomainMessage>,
) -> Dialog<'a, DomainMessage> {
    let page = page.push(playing(state, kit, room));
    if view(state).reconnecting {
        return page;
    }
    let find = step(kit, "Find a title", Input::Find, "party-find");
    let channels = Input::Catalog(PartyCatalog::Channels, 0);
    let channels = step(kit, "Channels", channels, "party-channels");
    let add = if room.order().is_some() {
        side_by_side(kit, room.can_control().then_some(find.icon(Icon::Search)))
    } else {
        side_by_side(kit, [find.icon(Icon::Search), channels.icon(Icon::Tv)])
    };
    let words = if room.order().is_some() {
        "These additions play once, then the group returns to the queue. The original collection stays unchanged."
    } else if programme.queue.is_empty() {
        "The queue is empty. Anyone can add a title. The host chooses when to start."
    } else if room.host() {
        "Select a title to play, move or remove it. The queue goes on when a title ends."
    } else {
        "Everyone can add titles. The host manages the order."
    };
    let words = prose(kit, words, Type::Small, Ink::Dim);
    let content = Column::new()
        .push(add)
        .push(words)
        .spacing(kit.px(space::SMALL));
    let mut page = page.push(line(kit, content));
    for (index, item) in programme.queue.iter().enumerate() {
        let title = item
            .title
            .clone()
            .unwrap_or_else(|| Text::new("Unavailable title").unwrap());
        let number = label(kit, (index + 1).to_string())
            .size(Type::Small)
            .ink(Ink::Dim)
            .mono()
            .width(kit.px(24.0));
        let row = entry(kit, title.as_str().to_owned())
            .lead(number)
            .id(format!("party-entry-{}", item.id));
        let row = if item.channel {
            row.detail("Channel", Ink::Dim)
        } else {
            row.height(48.0)
        };
        page = page.push(row.on_press(msg(Input::Select(PartyResult {
            title,
            choice: PartyChoice::Queued { entry: item.id },
        }))));
    }
    page
}

/// The search stays above what it finds.
fn search<'a>(state: &'a State, kit: &Kit) -> View<'a> {
    let query = state.remote.party.query.as_str();
    let find = Input::Catalog(
        PartyCatalog::Titles {
            query: Text::new(query.trim()).unwrap(),
        },
        0,
    );
    let input = field::text(kit, query)
        .icon(Icon::Search)
        .placeholder("Movie, series or episode")
        .id("party-query")
        .width(Length::Fill)
        .on_input(|text| msg(Input::Query(text)))
        .on_submit(msg(find.clone()));
    let go = step(kit, "Search", find, "party-search").lead();
    let row = Row::new()
        .push(input)
        .push(go)
        .spacing(kit.px(space::SMALL));
    surface(Paint::fill(tone::panel()), row)
        .width(Length::Fill)
        .padding(kit.pad(space::GAP, space::EDGE))
        .edge(Side::Bottom, tone::seam_strong())
        .into()
}

fn results<'a>(
    state: &'a State,
    kit: &Kit,
    page: Dialog<'a, DomainMessage>,
) -> Dialog<'a, DomainMessage> {
    let party = &state.remote.party;
    let page = if party.channel_results {
        page
    } else {
        page.above(search(state, kit))
    };
    if view(state).searching && !party.show_previous {
        return page.push(stage(kit, waiting(kit, "Finding titles…")));
    }
    let Some(found) = programme::page(state) else {
        return page;
    };
    let channels = matches!(found.catalog, PartyCatalog::Channels);
    let heading = match &found.catalog {
        PartyCatalog::Playlist { .. } => "Group playlist".to_owned(),
        PartyCatalog::Channels => "Your channels".to_owned(),
        PartyCatalog::Episodes { .. } => "Choose an episode".to_owned(),
        PartyCatalog::Titles { query } => {
            format!("Results for “{}”", query.as_str())
        }
    };
    let mut page = page.push(stage(kit, label(kit, heading).strong().fill()));
    if found.results.is_empty() {
        let words = if channels {
            "No saved channels are available on this account."
        } else if matches!(found.catalog, PartyCatalog::Playlist { .. }) {
            "No tracks are available on this page."
        } else {
            "No playable titles found. Try another search."
        };
        page = page.push(line(kit, remark(kit, Icon::Info, words)));
    }
    for (index, item) in found.results.iter().enumerate() {
        let row = entry(kit, item.title.as_str())
            .id(format!("party-result-{index}"))
            .on_press(msg(Input::Select(item.clone())));
        let row = match item.choice {
            PartyChoice::Series { .. } => {
                row.detail("Series · choose an episode", Ink::Dim)
            }
            PartyChoice::Queued { entry }
                if current(state)
                    .and_then(PartySnapshot::live)
                    .and_then(|c| c.playlist)
                    .is_some_and(|p| p.entry == entry) =>
            {
                row.detail("Now playing", Ink::Dim)
            }
            _ => row.height(48.0),
        };
        page = page.push(row);
    }
    let turn = |words: &'static str, offset, id: &'static str| {
        step(
            kit,
            words,
            Input::Catalog(found.catalog.clone(), offset),
            id,
        )
    };
    if found.offset > 0 {
        let offset = found.offset.saturating_sub(PARTY_PAGE_SIZE as u32);
        page = page.action(turn("Previous page", offset, "party-previous"));
    }
    if found.more {
        let offset = found.offset + PARTY_PAGE_SIZE as u32;
        page = page.action(turn("Next page", offset, "party-next"));
    }
    page
}

/// What can be done with one title for everyone.
fn selection<'a>(
    state: &'a State,
    kit: &Kit,
    room: &PartySnapshot,
    programme: &PartyProgramme,
    result: &'a PartyResult,
    page: Dialog<'a, DomainMessage>,
) -> Dialog<'a, DomainMessage> {
    let title = prose(kit, result.title.as_str(), Type::Heading, Ink::Text);
    let about = |words: Option<&'static str>| {
        let words =
            words.map(|words| prose(kit, words, Type::Small, Ink::Soft));
        Column::new().push(words)
    };
    let v = view(state);
    if v.choosing || v.reconnecting {
        let words = if v.choosing {
            "Checking access on every screen…"
        } else {
            away(state)
        };
        let content = Column::new().push(title).push(waiting(kit, words));
        return page.push(stage(kit, content.spacing(kit.px(space::GAP))));
    }
    let queued = match result.choice {
        PartyChoice::Queued { entry } => Some(entry),
        _ => None,
    };
    let place = queued.map(|entry| {
        let mut queue = programme.queue.iter();
        queue.position(|item| item.id == entry)
    });
    if place == Some(None) {
        let gone = about(Some("That title is no longer in the queue."));
        return page.push(stage(kit, Column::new().push(title).push(gone)));
    }
    let place = place.flatten();
    let channel = matches!(result.choice, PartyChoice::Channel { .. })
        || place.is_some_and(|index| programme.queue[index].channel);
    let words = channel
        .then_some("This party uses its own copy of the channel lineup.");
    let order = (queued.is_some() && !room.host())
        .then_some("The host controls playback order.");
    let content = Column::new()
        .push(title)
        .push(about(words))
        .push(about(order))
        .spacing(kit.px(2.0));
    let mut page = page.push(stage(kit, content));
    if let (Some(index), Some(entry), true) = (place, queued, room.host()) {
        let last = index + 1 == programme.queue.len();
        let go = |words: &'static str, edit, id: &'static str| {
            step(kit, words, Input::Edit(entry, edit), id)
        };
        let up = go("Move up", PartyEdit::Earlier, "party-earlier")
            .icon(Icon::ArrowUp);
        let up = if index > 0 {
            up
        } else {
            up.on_press_maybe(None)
        };
        let down = go("Move down", PartyEdit::Later, "party-later")
            .icon(Icon::ArrowDown);
        let down = if last {
            down.on_press_maybe(None)
        } else {
            down
        };
        let place = format!("{} of {}", index + 1, programme.queue.len());
        let order = actions(kit, [up, down]);
        page = page
            .push(fact(kit, "Place in the queue", place, order))
            .action(step(
                kit,
                "Remove from queue",
                Input::Edit(entry, PartyEdit::Remove),
                "party-remove",
            ));
    }
    if let Some(action) = orders::solo_action(room, &result.choice) {
        page = page.action(step(kit, "Play on my own", action, "party-own"));
    }
    if queued.is_none()
        && (room.order().is_none() || (room.can_control() && !channel))
    {
        let add = step(
            kit,
            if room.order().is_some() {
                "Add once for everyone"
            } else {
                "Add to queue"
            },
            Input::Choose(false),
            "party-add",
        );
        page = page.action(if room.host() { add } else { add.lead() });
    }
    if room.host() && room.order().is_none() {
        let play = Input::Choose(true);
        let play = step(kit, "Play for everyone", play, "party-play-now");
        page = page.action(play.lead());
    }
    page
}
