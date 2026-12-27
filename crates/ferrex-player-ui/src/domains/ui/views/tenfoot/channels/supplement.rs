use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::authoring::personal::{
            self, Message, PersonalState, PresentationContext as Context,
            activity,
            model::{Board, Progress},
            selection::{self, PageStatus},
        },
        widgets::keyboard_action::couch_action,
    },
};
use ferrex_player_kit::Icon;
use iced::{
    Element, Length,
    widget::{column, container, row},
};
use uuid::Uuid;

/// Remote focus can stop on every history or schedule row. OK has no
/// playback or watch effect, including on another page of a long list.
fn readable<'a>(
    c: Context<'a>,
    key: String,
    body: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let id = iced::widget::Id::from(key);
    let panel = container(body)
        .width(Length::Fill)
        .padding(c.scale(16.))
        .style(move |_| c.palette.panel(c.palette.panel))
        .id(id.clone());
    couch_action(panel, DomainMessage::NoOp, c.scale(1.), id)
}

pub(super) fn activity<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    id: Uuid,
) -> Element<'a, DomainMessage> {
    let page = &state.activity;
    let matches = page.channel_id == Some(id);
    let busy = matches
        && page
            .pending
            .as_ref()
            .is_some_and(|key| key.scene == state.scene);
    let rows = if matches { activity::rows(state) } else { &[] };
    let mut result = column![controls::helper(
        c,
        Icon::RefreshCw,
        if busy {
            "Checking activity…"
        } else {
            "Refresh activity"
        },
        Message::Activity(activity::Message::Load(id)),
        !busy
    ),]
    .spacing(c.scale(12.));
    if !busy && rows.is_empty() {
        result = result.push(c.muted(
            if matches && page.status == PageStatus::Failed {
                "Activity couldn’t be loaded. Refresh to try again."
            } else {
                "Played and skipped titles will appear here."
            },
            24.,
        ));
    }
    for event in rows {
        let mut labels = column![
            c.label(
                event
                    .item
                    .as_ref()
                    .map(|i| i.title.as_str())
                    .unwrap_or("Unavailable programme"),
                26.
            )
        ]
        .spacing(c.scale(6.))
        .width(Length::Fill);
        if let Some(subtitle) = personal::activity_subtitle(c.root, event) {
            labels = labels.push(c.muted(subtitle, 22.));
        }
        if let Some(at) =
            chrono::DateTime::from_timestamp_millis(event.recorded_at_ms)
        {
            labels = labels.push(
                c.muted(
                    at.with_timezone(&chrono::Local)
                        .format("%e %b %Y  ·  %H:%M")
                        .to_string(),
                    22.,
                ),
            );
        }
        let body = row![
            c.label(personal::activity_label(event), 22.)
                .color(c.palette.accent),
            labels
        ]
        .spacing(c.scale(18.));
        result = result.push(readable(
            c,
            format!("tenfoot-channel-event:{}", event.event_id),
            body.into(),
        ));
    }
    if matches && !rows.is_empty() && page.next_cursor.is_some() {
        result = result.push(controls::helper(
            c,
            Icon::ArrowDown,
            "Earlier activity",
            Message::Activity(activity::Message::More),
            !busy,
        ));
    }
    result.into()
}

pub(super) fn choices<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    board: &Board,
) -> Option<Element<'a, DomainMessage>> {
    if !selection::advertised(state)
        || !board
            .sources
            .iter()
            .any(|s| s.progress == Progress::Independent)
    {
        return None;
    }
    let page = &state.selection.page;
    let same = page.channel_id == Some(board.channel_id);
    let busy = same
        && page
            .pending
            .as_ref()
            .is_some_and(|key| key.scene == state.scene);
    let rows = if same {
        selection::saved_rows(state)
    } else {
        &[]
    };
    let (sign, word) = if busy {
        (Icon::RefreshCw, "Checking episodes…")
    } else if rows.is_empty() {
        (Icon::ChevronDown, "Show episode choices")
    } else {
        (Icon::RefreshCw, "Refresh episode choices")
    };
    let load = Message::Selection(selection::Message::Load(board.channel_id));
    let mut result = column![
        c.label("Included episodes", 28.),
        controls::helper(c, sign, word, load, !busy),
    ]
    .spacing(c.scale(12.));
    if same && !busy && rows.is_empty() {
        if page.status == PageStatus::Failed {
            result = result.push(c.muted(
                "Couldn’t check the saved choices. Try refreshing.",
                22.,
            ));
        } else if page.status == PageStatus::Loaded
            && page
                .scope
                .as_ref()
                .is_some_and(|(_, scene)| *scene == state.scene)
        {
            result = result
                .push(c.muted("No individual episode choices saved.", 22.));
        }
    }
    for choice in rows {
        let mut lines = column![c.label(
            choice.title.as_deref().unwrap_or("Unavailable series"),
            26.
        )]
        .spacing(c.scale(6.));
        if choice.title.is_some() {
            lines = lines.push(
                c.muted(personal::selection_label(&choice.selection), 22.),
            );
        }
        result = result.push(readable(
            c,
            format!(
                "tenfoot-channel-choices:{:?}",
                choice.canonical_series_key
            ),
            lines.into(),
        ));
    }
    if same && page.next_cursor.is_some() && !rows.is_empty() {
        result = result.push(controls::helper(
            c,
            Icon::ArrowDown,
            "More series",
            Message::Selection(selection::Message::More),
            !busy,
        ));
    }
    Some(result.into())
}
