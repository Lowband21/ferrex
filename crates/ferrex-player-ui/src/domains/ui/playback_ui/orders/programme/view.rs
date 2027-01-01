use super::super::view::{media_row, row_position};
use super::planner::{Confirm, Screen};
use super::*;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, dialog as sheet, dialog::Dialog, label,
};
use iced::{
    Alignment, Element, Length,
    widget::{column, row},
};

type Sheet<'a> = Dialog<'a, DomainMessage>;

fn command(event: Event) -> DomainMessage {
    msg(Action::Station(Box::new(event)))
}

fn policy(independent: bool) -> &'static str {
    if independent {
        "Independent · History off"
    } else {
        "History on"
    }
}

fn line(
    k: &Kit,
    state: &State,
    cards: &[Card],
    item: &ProgrammeEntry,
    position: usize,
    playing: bool,
) -> Element<'static, DomainMessage> {
    // A transport receipt can change an episode's masked caption. A card
    // from a previous projection must never undo that decision.
    let card = cards
        .iter()
        .find(|row| row.id == item.occurrence_id && row.title == item.title);
    let status = if item.source_media_id == ProgrammeMember::Once {
        if playing {
            "Playing once"
        } else {
            "Play next · Once"
        }
    } else if playing {
        "Now playing"
    } else {
        "Up next"
    };
    row![
        row_position(k, position, playing),
        media_row(
            k,
            state,
            (item.media_id.kind, card),
            item.title.clone(),
            status.into(),
            playing,
            false
        ),
    ]
    .spacing(k.px(8.))
    .align_y(Alignment::Center)
    .into()
}

pub(in super::super) fn forecast(
    k: &Kit,
    state: &State,
    max_height: f32,
) -> Option<Element<'static, DomainMessage>> {
    let live = state.orders.station.live.as_ref()?;
    let now = live.programme.session.cursor;
    let mut list = column![
        label(k, live.programme.summary.selection.title.clone()),
        label(k, policy(live.programme.summary.independent))
            .size(Type::Small)
            .ink(Ink::Soft),
    ]
    .spacing(k.px(6.))
    .width(Length::Fill);
    for (i, entry) in live
        .programme
        .session
        .lineup
        .entries
        .iter()
        .enumerate()
        .skip(now)
        .take(24)
    {
        list = list.push(line(
            k,
            state,
            &live.programme.cards,
            entry,
            i,
            i == now,
        ));
    }
    let rows = ferrex_player_kit::scroll(
        k,
        iced::widget::container(list)
            .padding(iced::Padding::ZERO.right(k.px(12.))),
    )
    .height(Length::Shrink);
    Some(
        ferrex_player_kit::keyed(
            format!("collection-programme-{}-{now}", live.programme.session.id),
            iced::widget::container(rows).max_height(max_height),
        )
        .into(),
    )
}

fn live<'a>(k: &Kit, state: &'a State, active: &'a Live) -> Sheet<'a> {
    let info = &active.programme;
    let here = info.session.cursor;
    let close = msg(Action::Close);
    let mut d = sheet(k, "Playing a channel", close.clone())
        .width(720.)
        .scrolls("channel-forecast")
        .note(format!(
            "{}  ·  {}",
            info.summary.selection.title,
            policy(info.summary.independent)
        ));
    if let Some(why) = state.orders.notice {
        d = d.warning(why);
    }
    if active.failure.is_some() {
        d = d.action(action(k, "Retry").on_press(command(Event::RetryControl)));
    } else {
        if let Some(transfer) = group::devices(state) {
            d = d.action(
                action(k, "Devices")
                    .quiet()
                    .id("programme-devices")
                    .icon(Icon::MonitorSpeaker)
                    .on_press(transfer),
            );
        }
        let previous = action(k, "Previous")
            .only_icon(Icon::SkipBack)
            .quiet()
            .disabled(here == 0)
            .on_press(msg(Action::Step(false)));
        let next = if info.session.status == Status::NeedsAttention {
            action(k, "Skip item").icon(Icon::SkipForward)
        } else {
            action(k, "Next").only_icon(Icon::SkipForward).quiet()
        }
        .on_press(msg(Action::Step(true)));
        d = d
            .push(
                row![
                    previous,
                    next,
                    action(k, "Channels")
                        .only_icon(Icon::Radio)
                        .quiet()
                        .on_press(command(Event::Directory))
                ]
                .spacing(k.px(8.)),
            )
            .action(
                action(k, "Leave channel")
                    .id("programme-leave")
                    .quiet()
                    .on_press(command(Event::Leave)),
            );
    }
    for (i, entry) in info.session.lineup.entries.iter().enumerate() {
        d = d.push(line(k, state, &info.cards, entry, i, i == here));
    }
    d.action(action(k, "Close").on_press(close))
}

pub(in super::super) fn dialog<'a>(
    k: &Kit,
    state: &'a State,
) -> Option<Sheet<'a>> {
    let station = &state.domains.ui.state.channels.collection_guide;
    let close = command(Event::Back);
    let mut d = sheet(k, "Collection channels", close.clone())
        .width(720.)
        .scrolls("collection-channel-planner");
    if let Some(query) = &station.query {
        if let Some(error) = query.error {
            d=d.warning(match error {
                Failure::Changed=>"The source, channel or playback position changed. Refresh before continuing.",
                Failure::Unavailable=>"This channel or some of its entries are no longer available.",
                Failure::Disconnected=>"Reconnect to check the channel.",
                Failure::Retry=>"Couldn’t confirm the request. Retry to check it again.",
            });
            d = if matches!(error, Failure::Changed | Failure::Unavailable) {
                d.action(
                    action(k, "Refresh channels")
                        .on_press(command(Event::Directory)),
                )
            } else {
                d.action(action(k, "Retry").on_press(command(Event::Retry)))
            };
        } else {
            d = d.waits("Checking channel and library access…");
        }
        return Some(d.action(action(k, "Close").quiet().on_press(close)));
    }
    match station.screen.as_ref() {
        None => {
            if state.orders.panel == Panel::Current
                && let Some(active) = &state.orders.station.live
            {
                return Some(live(k, state, active));
            }
            return None;
        }
        Some(Screen::Restore(row)) => {
            d = d
                .say(row.selection.title.clone())
                .say("Restore this lineup to Channels with its saved position?")
                .action(
                    action(k, "Restore channel")
                        .on_press(command(Event::Restore(row.version))),
                );
        }
        Some(Screen::Plan {
            input,
            accepted,
            replace,
        }) => {
            d = d
                .note("Private  ·  Saves its place and stops at the end")
                .push(
                    ferrex_player_kit::field::text(k, &input.title)
                        .placeholder("Channel name")
                        .on_input(|value| command(Event::Title(value))),
                );
            let forced =
                accepted.as_ref().is_some_and(|p| !p.source.record_history);
            let off = input.independent || forced;
            d = d.push(
                action(k, policy(off))
                    .icon(Icon::History)
                    .id("programme-independent")
                    .quiet()
                    .on(off)
                    .disabled(forced)
                    .explained(if forced {
                        "The collection keeps history off"
                    } else {
                        "Change whether playback counts toward library history"
                    })
                    .on_press(command(Event::Independent)),
            );
            if let Some(p) = accepted {
                let first = usize::from(input.offset);
                let last = first + p.entries.len();
                d = d.push(
                    label(k, format!("Items {}–{}", first + 1, last))
                        .size(Type::Small)
                        .ink(Ink::Soft),
                );
                if p.subset() {
                    d=d.warning("Only these items will be scheduled. The collection stays intact.");
                    let mut pages = row![].spacing(k.px(8.));
                    if first > 0 {
                        pages = pages.push(
                            action(k, "Earlier")
                                .only_icon(Icon::ChevronLeft)
                                .quiet()
                                .on_press(command(Event::Page(
                                    input.offset.saturating_sub(input.limit),
                                ))),
                        );
                    }
                    if p.more
                        && let Ok(offset) = u16::try_from(last)
                    {
                        pages = pages.push(
                            action(k, "Later")
                                .only_icon(Icon::ChevronRight)
                                .quiet()
                                .on_press(command(Event::Page(offset))),
                        );
                    }
                    d = d.push(pages);
                }
                for (i, item) in p.entries.iter().enumerate() {
                    d = d.push(line(
                        k,
                        state,
                        &p.cards,
                        item,
                        first + i,
                        false,
                    ));
                }
                if replace.is_some() {
                    d=d.say("A started channel keeps its current lineup until it finishes.");
                }
                let label = match (replace.is_some(), p.subset()) {
                    (true, true) => "Replace with these items",
                    (false, true) => "Schedule only these items",
                    (true, false) => "Replace lineup",
                    (false, false) => "Create channel",
                };
                d = d.action(
                    action(k, label)
                        .id("programme-save")
                        .on_press(command(Event::Publish(p.id, p.subset()))),
                );
            } else {
                d = d.action(
                    action(k, "Preview lineup")
                        .id("programme-preview")
                        .disabled(!input.valid())
                        .on_press(command(Event::Preview)),
                );
            }
        }
        Some(Screen::Channel { info, confirm, .. }) => {
            let summary = &info.summary;
            let id = summary.version.channel;
            let this =
                state.orders.station.live.as_ref().is_some_and(|live| {
                    live.programme.session.channel_id == id
                });
            d = d.note(format!(
                "{}  ·  {}",
                summary.selection.title,
                policy(summary.independent)
            ));
            if summary.installed_revision != summary.version.revision {
                d = d.say("The updated lineup will start on the next run.");
            }
            match confirm {
                Some(Confirm::Archive) => {
                    d=d.warning("Archive this channel and its position? Your collection will be unchanged.")
                        .action(action(k,"Archive channel").on_press(command(Event::ConfirmArchive(summary.version))));
                }
                Some(Confirm::Takeover) => {
                    d=d.warning("Move playback here? The other channel or device will stop at its last saved position.")
                        .action(action(k,"Move playback here").on_press(command(Event::Takeover(id))));
                }
                None => {
                    let mut options = row![
                        action(k, "All channels")
                            .only_icon(Icon::Radio)
                            .quiet()
                            .on_press(command(Event::Directory)),
                        action(k, "Edit lineup")
                            .only_icon(Icon::Pencil)
                            .quiet()
                            .on_press(command(Event::Edit)),
                    ]
                    .spacing(k.px(8.));
                    if info.mode.active_channel_id != Some(id) {
                        options = options.push(
                            action(k, "Archive channel")
                                .only_icon(Icon::Archive)
                                .quiet()
                                .on_press(command(Event::Archive(id))),
                        );
                    }
                    d = d.push(options);
                    if !this && !player::offered(state) {
                        d=d.say("Leave your current group before starting this channel.");
                    } else if !this {
                        let verb = if info.session.status == Status::Exhausted {
                            "Start again"
                        } else if info.session.has_started {
                            "Resume channel"
                        } else {
                            "Play channel"
                        };
                        d = d.action(
                            action(k, verb)
                                .icon(Icon::Play)
                                .lead()
                                .id("programme-start")
                                .on_press(command(Event::Start(id))),
                        );
                    }
                }
            }
            for (i, item) in info.session.lineup.entries.iter().enumerate() {
                d = d.push(line(
                    k,
                    state,
                    &info.cards,
                    item,
                    i,
                    this && i == info.session.cursor,
                ));
            }
        }
    }
    Some(d.action(action(k, "Close").quiet().on_press(close)))
}
