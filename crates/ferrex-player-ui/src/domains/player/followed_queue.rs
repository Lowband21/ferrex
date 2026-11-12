//! Queue projection and reusable panel for D's followed-session Now Playing.

use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::player_prelude::{EpisodeID, MediaID, MediaIDLike, MovieID};
use ferrex_model::Media;
use ferrex_presentation::{
    play_intent::MediaKey,
    queue::{
        Queue, QueueFacts, QueueItem, QueueSource, queue_window,
        queue_window_offset,
    },
};
use ferrex_remote_core::wire::{Item, Session};
use iced::{
    Element, Length,
    widget::{
        Space, button, column, container, progress_bar, row, scrollable, text,
    },
};

/// Ordering comes only from the pushed session. Metadata lookup never gates a control.
pub(crate) fn projection(
    state: &State,
    session: &Session,
    position_us: u64,
    offset: Option<u32>,
) -> Queue {
    if let Some(channel) = &session.channel
        && let Some(document) = crate::domains::ui::channels::remote_playback::retained_queue_session(state, channel.channel_id)
    {
        use ferrex_core::api::types::channels::ChannelSessionDocument;
        let current = match &document {
            ChannelSessionDocument::Finite(value) => value.lineup.entries.get(value.cursor)
                .filter(|entry| entry.media_id.to_uuid() == session.item.id).map(|entry| entry.occurrence_id.to_string()),
            ChannelSessionDocument::Personal(value) => value.current_turn.as_ref()
                .and_then(|turn| turn.items.get(usize::from(value.item_index)))
                .filter(|entry| entry.media_id.to_uuid() == session.item.id).map(|entry| entry.occurrence_id.to_string()),
        };
        if let Some((facts, mut items)) = super::queue::channel_document_queue(state, document,
            channel.title.as_str().into(), current.clone(), true)
        {
            if let Some(item) = items.iter_mut().find(|item| Some(&item.key) == current.as_ref()) {
                item.position_ms = position_us / 1000;
                item.duration_ms = session.duration_us.map(|value| value / 1000).or(item.duration_ms);
            }
            let cursor = items.iter().position(|item|Some(&item.key)==facts.current_key.as_ref()).unwrap_or(0);
            let offset=offset.unwrap_or_else(||queue_window_offset(cursor as u32));
            return queue_window(facts, offset, items.get(offset as usize..).unwrap_or_default());
        }
    }
    if let Some(channel) = &session.channel {
        return queue_window(
            QueueFacts {
                source: QueueSource::Channel,
                title: channel.title.as_str().into(),
                current_key: None,
                total_entries: 0,
                previous: None,
                next: None,
                channel_can_next: false,
                up_next: None,
                channel_next_turn: channel.kind
                    == ferrex_remote_core::wire::ChannelKind::Personal,
            },
            0,
            &[],
        );
    }
    let mut items = Vec::with_capacity(session.queue.len() + 1);
    for (index, item) in std::iter::once(&session.item)
        .chain(session.queue.iter())
        .enumerate()
    {
        let (title, subtitle, poster) = metadata(state, item);
        items.push(QueueItem {
            key: format!("remote:{}:{index}:{}", session.id.0, item.id),
            media_id: Some(MediaKey(item.id)),
            title,
            subtitle,
            poster,
            duration_ms: (index == 0)
                .then_some(session.duration_us)
                .flatten()
                .map(|duration| duration / 1000),
            position_ms: if index == 0 { position_us / 1000 } else { 0 },
            played: false,
            needs_attention: false,
            available: true,
        });
    }
    let channel = session.channel.as_ref();
    let facts = QueueFacts {
        source: if channel.is_some() {
            QueueSource::Channel
        } else if session.queue.is_empty() {
            QueueSource::OneOff
        } else {
            QueueSource::Series
        },
        title: channel
            .map(|channel| channel.title.as_str().to_owned())
            .unwrap_or_else(|| "Now Playing".into()),
        current_key: items.first().map(|item| item.key.clone()),
        total_entries: items.len() as u32,
        previous: None,
        next: items.get(1).cloned(),
        channel_can_next: channel.is_some(),
        up_next: None,
        channel_next_turn: false,
    };
    queue_window(
        facts,
        offset.unwrap_or(0),
        items
            .get(offset.unwrap_or(0) as usize..)
            .unwrap_or_default(),
    )
}

fn metadata(state: &State, item: &Item) -> (String, String, Option<String>) {
    let repo = &state.domains.ui.state.repo_accessor;
    if let Ok(Media::Episode(episode)) =
        repo.get(&MediaID::Episode(EpisodeID(item.id)))
    {
        return (
            episode.details.name.clone(),
            format!(
                "S{:02} E{:02}",
                episode.season_number.value(),
                episode.episode_number.value()
            ),
            episode.details.primary_still_iid.map(|iid| iid.to_string()),
        );
    }
    if let Ok(Media::Movie(movie)) = repo.get(&MediaID::Movie(MovieID(item.id)))
    {
        return (movie.title.to_string(), String::new(), None);
    }
    ("Title unavailable".into(), String::new(), None)
}

/// D owns open/page/jump messages and the explicit followed leader target.
pub(crate) fn panel(
    queue: &Queue,
    close: DomainMessage,
    page: impl Fn(u32) -> DomainMessage,
    jump: impl Fn(String) -> DomainMessage,
) -> Element<'static, DomainMessage> {
    let mut entries = column![].spacing(6);
    for entry in &queue.entries {
        let mut content = column![
            text(entry.item.subtitle.clone()).size(14),
            text(entry.item.title.clone()).size(20),
            text(entry.status_label.clone()).size(14)
        ]
        .spacing(4);
        if entry.is_current
            && let Some(progress) = entry.progress_bp
        {
            content = content
                .push(progress_bar(0.0..=10_000.0, progress as f32).girth(3));
        }
        let message = (!entry.locked).then(|| jump(entry.item.key.clone()));
        let button = button(content)
            .on_press_maybe(message.clone())
            .width(Length::Fill)
            .padding(12);
        let element: Element<'static, DomainMessage> = if let Some(message) =
            message
        {
            crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(button,message,1.0,format!("remote-queue-item:{}",entry.item.key))
        } else {
            button.into()
        };
        entries = entries.push(element);
    }
    let mut content = column![
        row![
            text(queue.facts.title.clone()).size(24),
            Space::new().width(Length::Fill),
            crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(button("Close queue").on_press(close.clone()),close,1.0,"remote-queue-close")
        ]
        .spacing(12),
        scrollable(entries).height(Length::Fill)
    ]
    .spacing(16);
    if queue.offset > 0
        || queue.offset + (queue.entries.len() as u32)
            < queue.facts.total_entries
    {
        let page_action = |label,
                           message: Option<DomainMessage>,
                           id|
         -> Element<'static, DomainMessage> {
            let button = button(label).on_press_maybe(message.clone());
            match message {
                Some(message)=>crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(button,message,1.0,id),
                None=>button.into(),
            }
        };
        content = content.push(row![
            page_action(
                "Earlier",
                (queue.offset > 0)
                    .then(|| page(queue.offset.saturating_sub(256))),
                "remote-queue-earlier"
            ),
            Space::new().width(Length::Fill),
            page_action(
                "Later",
                (queue.offset + (queue.entries.len() as u32)
                    < queue.facts.total_entries)
                    .then(|| page(queue.offset + 256)),
                "remote-queue-later"
            )
        ]);
    }
    container(content)
        .padding(20)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
