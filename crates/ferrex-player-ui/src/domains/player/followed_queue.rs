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
            if let Some(item) = items.iter_mut().find(|item| item.media_id.is_some() && Some(&item.key) == current.as_ref()) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::player_prelude::MediaIDLike;
    use uuid::Uuid;
    fn session(item: Uuid, queue: &[Uuid]) -> Session {
        serde_json::from_value(serde_json::json!({
            "id":Uuid::from_u128(900),"owner_rev":1,
            "item":{"id":item,"kind":"Video"},"rendering":"Playing",
            "timeline":{"clock_id":Uuid::from_u128(901),"anchor_us":0,"position_us":0,"rate_ppm":0},
            "queue":queue.iter().map(|id|serde_json::json!({"id":id,"kind":"Video"})).collect::<Vec<_>>()
        })).unwrap()
    }
    #[tokio::test]
    async fn known_movie_and_missing_metadata_are_locked_one_offs_but_real_order_stays_playable()
     {
        let (mut state, _, _, episodes) = crate::domains::ui::views::tenfoot::detail::tests::series_detail_state(1, 2, 0, false).await;
        let mut libraries = state.api_service.fetch_libraries().await.unwrap();
        let movie = ferrex_player_api::testing::media_fixtures::movie_reference(
            libraries[0].id,
            ferrex_core::player_prelude::MovieBatchId::new(1).unwrap(),
            1,
        );
        libraries[0].media = Some(vec![Media::Movie(Box::new(movie.clone()))]);
        let series_repo = state.media_repo.write().replace(
            crate::infra::repository::media_repo::MediaRepo::new(
                rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
            )
            .unwrap(),
        );
        for id in [movie.id.to_uuid(), Uuid::from_u128(999_999)] {
            let queue = projection(&state, &session(id, &[]), 0, Some(0));
            assert_eq!(queue.facts.source, QueueSource::OneOff);
            assert!(!queue.can_previous && !queue.can_next && !queue.can_jump);
            assert!(queue.entries[0].locked);
            assert_eq!(
                queue.entries[0].item.title,
                if id == movie.id.to_uuid() {
                    movie.title.to_string()
                } else {
                    "Title unavailable".into()
                }
            );
        }
        *state.media_repo.write() = series_repo;
        let queue = projection(
            &state,
            &session(episodes[0].to_uuid(), &[episodes[1].to_uuid()]),
            0,
            Some(0),
        );
        assert_eq!(queue.facts.source, QueueSource::Series);
        assert!(queue.can_next && queue.can_jump);
        assert_eq!(
            queue.facts.next.unwrap().media_id,
            Some(MediaKey(episodes[1].to_uuid()))
        );
    }
    #[tokio::test]
    async fn personal_host_projection_separates_natural_next_from_skip_turn_target()
     {
        let state = State::default();
        let id = |n| Uuid::from_u128(n);
        let item = |n, title: &str| {
            serde_json::json!({
                "occurrence_id":id(n),"viewing_id":id(n+10),"media_id":MediaID::Episode(EpisodeID(id(n+20))),
                "canonical_media_key":{"kind":"episode","provider":"tmdb","series_id":999,"season_number":1,"episode_number":n},
                "title":title,"duration_ms":1000,"initial_position_ms":0,"progress_policy":"independent"
            })
        };
        for index in 0..2 {
            let round = serde_json::json!({
                "round_id":id(102),"number":1,"source_ids":[id(103)],
                "next_index":1,"visited_source_ids":[id(103)]
            });
            let current_turn = serde_json::json!({
                "turn_id":id(104),"source_id":id(103),"round_id_at_commit":id(102),
                "definition_revision":1,"source_revision":1,"committed_at":0,
                "progress_policy":"independent","turn_length":{"kind":"episode_count","episodes":2},
                "collection_processing":"after_turn","caught_up":"wait","content_hash":"turn",
                "items":[item(1,"A1"),item(2,"A2")]
            });
            let forecast_item = serde_json::json!({
                "media_id":MediaID::Episode(EpisodeID(id(23))),
                "canonical_media_key":{"kind":"episode","provider":"tmdb","series_id":999,"season_number":1,"episode_number":3},
                "title":"B1","duration_ms":1000,"resume_position_ms":0
            });
            let forecast_turn = serde_json::json!({
                "preview_turn_key":"next-turn","source_id":id(103),
                "progress_policy":"independent","partial":false,"items":[forecast_item]
            });
            let future = serde_json::json!({
                "forecast_revision":"next","definition_revision":1,"scheduler_revision":1,
                "watch_revision":1,"policy_revision":1,"corpus_revision":1,"evaluated_at":0,
                "refresh_after_ms":30000,"stale":false,"notices":[],"has_more":true,"turns":[forecast_turn]
            });
            let session = serde_json::json!({
                "id":id(100),"channel_id":id(101),"schema_version":2,"revision":1,
                "definition_revision":1,"scheduler_revision":1,"status":"playing","round":round,
                "current_turn":current_turn,"item_index":index,"position_ms":0,"duration_ms":1000,
                "ticket":null,"source_states":[],"future":future
            });
            let document: ferrex_core::api::types::channels::ChannelSessionDocument =
                serde_json::from_value(serde_json::json!({"kind":"personal","session":session})).unwrap();
            let (facts, items) = super::super::queue::channel_document_queue(
                &state,
                document.clone(),
                "Channel".into(),
                Some(id(index + 1).to_string()),
                true,
            )
            .unwrap();
            let queue = queue_window(facts, 0, &items);
            assert!(
                queue.next_label.starts_with("Next turn:")
                    && queue.next_label.ends_with("B1")
            );
            assert!(queue.up_next_label.ends_with(if index == 0 {
                "A2"
            } else {
                "B1"
            }));
            assert!(queue.can_next && !queue.can_jump);

            // A refresh can revoke a committed item and invalidate an older forecast.
            // A host must still show the retained place without resolving that item's identity.
            use ferrex_core::api::types::channels::{
                ChannelItemNotice, ChannelSessionDocument,
            };
            let ChannelSessionDocument::Personal(mut session) = document else {
                unreachable!()
            };
            session.future.stale = true;
            let hidden = &mut session.current_turn.as_mut().unwrap().items[1];
            hidden.notice = Some(ChannelItemNotice {
                code: "unavailable".into(),
                message: "Permission changed".into(),
            });
            let (facts, items) = super::super::queue::channel_document_queue(
                &state,
                ChannelSessionDocument::Personal(session),
                "Channel".into(),
                Some(id(index + 1).to_string()),
                true,
            )
            .unwrap();
            assert_eq!(items.len(), 2);
            assert!(facts.next.is_none());
            let withheld = &items[1];
            assert!(withheld.media_id.is_none() && withheld.poster.is_none());
            assert!(
                withheld.subtitle.is_empty() && withheld.duration_ms.is_none()
            );
            assert!(withheld.needs_attention && !withheld.available);
            assert_eq!(withheld.title, "Unavailable programme");
            let queue = queue_window(facts, 0, &items);
            assert!(
                !queue.up_next_label.contains("A2")
                    && !queue.up_next_label.contains("B1")
            );
        }
    }
}
