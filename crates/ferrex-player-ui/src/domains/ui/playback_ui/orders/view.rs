//! One private queue window for library details, the listening bar and
//! the full player. Occurrence keys survive repeated titles and reordering.
use super::*;
use crate::domains::ui::views::detail::{DetailAction, DetailActionMenuItem};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, dialog, dialog::Dialog, entry, label, over,
    rule, tone,
};
use ferrex_player_playback::view::format_time;
use iced::{
    Alignment, Element, Length,
    widget::{column, row},
};

use crate::domains::ui::collections::ordered::{
    music_detail, music_length, track_length,
};
use cards::WINDOW;
use ferrex_core::api::types::collections::OrderedCollectionEntry as Card;
use ferrex_player_kit::field;

fn visible(state: &State) -> &[Card] {
    state
        .orders
        .visible_cards(state)
        .map(|(_, _, rows)| rows)
        .unwrap_or_default()
}

pub(super) fn row_position(
    k: &Kit,
    index: usize,
    playing: bool,
) -> Element<'static, DomainMessage> {
    let mark = k.px(23.);
    if playing {
        iced::widget::container(ferrex_player_kit::tip(
            k,
            ferrex_player_kit::icon(k, Icon::AudioLines).ink(Ink::Soft),
            format!("Playing · Item {}", index + 1),
        ))
        .align_right(mark)
        .into()
    } else {
        label(k, (index + 1).to_string())
            .mono()
            .size(Type::Small)
            .ink(Ink::Dim)
            .right()
            .width(mark)
            .into()
    }
}

fn row_info(
    k: &Kit,
    state: &State,
    item: &PlayEntry,
    caption: String,
    status: String,
    active: bool,
    collapsed: bool,
) -> Element<'static, DomainMessage> {
    let card = visible(state).iter().find(|e| e.id == item.occurrence);
    media_row(
        k,
        state,
        (item.target.kind, card),
        caption,
        status,
        active,
        collapsed,
    )
}

/// The same visual hierarchy for a queue entry and a scheduled occurrence.
/// The caller supplies the authorized projection for its own source.
pub(super) fn media_row(
    k: &Kit,
    state: &State,
    (kind, card): (QueueMedia, Option<&Card>),
    caption: String,
    mut status: String,
    active: bool,
    collapsed: bool,
) -> Element<'static, DomainMessage> {
    let mut title = caption;
    if let Some(e) = card.filter(|_| !collapsed) {
        title = e.title.clone();
        let detail = music_detail(e).or_else(|| {
            e.catalog_kind.as_deref().map(|kind| {
                match kind {
                    "tv.episode" => "Episode",
                    "film.movie" => "Movie",
                    "music.recording" => "Track",
                    "personal.video" | "creator.video" => "Video",
                    "podcast.episode" => "Podcast",
                    _ => "Up next",
                }
                .to_string()
            })
        });
        if !e.available {
            status = "Unavailable".into();
        } else if let Some(info) = detail {
            // Selection and the leading glyph already identify the live row.
            if status == "Up next" || status == "Now playing" || status == info
            {
                status = info;
            } else {
                status = format!("{status}  ·  {info}");
            }
        }
    }
    let side = k.px(40.);
    let lead = card
        .and_then(|e| catalog::collection_covers::queue_tile(state, e, side))
        .map(|image| image.map(DomainMessage::Ui))
        .unwrap_or_else(|| {
            let subtype = card.and_then(|e| e.catalog_kind.as_deref());
            let sign = match (kind, subtype) {
                (QueueMedia::Movie, _) | (_, Some("film.movie")) => Icon::Film,
                (QueueMedia::Episode, _) | (_, Some("tv.episode")) => Icon::Tv,
                (_, Some("music.recording")) => Icon::Music,
                (_, Some("creator.video" | "personal.video")) => Icon::Video,
                _ => Icon::ListMusic,
            };
            iced::widget::container(
                ferrex_player_kit::icon(k, sign).size(20.).ink(Ink::Dim),
            )
            .center_x(side)
            .center_y(side)
            .into()
        });
    let line = entry(k, title)
        .lead(lead)
        .selected(active)
        .first()
        .detail(status, Ink::Soft);
    if let Some(length) = card.filter(|_| !collapsed).and_then(music_length) {
        line.aside(length, "").into()
    } else {
        line.into()
    }
}

/// Give a total only for a finite, fully known remainder. A missing cell,
/// repeated queue, unavailable file or unmeasured video has no end estimate.
fn remaining(queue: &Queue, rows: &[Card]) -> Option<String> {
    let order = queue.order.state();
    if order.repeat != QueueRepeat::Off || order.entries.is_empty() {
        return None;
    }
    let now = order.current_index().unwrap_or_default();
    let rest = &order.entries[now..];
    if rest.len() > rows.len() {
        return None;
    }
    let mut ms = 0u64;
    for e in rest {
        let card = rows
            .iter()
            .find(|card| card.id == e.occurrence && card.available)?;
        let total = card.music.as_ref()?.duration_ms?;
        let at = if let Some(c) =
            order.cursor.filter(|c| c.occurrence == e.occurrence)
        {
            if c.finished { total } else { c.position_ms }
        } else if let EntryStart::Resume(position) = e.start {
            position
        } else {
            0
        };
        ms = ms.checked_add(total.saturating_sub(at))?;
    }
    (ms >= 1000).then(|| format!("{} remaining", track_length(ms)))
}

pub(crate) fn bar_button(state: &State) -> Element<'static, DomainMessage> {
    let k = state.domains.ui.state.size_provider.kit();
    action(&k, "Queue")
        .only_icon(Icon::ListMusic)
        .quiet()
        .id("open-play-order")
        .on_press(msg(Action::Open))
        .into()
}

pub(crate) fn from_devices() -> DomainMessage {
    msg(Action::FromDevices)
}

pub(crate) fn detail_actions(
    state: &State,
    id: MediaID,
    buttons: &mut Vec<DetailAction>,
) {
    let mut rows = Vec::new();
    if let Some(scope) = crate::remote::party::order_scope(state) {
        let Some((target, _)) = video(state, id) else {
            return;
        };
        rows.push(DetailActionMenuItem::new(
            "Play options…",
            ui(Action::GroupItem(target, scope)),
        ));
    } else {
        if !player::offered(state)
            || !matches!(id, MediaID::Series(_) | MediaID::Season(_))
                && video(state, id).is_none()
        {
            return;
        }
        if state.orders.has_items() {
            rows.push(DetailActionMenuItem::new(
                "Play next",
                ui(Action::AddVideo(id, Place::Next)),
            ));
        }
        rows.push(DetailActionMenuItem::new(
            "Add to queue",
            ui(Action::AddVideo(id, Place::Append)),
        ));
        rows.push(DetailActionMenuItem::new(
            "Add to playlist…",
            ui(Action::AddToPlaylist(id)),
        ));
    }
    if let Some(menu) = buttons.iter_mut().find(|b| !b.menu_items.is_empty()) {
        menu.menu_items.extend(rows);
    } else {
        let mut more = DetailAction::menu("queue-more", "More", rows);
        more.narrow = true;
        buttons.push(more);
    }
}

fn question<'a>(
    k: &Kit,
    state: &'a State,
    prompt: &'a Prompt,
) -> Dialog<'a, DomainMessage> {
    let id = prompt.id;
    let cancel = msg(Action::Cancel(id));
    let secondary = action(k, "Cancel")
        .id("queue-cancel")
        .on_press(cancel.clone());
    let confirm = |word| {
        action(k, word)
            .lead()
            .id("queue-confirm")
            .on_press(msg(Action::Confirm(id)))
    };
    let content = match &prompt.request {
        Confirmation::Unavailable(_,count) => {
            let noun=if *count==1 {"item is"} else {"items are"};
            dialog(k,"Some entries are unavailable",cancel)
                .say(format!("{count} {noun} unavailable in “{}”. Skip them for this play? The saved order stays intact.",prompt.title))
                .action(secondary).action(action(k,"Skip unavailable").lead().on_press(msg(Action::SkipUnavailable(id))))
        }
        Confirmation::Insertion(_, ms, place) => {
            let when = if *place == Place::Next { "Play next" } else { "Add to queue" };
            dialog(k, when, cancel)
                .say(format!("“{}” has a saved position. Choose where this entry will begin.", prompt.title))
                .action(secondary)
                .action(action(k, "From start").on_press(msg(Action::Choose(id, false))))
                .action(action(k, format!("Resume at {}", format_time(*ms as f64 / 1000.)))
                    .lead().id("queue-use-position").on_press(msg(Action::Choose(id, true))))
        }
        Confirmation::Checking(..)=>dialog(k,"Checking playback",cancel)
            .waits(format!("Checking access to {}…",prompt.title)).action(secondary),
        Confirmation::Switch(Launch::Discard(..)) => dialog(k, "Discard this queue?", cancel)
            .say(format!("Remove the saved order and position for “{}” from Recent queues? Your collections and history stay as they are.", prompt.title))
            .action(secondary).action(confirm("Discard queue")),
        Confirmation::Switch(Launch::Receive(arrival))=>{
            let current=state.domains.player.state.display_title().unwrap_or("the current item");
            let hint=session::return_hint(state).unwrap_or("Return to the saved order in Recent queues.");
            let (title,change,confirm_label)=if arrival.moving(){
                ("Move playback here?",format!("move playback from {} to this screen",prompt.title),"Move here")
            }else{
                ("Add this screen?",format!("join playback on {}",prompt.title),"Add here")
            };
            dialog(k,title,cancel).say(format!("Stop “{current}” here and {change}? {hint}"))
                .action(secondary).action(confirm(confirm_label))
        }
        Confirmation::ChannelNext(_,request)=>{
            let explain=match request{
                Ok(_) => {
                    let history = if state.orders.station.independent() { "off" } else { "on" };
                    format!("Play {} once with history {history}, then resume the lineup? Playing alone saves your place and leaves the channel.",prompt.title)
                }
                Err(why)=>format!("{why} Play {} on your own and save your place in the channel?",prompt.title),
            };
            let mut choice=dialog(k,"Play next",cancel).say(explain)
                .action(secondary)
                .action(action(k,"Play on my own").id("channel-personal-start").on_press(msg(Action::ChannelChoice(id,false))));
            if request.is_ok(){
                choice=choice.action(action(k,"Play once in channel").lead().id("channel-play-once").on_press(msg(Action::ChannelChoice(id,true))));
            }
            choice
        }
        Confirmation::Switch(next) if state.orders.station.active() => {
            let label=if matches!(next,Launch::Channel(_)) {"Switch channel"} else {"Play on my own"};
            dialog(k,"Leave channel?",cancel)
                .say(format!("Save your channel position and start {} on this device? The channel lineup will stay the same.",prompt.title))
                .action(secondary).action(confirm(label))
        }
        Confirmation::Switch(_) => {
            let current = state.domains.player.state.display_title().unwrap_or("the current item");
            let external=session::return_hint(state).filter(|_|!player::running_here(state));
            let description = if let Some(hint)=external {
                format!("Stop “{current}” and start {}? {hint}",prompt.title)
            } else if state.domains.player.state.has_internal_session() {
                format!("Stop “{current}” on this device and start {}? You can resume its queue and position from Recent queues.", prompt.title)
            } else {
                format!("Save this order to Recent queues and open {}?", prompt.title)
            };
            dialog(k, "Switch playback?", cancel).say(description)
                .action(secondary).action(confirm(if external.is_some(){"Switch playback"}else{"Save and switch"}))
        }
    };
    content.width(560.).starts_on("queue-cancel")
}

fn overview<'a>(k: &Kit, state: &'a State) -> Dialog<'a, DomainMessage> {
    let controller = &state.orders;
    let current = controller.panel == Panel::Current;
    let moving = controller.moving();
    let close =
        msg(moving.map_or(Action::Close, |m| Action::CancelMove(m.ticket)));
    let mut d = dialog(
        k,
        if current { "Queue" } else { "Recent queues" },
        close.clone(),
    )
    .width(768.)
    .scrolls("play-order-scroll");
    let tabs = row![
        action(k, "Channels")
            .quiet()
            .only_icon(Icon::Radio)
            .id("queue-channels")
            .on_press(DomainMessage::Ui(collection_channels())),
        action(k, "Up next")
            .quiet()
            .on(current)
            .id("queue-active")
            .on_press(msg(Action::Open)),
        action(k, "Recent")
            .explained("Recent queues")
            .quiet()
            .on(!current)
            .id("queue-recent")
            .on_press(msg(Action::Recent)),
    ]
    .spacing(k.px(4.))
    .align_y(Alignment::Center);
    let tabs = if group::code_action(state).is_some() {
        tabs.push(
            action(k, "Join with code")
                .only_icon(Icon::KeyRound)
                .quiet()
                .id("queue-join")
                .on_press(msg(Action::JoinCode)),
        )
    } else {
        tabs
    };
    if moving.is_none() {
        d = d.push(tabs.wrap());
    }
    if let Some(notice) = controller.notice {
        d = d.warning(notice);
    }
    if controller.query.is_some() || controller.load.is_some() {
        d = d.waits("Checking your libraries…");
    } else if !current {
        if controller.recents.is_empty() {
            d = d.say("There are no recent queues to resume.");
        }
        for item in &controller.recents {
            let position = item
                .cursor
                .map(|c| format_time(c.position_ms as f64 / 1000.))
                .unwrap_or_else(|| "Ready to play".into());
            let this = controller
                .current
                .as_ref()
                .is_some_and(|q| q.order.state().id == item.id);
            let word = if this {
                "Open"
            } else if item.active {
                "Play on my own"
            } else {
                "Resume"
            };
            let mut buttons = row![
                entry(k, item.title.clone()).first().detail(
                    format!(
                        "{} of {}  ·  {position}",
                        item.index + 1,
                        item.total
                    ),
                    Ink::Soft
                ),
                action(k, word).quiet().on_press(msg(Action::Restore(
                    item.id,
                    item.revision,
                    item.active && !this
                ))),
            ]
            .spacing(k.px(4.))
            .align_y(Alignment::Center);
            if !item.active {
                buttons = buttons.push(
                    action(k, "Discard queue")
                        .quiet()
                        .only_icon(Icon::Trash2)
                        .on_press(msg(Action::Discard(item.id, item.revision))),
                );
            }
            d = d.push(buttons);
        }
        d = d.note(
            "Up to 12 queues for 14 days. Active sessions keep their place.",
        );
    } else if let Some(queue) = controller
        .current
        .as_ref()
        .filter(|q| !q.order.state().entries.is_empty())
    {
        let order = queue.order.state();
        let locked = controller.leaving() || controller.opening.is_some();
        if let Some(id) = player::waiting_viewing(state) {
            let retry = state.ordinary_playback.retry_available();
            let label = if retry {
                "Couldn’t confirm video playback. Retry the same request or cancel this start."
            } else {
                "Waiting for the server to confirm video playback…"
            };
            let mut actions = row![].spacing(k.px(8.));
            if retry {
                actions = actions.push(
                    action(k, "Retry")
                        .id("queue-retry-video")
                        .on_press(msg(Action::RetryViewing(id))),
                );
            }
            d = d.warning(label).push(
                actions.push(
                    action(k, "Cancel start")
                        .quiet()
                        .id("queue-cancel-video")
                        .on_press(msg(Action::CancelViewing(id))),
                ),
            );
        } else if controller.held() {
            d = d.warning("Waiting for the server…").push(
                action(k, "Cancel start")
                    .quiet()
                    .id("queue-cancel-held")
                    .on_press(msg(Action::CancelSwitch)),
            );
        }
        if let Some(failed) = controller.failed
            && update::retry_order(queue, failed, false).is_some()
        {
            let can_skip = update::retry_order(queue, failed, true).is_some();
            let caption = queue.label(failed.entry.occurrence);
            d = d.warning(format!("Couldn’t open “{caption}”.")).push(
                row![
                    action(k, "Retry item")
                        .disabled(locked)
                        .on_press(msg(Action::RetryItem(failed.cursor.play))),
                    action(k, "Skip")
                        .quiet()
                        .disabled(locked || !can_skip)
                        .on_press(msg(Action::SkipItem(failed.cursor.play)))
                ]
                .spacing(k.px(8.)),
            );
        }
        if let Some(failure) = queue.writer.failure {
            d = d.warning(failure.explain());
            if controller.pending.is_some() && !controller.stopping {
                d = d.push(
                    action(k, "Cancel switch")
                        .on_press(msg(Action::CancelSwitch)),
                );
            }
            if matches!(failure, Failure::Retry | Failure::Disconnected) {
                d = d
                    .push(action(k, "Retry save").on_press(msg(Action::Retry)));
            } else if matches!(failure, Failure::Changed) {
                d = d.push(
                    action(k, "Keep a separate copy")
                        .on_press(msg(Action::SaveCopy)),
                );
            }
        }
        if order.source.is_some_and(|s| !s.record_history) {
            d = d
                .note("Independent  ·  Library history is off for this queue.");
        }
        if let Some(stop) = order.blocks.iter().find_map(|b| b.stop) {
            let reason=match stop {
                ferrex_core::api::types::catalog::EpisodeBoundary::NumberingGap=>"This order stops at a numbering gap. Open the series to choose where to continue.",
                ferrex_core::api::types::catalog::EpisodeBoundary::Unavailable=>"This order stops before an unavailable episode or film. Open the series to review it.",
            };
            d = d.note(reason);
        }
        let time = controller
            .timer
            .is_none()
            .then(|| remaining(queue, visible(state)))
            .flatten();
        let heading = controller
            .queue_source(state)
            .into_iter()
            .chain(time)
            .collect::<Vec<_>>();
        if !heading.is_empty() {
            d = d.note(heading.join("  ·  "));
        }
        let index = order.current_index();
        let len = order.entries.len();
        if let Some(m) = moving {
            let first = order.entries[m.first].occurrence;
            let name = queue.label(first);
            let title = if m.end() == m.first + 1 {
                format!("Move “{name}”  ·  Item {}", m.first + 1)
            } else {
                format!("Move items {}–{} together", m.first + 1, m.end())
            };
            d = d.say(title);
            let ticket = m.ticket;
            let mut choices =
                row![].spacing(k.px(6.)).align_y(Alignment::Center);
            if len > WINDOW {
                let go = msg(Action::ShowRow(ticket));
                choices = choices
                    .push(
                        field::text(k, &m.jump)
                            .placeholder("Item number")
                            .id("queue-jump-position")
                            .width(k.px(132.))
                            .on_input(move |v| {
                                msg(Action::RowNumber(ticket, v))
                            })
                            .on_submit(go.clone()),
                    )
                    .push(
                        action(k, "Go")
                            .quiet()
                            .disabled(m.destination(len).is_none())
                            .on_press(go),
                    );
            }
            choices = choices.push(
                action(k, "Move to end")
                    .quiet()
                    .id("queue-move-end")
                    .disabled(!m.can_place(len))
                    .on_press(msg(Action::MoveBefore(ticket, None))),
            );
            d = d.push(choices.wrap()).push(rule(tone::seam()));
        } else {
            let mut tools = row![].spacing(k.px(4.)).align_y(Alignment::Center);
            if queue.running.is_none() {
                let word = if order.cursor.is_some_and(|c| !c.finished) {
                    "Resume"
                } else {
                    "Play"
                };
                tools = tools.push(
                    action(k, word)
                        .lead()
                        .icon(Icon::Play)
                        .disabled(locked || queue.order.resume().is_none())
                        .on_press(msg(Action::Resume)),
                );
            }
            let repeat = match order.repeat {
                QueueRepeat::All => "Repeat all",
                QueueRepeat::One => "Repeat one",
                QueueRepeat::Off => "Repeat off",
            };
            tools = tools
                .push(
                    action(
                        k,
                        if order.original.is_empty() {
                            "Shuffle songs"
                        } else {
                            "Restore song order"
                        },
                    )
                    .quiet()
                    .only_icon(Icon::Shuffle)
                    .on(!order.original.is_empty())
                    .disabled(locked || controller.shuffle.is_some())
                    .on_press(msg(Action::Shuffle)),
                )
                .push(
                    action(k, repeat)
                        .only_icon(if order.repeat == QueueRepeat::One {
                            Icon::Repeat1
                        } else {
                            Icon::Repeat
                        })
                        .on(order.repeat != QueueRepeat::Off)
                        .quiet()
                        .disabled(locked)
                        .on_press(msg(Action::Repeat)),
                )
                .push(
                    action(k, "Undo queue edit")
                        .only_icon(Icon::Undo2)
                        .quiet()
                        .id("queue-undo")
                        .disabled(locked || !queue.order.can_undo())
                        .on_press(msg(Action::Undo)),
                )
                .push(
                    action(k, "Clear upcoming")
                        .only_icon(Icon::Trash2)
                        .explained("Clear upcoming items")
                        .quiet()
                        .disabled(locked || order.cursor.is_none())
                        .on_press(msg(Action::Clear)),
                )
                .push(
                    action(k, "Save")
                        .icon(Icon::Save)
                        .explained("Save as collection")
                        .named("Save as collection")
                        .quiet()
                        .id("queue-save-copy")
                        .disabled(locked)
                        .on_press(msg(Action::SaveCollection)),
                );
            if controller.shuffle.is_some() {
                d = d.waits("Checking tracks…");
            }
            if controller.invitation.is_some() {
                d = d.waits("Saving your place before starting a group…");
            } else if group::available(state) {
                let group_actions = row![]
                    .spacing(k.px(6.))
                    .push(
                        action(k, "Play together")
                            .id("queue-together")
                            .only_icon(Icon::Users)
                            .quiet()
                            .on_press(msg(Action::Share(
                                group::Destination::Invite,
                            ))),
                    )
                    .push(
                        action(k, "Play on my devices")
                            .id("queue-devices")
                            .only_icon(Icon::MonitorSpeaker)
                            .quiet()
                            .on_press(msg(Action::Share(
                                group::Destination::Devices,
                            ))),
                    );
                tools = tools
                    .push(iced::widget::Space::new().width(k.px(16.)))
                    .push(group_actions);
            }
            d = d.push(tools.wrap()).push(rule(tone::seam()));
        }
        let mut lines = column![].width(Length::Fill).spacing(k.px(2.));
        let first = controller.row_start(order, controller.page);
        let mut cursor = first;
        for _ in 0..WINDOW {
            if cursor >= len {
                break;
            }
            let e = &order.entries[cursor];
            let id = e.occurrence;
            let active = index == Some(cursor);
            let editable = !locked && index.is_none_or(|at| cursor > at);
            let end = controller.row_end(order, cursor);
            let mut caption = queue.label(id).to_string();
            let mut byline =
                if active && !order.cursor.is_some_and(|c| c.finished) {
                    if queue.running.is_some() {
                        "Now playing"
                    } else {
                        "Saved position"
                    }
                } else if index.is_some_and(|i| cursor <= i) {
                    "Played"
                } else if e.priority {
                    "Play next"
                } else {
                    match e.target.kind {
                        QueueMedia::Movie => "Movie",
                        QueueMedia::Episode => "Episode",
                        QueueMedia::Catalog => "Up next",
                    }
                }
                .to_string();
            let mut controls =
                row![].align_y(Alignment::Center).spacing(k.px(2.));
            let mut collapsed = false;
            if let Some(block) = e
                .block
                .and_then(|id| order.blocks.iter().find(|b| b.id == id))
            {
                // Songs are immediately editable in an album. An episode
                // run starts folded and stays together until deliberately expanded.
                let expanded = controller.unfolded(block);
                let (name, unit) = match block.kind {
                    PlayBlockKind::Season => ("Season", "episodes"),
                    PlayBlockKind::Album => ("Album", "tracks"),
                    PlayBlockKind::Story => ("Story order", "items"),
                };
                if (!expanded
                    || cursor == first
                    || order.entries[cursor - 1].block != Some(block.id))
                    && moving.is_none_or(|m| {
                        order.entries[m.first].block != Some(block.id)
                    })
                {
                    controls = controls.push(
                        action(k, if expanded { "Collapse" } else { "Expand" })
                            .quiet()
                            .only_icon(if expanded {
                                Icon::ChevronUp
                            } else {
                                Icon::ChevronDown
                            })
                            .on_press(msg(Action::Expand(block.id))),
                    );
                }
                if !expanded {
                    collapsed = end > cursor + 1;
                    if collapsed {
                        let playing =
                            index.filter(|at| (cursor..end).contains(at));
                        if let Some(i) = playing {
                            caption = queue
                                .label(order.entries[i].occurrence)
                                .to_string();
                        }
                        byline = format!(
                            "{name}  ·  {} {unit}{}",
                            end - cursor,
                            if playing.is_some() {
                                "  ·  Current"
                            } else {
                                ""
                            }
                        );
                    }
                }
            }
            let here = index.is_some_and(|at| (cursor..end).contains(&at));
            if let Some(m) = moving {
                if (m.first..m.end()).contains(&cursor) {
                    controls = controls.push(label(k, "Moving").ink(Ink::Soft));
                } else if editable {
                    controls = controls.push(
                        action(k, "Place before")
                            .quiet()
                            .id(format!("queue-before-{id}"))
                            .named(format!("Place before item {}", cursor + 1))
                            .disabled(!m.can_place(cursor))
                            .on_press(msg(Action::MoveBefore(
                                m.ticket,
                                Some(id),
                            ))),
                    );
                }
            } else {
                if !here {
                    controls = controls.push(
                        action(
                            k,
                            if collapsed {
                                "Play from here"
                            } else {
                                "Play this item"
                            },
                        )
                        .only_icon(Icon::Play)
                        .quiet()
                        .disabled(locked)
                        .on_press(msg(Action::Play(id))),
                    );
                } else {
                    // Reserve the Play column so the active track's time
                    // stays under the times above it.
                    controls = controls.push(
                        iced::widget::Space::new()
                            .width(k.px(ferrex_player_kit::height::CONTROL)),
                    );
                }
                if editable {
                    let change = |place| {
                        msg(Controller::row_edit(order, cursor, end, place))
                    };
                    let (previous, next) =
                        controller.row_moves(order, cursor, end);
                    if previous.is_some() {
                        controls = controls.push(
                            action(k, "Play next")
                                .quiet()
                                .only_icon(Icon::ListStart)
                                .on_press(change(Some(Placement::Next))),
                        );
                    }
                    if previous.is_some() || next.is_some() {
                        let what = if collapsed {
                            format!("items {}–{}", cursor + 1, end)
                        } else {
                            format!("item {}", cursor + 1)
                        };
                        controls = controls.push(
                            action(k, "Move to…")
                                .quiet()
                                .only_icon(Icon::ArrowUpDown)
                                .id(format!("queue-move-{id}"))
                                .named(format!("Move {what} to…"))
                                .on_press(msg(Action::Arrange {
                                    queue: order.id,
                                    shape: queue.shape,
                                    at: cursor,
                                    first: id,
                                    last: order.entries[end - 1].occurrence,
                                })),
                        );
                    }
                    controls = controls.push(
                        action(
                            k,
                            if collapsed {
                                "Remove this group from queue"
                            } else {
                                "Remove from queue"
                            },
                        )
                        .quiet()
                        .only_icon(Icon::X)
                        .on_press(change(None)),
                    );
                }
            }
            lines = lines.push(
                row![
                    row_position(k, cursor, here && queue.running.is_some()),
                    row_info(
                        k,
                        state,
                        e,
                        caption,
                        byline,
                        index.is_some_and(|i| (cursor..end).contains(&i)),
                        collapsed
                    ),
                    controls,
                ]
                .spacing(k.px(10.))
                .align_y(Alignment::Center),
            );
            cursor = end;
        }
        d = d.rows(lines.padding(k.pad(0., ferrex_player_kit::space::EDGE)));
        if first > 0 || cursor < len {
            d = d.push(
                row![
                    action(k, "Earlier").quiet().disabled(first == 0).on_press(
                        msg(Action::Page(controller.earlier(order, first)))
                    ),
                    label(k, format!("{}–{cursor} of {len}", first + 1))
                        .mono()
                        .size(Type::Small),
                    action(k, "Later")
                        .quiet()
                        .disabled(cursor >= len)
                        .on_press(msg(Action::Page(cursor))),
                ]
                .align_y(Alignment::Center)
                .spacing(k.px(8.)),
            );
        }
        if let Some(next) = controller.season
            && moving.is_none()
        {
            d = d.push(
                action(k, "Add next season")
                    .id("queue-season")
                    .icon(Icon::ListPlus)
                    .on_press(msg(Action::NextSeason(next))),
            );
        }
    } else {
        d = d.say("Add tracks, episodes or movies from your libraries. Start playback when you’re ready.");
    }
    d.action(
        action(
            k,
            if moving.is_some() {
                "Cancel move"
            } else {
                "Close"
            },
        )
        .id(if moving.is_some() {
            "queue-cancel-move"
        } else {
            "queue-close"
        })
        .on_press(close),
    )
}

pub(crate) fn overlay<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let k = state.domains.ui.state.size_provider.kit();
    if !player::offered(state) && !saved_switch::prompt(state) {
        if player::browsing_allowed(state)
            && let Some(sheet) = programme::dialog(&k, state)
        {
            return over(base, Some(sheet));
        }
        return base;
    }
    let dialog = if let Some(prompt) = &state.orders.prompt {
        // Immediate changes should keep the bar and artwork stable. Slow
        // checks expose Cancel while the original item continues playing.
        if let Confirmation::Checking(_, since) = &prompt.request
            && since.elapsed() < std::time::Duration::from_millis(240)
        {
            return base;
        }
        question(&k, state, prompt)
    } else if let Some(sheet) = programme::dialog(&k, state) {
        sheet
    } else if let Some(p) = state.orders.preview.as_ref() {
        preview::view(&k, p)
    } else if state.orders.panel != Panel::Closed {
        overview(&k, state)
    } else {
        return base;
    };
    over(base, Some(dialog))
}

pub(crate) fn up_next_actions(
    state: &State,
    mut tools: iced::widget::Row<'static, DomainMessage>,
    narrow: bool,
) -> iced::widget::Row<'static, DomainMessage> {
    let Some(q) = state.orders.current.as_ref() else {
        return tools;
    };
    let k = &state.domains.ui.state.size_provider.kit();
    if state.orders.station.active() {
        return tools.push(
            action(k, "Channel lineup")
                .quiet()
                .icon(Icon::ListMusic)
                .id("music-channel-lineup")
                .on_press(msg(Action::Open)),
        );
    }
    // Keep queue actions together at the trailing edge. The source
    // can truncate without moving controls on every track change.
    let source = state.orders.queue_source(state);
    let time = (!narrow && state.orders.timer.is_none())
        .then(|| remaining(q, visible(state)))
        .flatten();
    let caption = source
        .into_iter()
        .chain(time)
        .collect::<Vec<_>>()
        .join("  ·  ");
    tools = row![
        label(k, caption).size(Type::Small).ink(Ink::Soft).fill(),
        tools
    ]
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .spacing(k.px(4.));
    let button =
        |title: &'static str, icon| action(k, title).quiet().only_icon(icon);
    tools = tools
        .push(
            button("Edit queue", Icon::Pencil)
                .id("music-edit-queue")
                .on_press(msg(Action::Open)),
        )
        .push(
            button("Save as collection", Icon::Save)
                .on_press(msg(Action::SaveCollection)),
        );
    if group::available(state) && state.orders.invitation.is_none() {
        tools = tools.push(
            button("Play together", Icon::Users)
                .on_press(msg(Action::Share(group::Destination::Invite))),
        );
    }
    if let Some(next) = state.orders.season {
        tools = tools.push(
            button("Add next season", Icon::ListPlus)
                .on_press(msg(Action::NextSeason(next))),
        );
    }

    tools
}

pub(crate) fn up_next(
    state: &State,
    max_height: f32,
) -> Option<Element<'static, DomainMessage>> {
    if !owns(state) {
        return None;
    }
    let q = state.orders.current.as_ref()?;
    let k = &state.domains.ui.state.size_provider.kit();
    if state.orders.station.active() {
        return programme::forecast(k, state, max_height);
    }
    let order = q.order.state();
    let now = order.current_index()?;
    let mut list = column![].spacing(k.px(3.)).width(Length::Fill);

    // Leave the playing row in view even when only one row fits.
    let before = if max_height < k.px(225.) {
        state.orders.row_start(order, now)
    } else {
        state.orders.around_current(order)
    };
    let mut position = before;
    for _ in 0..WINDOW {
        let Some(item) = order.entries.get(position) else {
            break;
        };
        let id = item.occurrence;
        let end = state.orders.row_end(order, position);
        let active = (position..end).contains(&now);
        let collapsed = end > position + 1;
        let group = item
            .block
            .and_then(|id| order.blocks.iter().find(|b| b.id == id));
        let title = if active {
            q.label(order.entries[now].occurrence)
        } else {
            q.label(id)
        };
        let detail = if collapsed {
            let (name, unit) = match group.map(|b| b.kind) {
                Some(PlayBlockKind::Season) => ("Season", "episodes"),
                Some(PlayBlockKind::Album) => ("Album", "tracks"),
                _ => ("Story order", "items"),
            };
            format!(
                "{name}  ·  {} {unit}{}",
                end - position,
                if active { "  ·  Now playing" } else { "" }
            )
        } else if active {
            "Now playing".into()
        } else if position < now {
            "Played".into()
        } else if item.priority {
            "Play next".into()
        } else {
            match item.target.kind {
                QueueMedia::Movie => "Movie",
                QueueMedia::Episode => "Episode",
                QueueMedia::Catalog => "Up next",
            }
            .to_owned()
        };
        let mut line = row![
            row_position(k, position, active),
            row_info(
                k,
                state,
                item,
                title.to_owned(),
                detail,
                active,
                collapsed
            ),
        ]
        .align_y(Alignment::Center)
        .spacing(k.px(8.));
        if let Some(block) = group.filter(|b| {
            collapsed
                || position == before
                || order.entries[position - 1].block != Some(b.id)
        }) {
            let expanded = state.orders.unfolded(block);
            line = line.push(
                action(k, if expanded { "Collapse" } else { "Expand" })
                    .quiet()
                    .only_icon(if expanded {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    })
                    .on_press(msg(Action::Expand(block.id))),
            );
        }
        if position > now + 1 {
            line = line.push(
                action(k, "Play next")
                    .only_icon(Icon::ListStart)
                    .quiet()
                    .disabled(
                        state.orders.leaving()
                            || state.orders.opening.is_some(),
                    )
                    .on_press(msg(Controller::row_edit(
                        order,
                        position,
                        end,
                        Some(Placement::Next),
                    ))),
            );
        }
        if !active {
            line = line.push(
                action(
                    k,
                    if collapsed {
                        "Play from here"
                    } else {
                        "Play this item"
                    },
                )
                .quiet()
                .only_icon(Icon::Play)
                .on_press(msg(Action::Play(id))),
            );
        } else {
            line = line.push(
                iced::widget::Space::new()
                    .width(k.px(ferrex_player_kit::height::CONTROL)),
            );
        }
        list = list.push(line);
        position = end;
    }
    let remaining = order.entries.len().saturating_sub(position);
    if remaining > 0 {
        list = list.push(
            action(k, format!("View all · {} more", remaining))
                .quiet()
                .on_press(msg(Action::Open)),
        );
    }
    let rows = ferrex_player_kit::scroll(
        k,
        iced::widget::container(list)
            .padding(iced::Padding::ZERO.right(k.px(12.))),
    )
    .height(Length::Shrink);
    let rows = ferrex_player_kit::keyed(
        format!("mixed-queue-{now}"),
        iced::widget::container(rows).max_height(max_height),
    );
    Some(column![rule(tone::seam()), rows].spacing(k.px(6.)).into())
}
