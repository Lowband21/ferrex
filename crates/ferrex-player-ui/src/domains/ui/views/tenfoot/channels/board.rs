use super::{EditorTarget, controls};
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        self, Message, PersonalState, PresentationContext, model::*,
    },
};
use ferrex_player_kit::Icon;
use iced::{
    Alignment, Border, Element, Length,
    widget::{column, container, responsive, row, scrollable},
};
use uuid::Uuid;

/// Pure action projection. Forecast state never decides current playability.
pub(super) fn primary(
    state: &PersonalState,
    board: &Board,
    retained: bool,
) -> (&'static str, Option<Message>) {
    let supported = state.limits.is_some() && state.authority.is_some();
    let idle = state.playback_pending.is_none();
    if state.takeover_offered(board.channel_id) {
        return (
            "Move playback here",
            (supported && idle).then_some(Message::TakeOver(board.channel_id)),
        );
    }
    if board.status == PlaybackStatus::NeedsAttention {
        return (
            "Retry programme",
            (supported && idle).then_some(if retained {
                Message::RetryCurrent(board.channel_id)
            } else {
                Message::Resume(board.channel_id)
            }),
        );
    }
    let has_turn = board
        .current
        .as_ref()
        .is_some_and(|turn| !turn.items.is_empty());
    if !has_turn && board.status == PlaybackStatus::Waiting {
        // A waiting channel has no item to skip. Resume can switch from a
        // different active channel, and will play a new turn if one is ready.
        return (
            "Check for episodes",
            (supported && idle && !board.sources.is_empty())
                .then_some(Message::Resume(board.channel_id)),
        );
    }
    let ready = has_turn || !board.sources.is_empty();
    let label = if board.has_started { "Resume" } else { "Play" };
    (
        label,
        (supported && idle && ready).then_some(if board.has_started {
            Message::Resume(board.channel_id)
        } else {
            Message::Play(board.channel_id)
        }),
    )
}

pub(super) fn next_turn(
    state: &PersonalState,
    board: &Board,
    retained: bool,
) -> Option<Message> {
    (retained
        && state.limits.is_some()
        && state.authority.is_some()
        && state.playback_pending.is_none()
        && (!board.replaying || state.item_navigation)
        && !state.takeover_offered(board.channel_id)
        && board
            .current
            .as_ref()
            .is_some_and(|turn| !turn.items.is_empty()))
    .then_some(Message::NextTurn(board.channel_id))
}

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    id: Uuid,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
) -> Element<'a, DomainMessage> {
    responsive(move |bounds| board_contents(state, c, id, editor, bounds.width))
        .into()
}

fn board_contents<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    id: Uuid,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
    viewport_width: f32,
) -> Element<'a, DomainMessage> {
    let Some(board) = state.boards.get(&id) else {
        return board_page(
            c,
            id,
            column![
                c.label("Channel", 40.0),
                c.muted(
                    if state.reads.in_flight(&ReadTarget::Session(id)) {
                        "Loading your channel…"
                    } else {
                        "Couldn’t load this channel."
                    },
                    26.0
                ),
                controls::helper(
                    c,
                    Icon::RefreshCw,
                    "Reload channel",
                    Message::Open(id),
                    true
                ),
                controls::helper(
                    c,
                    Icon::ArrowLeft,
                    "Back to channels",
                    Message::Back,
                    true
                ),
                controls::errors(state, c),
            ]
            .spacing(c.scale(24.0))
            .into(),
        );
    };
    use personal::programme::{Action, Section};
    let mut heading = row![].spacing(c.scale(20.)).align_y(Alignment::Center);
    if viewport_width >= c.scale(760.) {
        heading = heading.push(
            personal::guide_cover(
                c,
                id,
                &board.title,
                c.scale(120.),
                c.scale(80.),
            )
            .map(controls::message),
        );
    }
    heading = heading.push(
        column![
            c.label(&board.title, 36.),
            c.muted(
                format!(
                    "{}   ·   {}",
                    personal::order_label(board.source_order),
                    personal::turn_label(board.turn_size)
                ),
                22.
            )
        ]
        .spacing(c.scale(4.))
        .width(Length::Fill),
    );
    let activity = personal::activity::advertised(state);
    let section = if !activity && state.section == Section::Activity {
        Section::Programme
    } else {
        state.section
    };
    let mut navigation = row![controls::helper(
        c,
        Icon::ArrowLeft,
        "All channels",
        Message::Back,
        true
    )]
    .align_y(Alignment::Center)
    .spacing(c.scale(14.));
    for (target, label) in [
        (Section::Programme, "Programme"),
        (Section::Schedule, "Schedule"),
        (Section::Activity, "Recent activity"),
    ] {
        if target != Section::Activity || activity {
            navigation = navigation.push(controls::tab(
                c,
                label,
                Message::Programme(Action::Switch {
                    scene: state.scene,
                    section: target,
                }),
                target == section,
            ));
        }
    }
    use crate::domains::ui::artwork::{self, Entity};
    let can_edit = state.guide.can_edit(id);
    navigation = navigation.push(
        crate::domains::ui::sharing::channel_entry(
            c.root,
            id,
            &board.title,
            state.authority.is_some(),
        )
        .map(DomainMessage::Ui),
    );
    navigation = navigation.push(
        artwork::entry(
            c.root,
            Entity::Channel(id),
            &board.title,
            can_edit && state.authority.is_some(),
        )
        .map(DomainMessage::Ui),
    );
    let mut content = column![navigation.wrap(), heading].spacing(c.scale(18.));
    if section == Section::Activity {
        content = content
            .push(super::supplement::activity(state, c, id))
            .push(controls::errors(state, c));
        return board_page(c, id, content.into());
    }
    if section == Section::Schedule {
        if can_edit {
            let desktop = editor(EditorTarget::Channel(id));
            content=content.push(row![
            controls::action(c,"Edit here",Message::Edit(id),desktop.is_some(),true),
            controls::domain_helper(c,iced::widget::Id::from("tenfoot-channel-desktop"),
                Icon::Monitor,"Edit sources & schedule in Desktop mode",desktop)
        ].spacing(c.scale(12.)).wrap()).push(c.muted(if board.sources.is_empty(){"Add a series or collection to start a turn."}else{"Each source gets a turn. Select a source to change its progress and playback settings."},22.));
        }
        for (index, source) in board.sources.iter().enumerate() {
            let selected = board
                .current
                .as_ref()
                .is_some_and(|turn| turn.source_id == source.id);
            let title = format!("{:02}   {}", index + 1, source.title);
            let detail = format!(
                "{}{}{}",
                personal::progress_label(source.progress),
                if source.caught_up == CaughtUp::Repeat {
                    " · Repeat when caught up"
                } else {
                    ""
                },
                if selected { " · Current turn" } else { "" }
            );
            content = content.push(controls::entry(
                c,
                personal::focus_id(&FocusKey::BoardSource(id, source.id)),
                title,
                detail,
                editor(EditorTarget::ChannelSource {
                    channel_id: id,
                    source_id: source.id,
                })
                .map(|_| {
                    controls::message(Message::EditSource {
                        channel_id: id,
                        source_id: source.id,
                    })
                }),
                selected,
            ));
        }
        if can_edit
            && let Some(choices) = super::supplement::choices(state, c, board)
        {
            content = content.push(choices);
        }
        let blocked_reason =
            crate::domains::ui::shell_ui::tenfoot::editor_blocked_reason(
                c.root,
                EditorTarget::Channel(id),
            )
            .or_else(|| {
                board.sources.iter().find_map(|source| {
                crate::domains::ui::shell_ui::tenfoot::editor_blocked_reason(
                    c.root,
                    EditorTarget::ChannelSource {
                        channel_id: id,
                        source_id: source.id,
                    },
                )
            })
            });
        if let Some(reason) = blocked_reason {
            content = content.push(
                column![
                    c.muted(reason, 24.0),
                    controls::action(
                        c,
                        "Continue draft here",
                        Message::Guide(personal::guide::Action::ContinueDraft),
                        true,
                        true
                    ),
                    controls::domain_helper(
                        c,
                        iced::widget::Id::from(format!(
                            "tenfoot-channel-retained-draft:{id}"
                        )),
                        Icon::Monitor,
                        "Continue channel draft in Desktop mode",
                        editor(EditorTarget::RetainedChannelDraft),
                    ),
                ]
                .spacing(c.scale(14.0)),
            );
        }
        return board_page(
            c,
            id,
            content.push(controls::errors(state, c)).into(),
        );
    }
    if board.sources.is_empty()
        && board.current.is_none()
        && board.status != PlaybackStatus::NeedsAttention
        && !board.has_started
        && !state.takeover_offered(id)
    {
        if !can_edit {
            return board_page(
                c,
                id,
                content.push(c.muted("No sources yet", 22.)).into(),
            );
        }
        let hint = crate::domains::ui::shell_ui::tenfoot::editor_blocked_reason(
            c.root,
            EditorTarget::Channel(id),
        );
        let mut empty=column![
            c.label("Choose what plays here",30.).color(c.palette.accent),
            c.muted("Add a series or a collection to see the first turn. You can review the schedule before saving.",23.),
            controls::action(c,"Add sources",Message::Edit(id),editor(EditorTarget::Channel(id)).is_some(),true)
        ].spacing(c.scale(16.));
        if let Some(hint) = hint {
            empty =
                empty.push(c.muted(hint, 22.)).push(controls::domain_helper(
                    c,
                    iced::widget::Id::from(format!(
                        "tenfoot-channel-retained-draft:{id}"
                    )),
                    Icon::Monitor,
                    "Continue channel draft in Desktop mode",
                    editor(EditorTarget::RetainedChannelDraft),
                ));
        }
        let panel = container(empty)
            .padding(c.scale(24.))
            .width(Length::Fill)
            .style(move |_| c.palette.panel(c.palette.panel));
        return board_page(
            c,
            id,
            content.push(panel).push(controls::errors(state, c)).into(),
        );
    }
    let takeover = state.takeover_offered(id);
    let retained=crate::domains::ui::channels::playback_bridge::personal::retained_ticket(c.root)
        .is_some_and(|ticket|ticket.ticket.channel_id==id);
    let (label, play) = primary(state, board, retained);
    let preview = board
        .future
        .turns
        .first()
        .filter(|_| {
            board.current.is_none()
                && !board.future.is_stale()
                && state.forecast_error.is_none()
                && !matches!(
                    board.status,
                    PlaybackStatus::Waiting | PlaybackStatus::NeedsAttention
                )
        })
        .and_then(|turn| turn.items.first());
    let selected = state
        .guide
        .facts
        .get(&id)
        .is_some_and(|facts| facts.selected)
        || retained;
    let idle = state.limits.is_some()
        && state.authority.is_some()
        && state.playback_pending.is_none();
    let pending_focus = state
        .playback_pending
        .filter(|_| state.limits.is_some() && state.authority.is_some())
        .and_then(|(_, intent)| match intent {
            personal::PlaybackIntent::Play(channel)
            | personal::PlaybackIntent::Resume(channel)
            | personal::PlaybackIntent::TakeOver(channel)
            | personal::PlaybackIntent::Retry(channel)
                if channel == id =>
            {
                Some(personal::focus_id(&FocusKey::Play(id)))
            }
            personal::PlaybackIntent::NextTurn(channel) if channel == id => {
                Some(personal::focus_id(&FocusKey::NextTurn(id)))
            }
            personal::PlaybackIntent::Exit(channel) if channel == id => {
                Some(personal::action_id(&Message::Exit(id)))
            }
            _ => None,
        });
    let mut current = column![
        row![
            c.label(
                if preview.is_some() {
                    "First up"
                } else if board.current.is_none() {
                    "Programme"
                } else if board.replaying {
                    "Replay"
                } else if board.has_started {
                    "Current programme"
                } else {
                    "First up"
                },
                30.
            )
            .color(c.palette.accent),
            c.muted(
                match board.status {
                    _ if preview.is_some() => "Preview",
                    PlaybackStatus::Playing if retained => "In player",
                    PlaybackStatus::Playing => "Saved place",
                    PlaybackStatus::NeedsAttention => "Needs attention",
                    PlaybackStatus::Waiting => "Waiting for new episodes",
                    _ if board.has_started => "Saved place",
                    _ => "Ready to play",
                },
                22.
            )
        ]
        .spacing(c.scale(20.0))
        .align_y(Alignment::Center)
        .wrap()
    ]
    .spacing(c.scale(20.0));
    if takeover {
        current=current.push(c.muted("Another device is using Channels. Moving playback here will stop it there.",22.));
    }
    let mut actions = row![controls::retained_domain_action(
        c,
        personal::focus_id(&FocusKey::Play(id)),
        label,
        play.map(controls::message),
        true,
        pending_focus.as_ref()
            == Some(&personal::focus_id(&FocusKey::Play(id)))
    )]
    .spacing(c.scale(16.));
    let next = next_turn(state, board, retained);
    let next_id = personal::focus_id(&FocusKey::NextTurn(id));
    if next.is_some() || pending_focus.as_ref() == Some(&next_id) {
        actions = actions.push(controls::retained_domain_action(
            c,
            next_id.clone(),
            if board.replaying {
                "Next title"
            } else {
                "Next turn"
            },
            next.map(controls::message),
            false,
            pending_focus.as_ref() == Some(&next_id),
        ));
    }
    let exit_id = personal::action_id(&Message::Exit(id));
    if (selected && board.has_started && !takeover)
        || pending_focus.as_ref() == Some(&exit_id)
    {
        actions = actions.push(controls::retained_domain_action(
            c,
            exit_id.clone(),
            "Exit channel",
            (idle && !takeover && selected && board.has_started)
                .then(|| controls::message(Message::Exit(id))),
            false,
            pending_focus.as_ref() == Some(&exit_id),
        ));
    }
    current = current.push(actions.wrap());
    if let Some(turn) = &board.current {
        if let Some(item) = turn.items.get(board.item_index) {
            if item.occurrence_id.is_some() {
                current =
                    current.push(c.muted(c.turn_caption(turn, item), 22.));
            }
            current = current.push(item_row(
                state,
                c,
                item,
                &turn.key,
                board.item_index,
                board.item_index,
                viewport_width,
            ));
        }
    } else {
        if let Some(item) = preview {
            current = current.push(c.label(&item.title, 30.));
            if let Some(subtitle) = c.item_subtitle(item) {
                current = current.push(c.muted(subtitle, 23.));
            }
        }
        current = current.push(c.muted(
            if board.sources.is_empty() {
                "Add a source in Schedule. Your saved place is kept."
            } else if board.status == PlaybackStatus::Waiting {
                "Checking starts playback if a new episode is ready."
            } else if board.status == PlaybackStatus::NeedsAttention {
                "Try again to pick up where playback stopped."
            } else {
                "The next turn is chosen when playback starts."
            },
            22.0,
        ));
    }
    content = content.push(
        container(current)
            .padding(c.scale(24.0))
            .width(Length::Fill)
            .style(move |_| container::Style {
                border: Border {
                    color: c.palette.line,
                    width: 2.0,
                    ..Default::default()
                },
                ..c.palette.panel(c.palette.panel)
            }),
    );
    content = content.push(playback_status(state, c, id));
    if let Some(turn) = &board.current {
        if turn.items.len() > board.item_index.saturating_add(1) {
            content = content.push(c.label(
                if board.replaying {
                    "Next title"
                } else {
                    "Next in this turn"
                },
                28.,
            ));
            for (index, item) in
                turn.items.iter().enumerate().skip(board.item_index + 1)
            {
                content = content.push(item_row(
                    state,
                    c,
                    item,
                    &turn.key,
                    index,
                    board.item_index,
                    viewport_width,
                ));
            }
        }
        if board.item_index > 0 {
            content = content.push(c.label("Earlier in this turn", 28.));
            for (index, item) in
                turn.items.iter().enumerate().take(board.item_index)
            {
                content = content.push(item_row(
                    state,
                    c,
                    item,
                    &turn.key,
                    index,
                    board.item_index,
                    viewport_width,
                ));
            }
        }
    }
    content = content.push(forecast(state, c, board, viewport_width));
    content = content.push(controls::errors(state, c));
    board_page(c, id, content.into())
}

fn board_page<'a>(
    c: PresentationContext<'a>,
    id: Uuid,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    container(
        scrollable(
            container(content)
                .padding([c.scale(32.0), 0.0])
                .width(Length::Fill),
        )
        .id(iced::widget::Id::from(format!("personal-board:{id}")))
        .on_scroll(|v| {
            controls::message(Message::BoardScrolled(v.absolute_offset().y))
        })
        .width(Length::Fill)
        .height(Length::Fill),
    )
    // Keep the same initial gutter and absolute content offsets. Vertical
    // breathing room scrolls away so a scaled action and its ring can fit.
    .padding([0.0, c.scale(32.0)])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.palette.panel(c.palette.background))
    .into()
}

fn item_row<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    item: &'a ItemView,
    turn: &str,
    index: usize,
    item_index: usize,
    viewport_width: f32,
) -> Element<'a, DomainMessage> {
    let current = index == item_index;
    let mut copy =
        column![c.label(&item.title, if current { 32.0 } else { 28.0 })]
            .spacing(c.scale(8.0))
            .width(Length::Fill);
    if item.occurrence_id.is_none() {
        if let Some(message) = &item.subtitle {
            copy = copy.push(c.muted(message, 24.));
        }
        return container(copy)
            .padding(c.scale(18.))
            .width(Length::Fill)
            .into();
    }
    if let Some(subtitle) = c.item_subtitle(item) {
        copy = copy.push(c.muted(subtitle, 24.0));
    }
    copy = copy.push(c.muted(personal::duration(item.duration_ms), 22.0));
    if current && item.position_ms >= 1000 {
        copy = copy.push(c.muted(
            format!("Resume at {}", personal::guide_clock(item.position_ms)),
            24.0,
        ));
    }
    let occurrence = item
        .occurrence_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| format!("{index}:{:?}", item.media_id));
    let mut links = row![].spacing(c.scale(12.));
    links = links.push(controls::helper(
        c,
        Icon::Info,
        "Details",
        detail(state, item, turn, index),
        true,
    ));
    links = links.push(controls::domain_helper(
        c,
        iced::widget::Id::from(format!("tenfoot-watch:{turn}:{occurrence}")),
        Icon::History,
        "Watch record",
        Some(controls::message(Message::Watch(item.media_id))),
    ));
    copy = copy.push(links.wrap());
    let content: Element<'a, DomainMessage> =
        if current && viewport_width >= c.scale(720.) {
            row![
                c.artwork(
                    item.media_id,
                    format!("personal-turn:{turn}:{:?}", item.media_id),
                    144.0
                )
                .map(|_| controls::message(Message::Noop)),
                copy
            ]
            .spacing(c.scale(24.0))
            .align_y(Alignment::Center)
            .into()
        } else {
            copy.into()
        };
    container(content)
        .id(iced::widget::Id::from(format!(
            "tenfoot-committed:{turn}:{occurrence}"
        )))
        .padding(c.scale(18.0))
        .width(Length::Fill)
        .style(move |_| {
            c.palette.panel(if current {
                c.palette.raised
            } else {
                c.palette.panel
            })
        })
        .into()
}

pub(super) fn detail(
    state: &PersonalState,
    item: &ItemView,
    turn: &str,
    position: usize,
) -> Message {
    Message::Programme(personal::programme::Action::Details {
        scene: state.scene,
        turn: turn.to_owned(),
        position,
        media: item.media_id,
        occurrence: item.occurrence_id,
    })
}

fn playback_status<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    id: Uuid,
) -> Element<'a, DomainMessage> {
    let mut content = column![].spacing(c.scale(14.0));
    if state.playback_pending.is_some() {
        content = content.push(c.muted(
            if state.playback_error.is_some() {
                "Playback unconfirmed"
            } else {
                "Playback pending…"
            },
            24.0,
        ));
    }
    if let Some(error) = state.playback_error_for(id)
        && !state.takeover_offered(id)
    {
        content = content.push(c.label(error.to_string(), 24.0));
        content = content.push(if state.playback_pending.is_some() {
            controls::helper(
                c,
                Icon::RefreshCw,
                "Retry playback action",
                Message::RetryPlayback,
                true,
            )
        } else {
            controls::helper(
                c,
                Icon::RefreshCw,
                "Reload channel",
                Message::Refresh,
                true,
            )
        });
    }
    content.into()
}

fn forecast<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    board: &'a Board,
    viewport_width: f32,
) -> Element<'a, DomainMessage> {
    let future = &board.future;
    let committed = board
        .current
        .as_ref()
        .is_some_and(|turn| !turn.items.is_empty());
    let mut content = column![
        row![
            c.label("Upcoming turns", 30.0),
            controls::helper(
                c,
                Icon::RefreshCw,
                "Refresh upcoming",
                Message::Refresh,
                !state
                    .reads
                    .in_flight(&ReadTarget::Forecast(board.channel_id))
            )
        ]
        .spacing(c.scale(20.0))
        .align_y(Alignment::Center)
        .wrap(),
        c.muted(
            if committed {
                "Upcoming may change · Current turn kept"
            } else {
                "Upcoming may change"
            },
            22.0
        )
    ]
    .spacing(c.scale(18.0));
    if state.forecast_error.is_some() {
        content = content.push(c.label(
            if committed {
                "Upcoming refresh failed · Current turn kept"
            } else {
                "Upcoming refresh failed"
            },
            24.0,
        ));
        if let Some(error) = &state.forecast_error {
            content = content.push(c.muted(error, 22.0));
        }
    } else if future.is_stale() {
        content = content.push(c.muted("Upcoming out of date", 24.0));
    }
    if future.is_stale() || state.forecast_error.is_some() {
        return content.into();
    }
    let columns = ((viewport_width - c.scale(64.0)) / c.scale(520.0))
        .floor()
        .clamp(1.0, 3.0) as usize;
    let count = future.turns.len().min(state.forecast_groups.max(3));
    for (group_index, turns) in
        future.turns[..count].chunks(columns).enumerate()
    {
        let mut groups = row![].spacing(c.scale(18.0));
        for (offset, turn) in turns.iter().enumerate() {
            let number = group_index * columns + offset + 1;
            let mut group = column![
                row![
                    c.label(
                        format!("Turn {number} · {}", turn.source_title),
                        28.0
                    ),
                    c.muted(personal::progress_label(turn.progress), 22.0)
                ]
                .spacing(c.scale(18.0))
                .wrap()
            ]
            .spacing(c.scale(12.0));
            for (index, item) in turn.items.iter().enumerate() {
                let mut labels =
                    column![c.label(&item.title, 26.0)].spacing(c.scale(6.0));
                if let Some(subtitle) = c.item_subtitle(item) {
                    labels = labels.push(c.muted(subtitle, 24.0));
                }
                labels = labels
                    .push(c.muted(personal::duration(item.duration_ms), 22.));
                labels = labels.push(controls::helper(
                    c,
                    Icon::Info,
                    "Details",
                    detail(state, item, &turn.key, index),
                    true,
                ));
                group = group.push(labels);
            }
            if let Some(note) = future.turn_note(turn) {
                group = group.push(c.muted(note, 22.0));
            }

            let reading = container(group)
                .id(iced::widget::Id::from(format!(
                    "tenfoot-future:{}",
                    turn.key
                )))
                .padding(c.scale(20.0))
                .width(Length::FillPortion(1))
                .style(move |_| c.palette.panel(c.palette.panel));
            groups = groups.push(reading);
        }
        content = content.push(groups);
    }
    if future.turns.len() > state.forecast_groups.max(3) {
        content = content.push(controls::helper(
            c,
            Icon::ArrowDown,
            "Show more turns",
            Message::ShowMoreForecast,
            true,
        ));
    }
    for notice in &future.notices {
        content = content.push(
            crate::domains::ui::widgets::keyboard_action::couch_action(
                c.muted(&notice.message, 24.0),
                DomainMessage::NoOp,
                c.scale(1.0),
                iced::widget::Id::from(format!(
                    "tenfoot-source-notice:{}:{}",
                    board.channel_id, notice.source_id
                )),
            ),
        );
    }
    if future.has_more {
        content = content.push(c.muted("More turns ahead", 22.0));
    }
    content.into()
}
