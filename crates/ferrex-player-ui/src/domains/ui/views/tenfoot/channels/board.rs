use super::{EditorTarget, controls};
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        self, Message, PersonalState, PresentationContext, model::*,
    },
};
use iced::{
    Alignment, Border, Element, Length,
    widget::{column, container, responsive, row, scrollable},
};
use uuid::Uuid;

/// Pure action projection. Forecast state never decides current playability.
pub(super) fn primary(
    state: &PersonalState,
    board: &Board,
) -> (&'static str, Option<Message>) {
    let supported = state.limits.is_some() && state.authority.is_some();
    let idle = state.playback_pending.is_none();
    if board.status == PlaybackStatus::NeedsAttention {
        return (
            "Retry item",
            (supported && idle)
                .then_some(Message::RetryCurrent(board.channel_id)),
        );
    }
    let has_turn = board
        .current
        .as_ref()
        .is_some_and(|turn| !turn.items.is_empty());
    let ready = has_turn
        || (!board.sources.is_empty()
            && board.status != PlaybackStatus::Waiting);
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
) -> Option<Message> {
    (state.limits.is_some()
        && state.authority.is_some()
        && state.playback_pending.is_none()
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
                controls::action(
                    c,
                    "Reload channel",
                    Message::Open(id),
                    true,
                    false
                ),
                controls::action(
                    c,
                    "Back to channels",
                    Message::Back,
                    true,
                    false
                ),
                controls::errors(state, c),
            ]
            .spacing(c.scale(24.0))
            .into(),
        );
    };
    let identity = row![
        crate::domains::ui::artwork::entity_image(
            c.root,
            crate::domains::ui::artwork::Entity::Channel(id),
            crate::domains::ui::artwork::Variant::Poster,
            None,
            c.scale(80.0),
            c.scale(120.0),
        )
        .map(DomainMessage::Ui),
        row![
            c.label(&board.title, 40.0),
            controls::action(c, "Back to channels", Message::Back, true, false)
        ]
        .spacing(c.scale(24.0))
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .wrap(),
    ]
    .spacing(c.scale(24.0))
    .align_y(Alignment::Center);
    let mut content = column![
        identity,
        row![
            c.muted(personal::order_label(board.source_order), 22.0),
            c.muted(personal::turn_label(board.turn_size), 22.0),
            controls::domain_action(
                c,
                personal::focus_id(&FocusKey::Sources(id)),
                "Sources and settings · Desktop mode",
                editor(EditorTarget::Channel(id)),
                false
            ),
        ]
        .spacing(c.scale(24.0))
        .align_y(Alignment::Center)
        .wrap(),
    ]
    .spacing(c.scale(24.0));
    let mut sources = row![].spacing(c.scale(12.0));
    for source in &board.sources {
        sources = sources.push(controls::domain_action(
            c,
            personal::focus_id(&FocusKey::BoardSource(id, source.id)),
            source.title.clone(),
            editor(EditorTarget::ChannelSource {
                channel_id: id,
                source_id: source.id,
            }),
            board
                .current
                .as_ref()
                .is_some_and(|turn| turn.source_id == source.id),
        ));
    }
    content = content.push(sources.wrap());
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
                controls::domain_action(
                    c,
                    iced::widget::Id::from(format!(
                        "tenfoot-channel-retained-draft:{id}"
                    )),
                    "Continue channel draft in Desktop mode",
                    editor(EditorTarget::RetainedChannelDraft),
                    false
                ),
            ]
            .spacing(c.scale(14.0)),
        );
    }
    let (label, play) = primary(state, board);
    let idle = state.limits.is_some()
        && state.authority.is_some()
        && state.playback_pending.is_none();
    let pending_focus = state
        .playback_pending
        .filter(|_| state.limits.is_some() && state.authority.is_some())
        .and_then(|(_, intent)| match intent {
            personal::PlaybackIntent::Play(channel)
            | personal::PlaybackIntent::Resume(channel)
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
            c.label("Current turn", 30.0),
            c.muted(
                if board.status == PlaybackStatus::Playing {
                    "Playing"
                } else {
                    "Saved place"
                },
                22.0
            )
        ]
        .spacing(c.scale(20.0))
        .align_y(Alignment::Center)
        .wrap()
    ]
    .spacing(c.scale(20.0));
    current = current.push(
        row![
            controls::retained_domain_action(
                c,
                personal::focus_id(&FocusKey::Play(id)),
                label,
                play.map(controls::message),
                false,
                pending_focus.as_ref()
                    == Some(&personal::focus_id(&FocusKey::Play(id)))
            ),
            controls::retained_domain_action(
                c,
                personal::focus_id(&FocusKey::NextTurn(id)),
                "Next turn",
                next_turn(state, board).map(controls::message),
                false,
                pending_focus.as_ref()
                    == Some(&personal::focus_id(&FocusKey::NextTurn(id)))
            ),
            controls::retained_domain_action(
                c,
                personal::action_id(&Message::Exit(id)),
                "Exit channel",
                (idle && board.has_started)
                    .then(|| controls::message(Message::Exit(id))),
                false,
                pending_focus.as_ref()
                    == Some(&personal::action_id(&Message::Exit(id)))
            ),
        ]
        .spacing(c.scale(16.0))
        .wrap(),
    );
    if let Some(turn) = &board.current {
        current = current.push(
            row![
                c.label(&turn.source_title, 26.0),
                c.muted(personal::progress_label(turn.progress), 22.0)
            ]
            .spacing(c.scale(20.0))
            .wrap(),
        );
        for (index, item) in turn.items.iter().enumerate() {
            current = current.push(item_row(
                c,
                item,
                &turn.key,
                index,
                board.item_index,
            ));
        }
    } else {
        current = current.push(c.muted(
            if board.sources.is_empty() {
                "No sources · Saved place kept"
            } else if board.status == PlaybackStatus::Waiting {
                "Waiting for new episodes"
            } else {
                "Ready to play"
            },
            26.0,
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
                    radius: 6.0.into(),
                },
                ..c.palette.panel(c.palette.panel)
            }),
    );
    content = content.push(playback_status(state, c));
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
    c: PresentationContext<'a>,
    item: &'a ItemView,
    turn: &str,
    index: usize,
    item_index: usize,
) -> Element<'a, DomainMessage> {
    let current = index == item_index;
    let mut copy = column![
        c.muted(
            if current {
                "Current item"
            } else if index < item_index {
                "Earlier in this turn"
            } else {
                "Then, in this turn"
            },
            22.0
        ),
        c.label(&item.title, if current { 32.0 } else { 28.0 })
    ]
    .spacing(c.scale(8.0))
    .width(Length::Fill);
    if let Some(subtitle) = c.item_subtitle(item) {
        copy = copy.push(c.muted(subtitle, 24.0));
    }
    copy = copy.push(c.muted(personal::duration(item.duration_ms), 22.0));
    if current && item.position_ms > 0 {
        copy = copy.push(c.muted(
            format!(
                "Resume at {}:{:02}",
                item.position_ms / 60_000,
                item.position_ms / 1000 % 60
            ),
            24.0,
        ));
    }
    let occurrence = item
        .occurrence_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| format!("{index}:{:?}", item.media_id));
    copy = copy.push(controls::domain_action(
        c,
        iced::widget::Id::from(format!("tenfoot-watch:{turn}:{occurrence}")),
        "Watch record",
        Some(controls::message(Message::Watch(item.media_id))),
        false,
    ));
    let content: Element<'a, DomainMessage> = if current {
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

fn playback_status<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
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
    if let Some(error) = &state.playback_error {
        content = content.push(c.label(error.to_string(), 24.0));
        content = content.push(if state.playback_pending.is_some() {
            controls::action(
                c,
                "Retry playback action",
                Message::RetryPlayback,
                true,
                false,
            )
        } else {
            controls::action(c, "Reload channel", Message::Refresh, true, false)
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
            controls::action(
                c,
                "Refresh upcoming",
                Message::Refresh,
                !state
                    .reads
                    .in_flight(&ReadTarget::Forecast(board.channel_id)),
                false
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
    } else if future.stale {
        content = content.push(c.muted("Upcoming out of date", 24.0));
    }
    let columns = ((viewport_width - c.scale(64.0)) / c.scale(520.0))
        .floor()
        .clamp(1.0, 3.0) as usize;
    let count = future.turns.len().min(state.forecast_groups.max(3));
    for turns in future.turns[..count].chunks(columns) {
        let mut groups = row![].spacing(c.scale(18.0));
        for turn in turns {
            let mut group = column![
                row![
                    c.label(&turn.source_title, 28.0),
                    c.muted(personal::progress_label(turn.progress), 22.0)
                ]
                .spacing(c.scale(18.0))
                .wrap()
            ]
            .spacing(c.scale(12.0));
            for item in &turn.items {
                let mut labels =
                    column![c.label(&item.title, 26.0)].spacing(c.scale(6.0));
                if let Some(subtitle) = c.item_subtitle(item) {
                    labels = labels.push(c.muted(subtitle, 24.0));
                }
                group =
                    group.push(labels.push(
                        c.muted(personal::duration(item.duration_ms), 22.0),
                    ));
            }
            if turn.partial {
                group = group.push(c.muted("Preview continues", 22.0));
            }
            let id =
                iced::widget::Id::from(format!("tenfoot-future:{}", turn.key));
            let reading = container(group)
                .id(iced::widget::Id::from(format!(
                    "tenfoot-future:{}",
                    turn.key
                )))
                .padding(c.scale(20.0))
                .width(Length::FillPortion(1))
                .style(move |_| c.palette.panel(c.palette.panel));
            // A read-only turn remains reachable below the viewport. OK has
            // no playback/watch effect; focus only reveals its current text.
            groups = groups.push(crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                reading, DomainMessage::NoOp, c.scale(1.0), id));
        }
        content = content.push(groups);
    }
    if future.turns.len() > state.forecast_groups.max(3) {
        content = content.push(controls::action(
            c,
            "Show more turns",
            Message::ShowMoreForecast,
            true,
            false,
        ));
    }
    for notice in &future.notices {
        content = content.push(crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            c.muted(&notice.message, 24.0), DomainMessage::NoOp, c.scale(1.0),
            iced::widget::Id::from(format!("tenfoot-source-notice:{}:{}", board.channel_id, notice.source_id))));
    }
    if future.has_more {
        content = content.push(c.muted("More turns ahead", 22.0));
    }
    content.into()
}
