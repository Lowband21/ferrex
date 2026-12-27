//! Queue projection and reusable panel for D's followed-session Now Playing.

use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::remote_playback::{self, QueueTarget},
        theme,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle, couch_button,
        },
        widgets::keyboard_action::keyboard_action_with_id,
    },
    state::State,
};
use ferrex_core::player_prelude::{EpisodeID, MediaID, MediaIDLike, MovieID};
use ferrex_model::Media;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, dialog, dialog::Dialog, entry, label,
    notice::working, prose, space,
};
use ferrex_presentation::{
    play_intent::MediaKey,
    queue::{
        Queue, QueueEntry, QueueFacts, QueueItem, QueueSource, queue_window,
    },
};
use ferrex_remote_core::wire::{ChannelKind, Item, Session};
use iced::{
    Alignment, Element, Length,
    widget::{
        Space, button, column, container, progress_bar, row, scrollable, text,
    },
};

// A remote can page through read-only rows without focusing a disabled
// button or relying on a mouse wheel. Leave room for the header and controls.
fn lineup_page_size(state: &State) -> u32 {
    (((state.window_size.height - 144.0) / 94.0) as u32).clamp(2, 12)
}

/// Ordinary order comes from the push. Only a matching owner read can
/// identify the active occurrence in a channel.
pub(crate) fn projection(
    state: &State,
    session: &Session,
    position_us: u64,
    offset: Option<u32>,
) -> Queue {
    if let Some(channel) = &session.channel
        && let Some(target) = QueueTarget::for_session(session)
        && let Some(document) =
            remote_playback::retained_queue_session(state, target)
    {
        use ferrex_core::api::types::channels::ChannelSessionDocument;
        let current = match (channel.kind, &document) {
            (ChannelKind::Finite, ChannelSessionDocument::Finite(value)) => {
                value
                    .lineup
                    .entries
                    .get(value.cursor)
                    .filter(|entry| entry.media_id.to_uuid() == session.item.id)
                    .map(|entry| entry.occurrence_id.to_string())
            }
            (
                ChannelKind::Personal,
                ChannelSessionDocument::Personal(value),
            ) => value
                .current_turn
                .as_ref()
                .and_then(|turn| turn.items.get(usize::from(value.item_index)))
                .filter(|entry| entry.media_id.to_uuid() == session.item.id)
                .map(|entry| entry.occurrence_id.to_string()),
            _ => None,
        };
        if let Some(current) = current
            && let Some((facts, mut items)) =
                super::queue::channel_document_queue(
                    state,
                    document,
                    channel.title.as_str().into(),
                    Some(current.clone()),
                    true,
                )
            && let Some(cursor) =
                items.iter().position(|item| item.key == current)
        {
            let item = &mut items[cursor];
            if item.media_id.is_some() {
                item.position_ms = position_us / 1000;
                item.duration_ms = session
                    .duration_us
                    .map(|value| value / 1000)
                    .or(item.duration_ms);
            }
            let page = lineup_page_size(state);
            let position = offset
                .filter(|value| *value < facts.total_entries)
                .unwrap_or(cursor as u32);
            let start = position / page * page;
            let end = start.saturating_add(page).min(facts.total_entries);
            return queue_window(
                facts,
                start,
                &items[start as usize..end as usize],
            );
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
    let facts = QueueFacts {
        source: if session.queue.is_empty() {
            QueueSource::OneOff
        } else {
            QueueSource::Series
        },
        title: "Now Playing".into(),
        current_key: items.first().map(|item| item.key.clone()),
        total_entries: items.len() as u32,
        previous: None,
        next: items.get(1).cloned(),
        channel_can_next: false,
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

/// Whether the lineup of the followed channel is still on its way.
fn is_reading(state: &State) -> bool {
    crate::remote::controller::followed_session(state)
        .and_then(|session| session.channel.as_ref())
        .is_some_and(|channel| {
            let reads = &state.domains.ui.state.channels.queue_reads;
            reads.contains(&channel.channel_id)
        })
}

/// The queue on the desktop.
pub(crate) fn desktop(
    state: &State,
    queue: &Queue,
    close: DomainMessage,
    refresh: DomainMessage,
    page: impl Fn(u32) -> DomainMessage,
    jump: impl Fn(String) -> DomainMessage,
) -> Dialog<'static, DomainMessage> {
    let kit = state.domains.ui.state.size_provider.kit();
    let channel = queue.facts.source == QueueSource::Channel;
    let word = if channel {
        "Close lineup"
    } else {
        "Close queue"
    };
    let mut panel = dialog(&kit, queue.facts.title.clone(), close.clone())
        .corner(
            action(&kit, word)
                .only_icon(Icon::X)
                .id("remote-queue-close")
                .on_press(close),
        )
        .flush()
        .scrolls("remote-queue-scroll")
        .width(620.0);
    if channel && queue.entries.is_empty() {
        let reading = is_reading(state);
        let words = if reading {
            "Checking the lineup…"
        } else {
            "The current lineup is unavailable."
        };
        let words = row![
            reading.then(|| working(&kit)),
            prose(&kit, words, Type::Body, Ink::Soft).width(Length::Fill)
        ]
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
        let words = container(words).padding(kit.px(space::EDGE));
        panel = panel.push(words);
        if !reading {
            let again = action(&kit, "Refresh").icon(Icon::RefreshCw);
            let again = again.id("remote-queue-refresh").on_press(refresh);
            panel = panel.action(again);
        }
        return panel;
    }
    for (index, item) in queue.entries.iter().enumerate() {
        let ordinal = queue.offset + index as u32 + 1;
        let jump = (!item.locked).then(|| jump(item.item.key.clone()));
        let row = desktop_row(&kit, queue, item, ordinal, jump);
        panel = panel.push(if index == 0 { row.first() } else { row });
    }
    let shown = queue.entries.len() as u32;
    let total = queue.facts.total_entries;
    let (earlier, later) = (queue.offset > 0, queue.offset + shown < total);
    if !earlier && !later {
        return panel;
    }
    let size = if channel {
        lineup_page_size(state)
    } else {
        256
    };
    let turn = |word, id, to: Option<u32>| {
        action(&kit, word).id(id).on_press_maybe(to.map(&page))
    };
    let before = earlier.then(|| queue.offset.saturating_sub(size));
    let after = later.then(|| queue.offset + size);
    panel
        .note(format!(
            "{}–{} of {total}",
            queue.offset + 1,
            queue.offset + shown
        ))
        .action(turn("Earlier", "remote-queue-earlier", before))
        .action(turn("Later", "remote-queue-later", after))
}

fn desktop_row(
    kit: &Kit,
    queue: &Queue,
    item: &QueueEntry,
    ordinal: u32,
    jump: Option<DomainMessage>,
) -> ferrex_player_kit::row::Entry<'static, DomainMessage> {
    let caption = ferrex_player_playback::controls::lineup_caption(
        item,
        queue.facts.channel_next_turn,
    );
    let ink = if item.is_current { Ink::Live } else { Ink::Dim };
    let ordinal = label(kit, ordinal.to_string())
        .size(Type::Small)
        .ink(Ink::Dim)
        .mono()
        .width(kit.px(30.0));
    let far = item.progress_bp.filter(|_| item.is_current);
    let row = entry(kit, item.item.title.clone())
        .lead(ordinal)
        .detail(caption, ink)
        .selected(item.is_current)
        .progress(far.map(|far| far as f32 / 10_000.0))
        .id(format!("remote-queue-item:{}", item.item.key));
    match jump {
        Some(jump) => row.on_press(jump),
        None => row,
    }
}

/// The queue on the television. D owns open/page/jump messages and the
/// explicit followed leader target.
pub(crate) fn panel(
    state: &State,
    queue: &Queue,
    close: DomainMessage,
    refresh: DomainMessage,
    page: impl Fn(u32) -> DomainMessage,
    jump: impl Fn(String) -> DomainMessage,
) -> Element<'static, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let command = |words: &'static str,
                   message: Option<DomainMessage>,
                   id: &'static str|
     -> Element<'static, DomainMessage> {
        let button = couch_button(sizes, words, message.clone(), false);
        match message {
            Some(message) => {
                keyboard_action_with_id(button, message, scale, id)
            }
            None => button.into(),
        }
    };
    let channel = queue.facts.source == QueueSource::Channel;
    let page_size = if channel {
        lineup_page_size(state)
    } else {
        256
    };
    let mut entries = column![].spacing(6.0 * scale);
    if channel && queue.entries.is_empty() {
        let reading = is_reading(state);
        let words = if reading {
            "Checking the lineup…"
        } else {
            "The current lineup is unavailable."
        };
        entries = entries.push(text(words).size(sizes.scale_font(18.0)));
        if !reading {
            entries = entries.push(command(
                "Refresh",
                Some(refresh),
                "remote-queue-refresh",
            ));
        }
    }
    for (index, entry) in queue.entries.iter().enumerate() {
        if channel {
            entries =
                entries.push(ferrex_player_playback::controls::lineup_entry(
                    entry,
                    queue.offset + index as u32 + 1,
                    queue.facts.channel_next_turn,
                    scale,
                ));
            continue;
        }
        let mut content = column![
            text(entry.item.subtitle.clone()).size(sizes.scale_font(14.0)),
            text(entry.item.title.clone()).size(sizes.scale_font(20.0)),
            text(entry.status_label.clone()).size(sizes.scale_font(14.0))
        ]
        .spacing(4.0 * scale);
        if entry.is_current
            && let Some(progress) = entry.progress_bp
        {
            content = content.push(
                progress_bar(0.0..=10_000.0, progress as f32)
                    .style(theme::Progress::style())
                    .girth(3.0 * scale),
            );
        }
        let message = (!entry.locked).then(|| jump(entry.item.key.clone()));
        let look = ControlState {
            selected: entry.is_current,
            ..Default::default()
        };
        let button = button(content)
            .on_press_maybe(message.clone())
            .width(Length::Fill)
            .padding(12.0 * scale)
            .style(
                ControlStyle::couch(sizes).button(ControlRole::Secondary, look),
            );
        let id = format!("remote-queue-item:{}", entry.item.key);
        entries = entries.push(match message {
            Some(message) => {
                keyboard_action_with_id(button, message, scale, id)
            }
            None => button.into(),
        });
    }
    let title = text(queue.facts.title.clone()).size(sizes.scale_font(24.0));
    let shut = if channel {
        "Close lineup"
    } else {
        "Close queue"
    };
    let mut content = column![
        row![
            title.width(Length::Fill),
            command(shut, Some(close), "remote-queue-close")
        ]
        .spacing(12.0 * scale),
        scrollable(entries)
            .style(theme::Scrollable::style())
            .height(Length::Fill)
    ]
    .spacing(16.0 * scale);
    if queue.offset > 0
        || queue.offset + (queue.entries.len() as u32)
            < queue.facts.total_entries
    {
        content = content.push(row![
            command(
                "Earlier",
                (queue.offset > 0)
                    .then(|| page(queue.offset.saturating_sub(page_size))),
                "remote-queue-earlier"
            ),
            Space::new().width(Length::Fill),
            channel.then(|| text(format!(
                "{}–{} of {}",
                queue.offset + 1,
                queue.offset + queue.entries.len() as u32,
                queue.facts.total_entries
            ))
            .size(sizes.scale_font(16.0))),
            Space::new().width(Length::Fill),
            command(
                "Later",
                (queue.offset + (queue.entries.len() as u32)
                    < queue.facts.total_entries)
                    .then(|| page(queue.offset + page_size)),
                "remote-queue-later"
            )
        ]);
    }
    container(content)
        .padding(20.0 * scale)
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
    async fn a_followed_lineup_reveals_only_the_owner_cursor_and_hides_a_failed_refresh()
     {
        use crate::domains::ui::channels::desktop_rework_tests as fixtures;
        use ferrex_player_api::channels::{
            PersonalChannelError, PersonalDelivery,
        };
        use ferrex_remote_core::wire::{ChannelSession, Text};

        let mut state = State::default();
        state.window_size = iced::Size::new(640.0, 360.0);
        let channel = Uuid::new_v4();
        let mut ticket = fixtures::ticket(channel, 1);
        let media = Uuid::new_v4();
        ticket.media_id = MediaID::Episode(EpisodeID(media));
        let mut run = fixtures::session(ticket, 1);
        let current = run.lineup.entries[0].clone();
        run.lineup.entries = (0..300)
            .map(|index| {
                let mut item = current.clone();
                item.occurrence_id = Uuid::from_u128(index + 1);
                item.title = format!("Visit {}", index + 1);
                item
            })
            .collect();
        run.cursor = 255;
        run.ticket.as_mut().unwrap().occurrence_id =
            run.lineup.entries[255].occurrence_id;
        state.domains.ui.state.channels.mode.sessions.push(run);
        let mut leader = session(media, &[]);
        leader.channel = Some(ChannelSession {
            channel_id: channel,
            kind: ChannelKind::Finite,
            title: Text::new("Reruns").unwrap(),
        });
        let target = QueueTarget::for_session(&leader).unwrap();
        assert!(projection(&state, &leader, 0, None).entries.is_empty());
        state.domains.ui.state.channels.queue_ready = Some(target);
        let open = projection(&state, &leader, 12_345_678, Some(1024));
        assert!(open.can_next && !open.can_jump && !open.can_previous);
        assert_eq!(open.offset, 254);
        assert_eq!(open.entries[1].item.title, "Visit 256");
        assert_eq!(open.entries[1].item.position_ms, 12_345);
        assert!(
            open.entries[1].is_current && open.entries.iter().all(|e| e.locked)
        );
        let remote = DomainMessage::Remote;
        let close = remote(crate::remote::Message::CloseQueue);
        let again = remote(crate::remote::Message::OpenQueue);
        let page = |n| remote(crate::remote::Message::QueuePage(n));
        let none = |_: String| -> DomainMessage { unreachable!() };
        for shown in [
            panel(&state, &open, close.clone(), again.clone(), page, none),
            desktop(&state, &open, close, again, page, none).into(),
        ] {
            let mut sim = iced_test::Simulator::new(shown);
            assert!(sim.find("Visit 256").is_ok());
            assert!(sim.find("255–256 of 300").is_ok());
            assert!(sim.find("Close lineup").is_ok());
        }
        assert_eq!(
            projection(&state, &leader, 0, Some(256)).entries[0]
                .item
                .title,
            "Visit 257"
        );

        let mut crossed = leader.clone();
        crossed.item.id = Uuid::new_v4();
        for wrong_kind in [false, true] {
            if wrong_kind {
                crossed.item.id = media;
                crossed.channel.as_mut().unwrap().kind = ChannelKind::Personal;
            }
            state.domains.ui.state.channels.queue_ready =
                QueueTarget::for_session(&crossed);
            let hidden = projection(&state, &crossed, 0, None);
            assert!(hidden.entries.is_empty() && !hidden.can_next);
        }
        state.domains.ui.state.channels.queue_ready = Some(target);
        drop(remote_playback::update(
            &mut state,
            remote_playback::Message::QueueContext {
                target,
                response: Err(PersonalChannelError::protocol(
                    PersonalDelivery::NotDispatched,
                )),
            },
        ));
        assert!(projection(&state, &leader, 0, None).entries.is_empty());
        assert_eq!(
            state.domains.ui.state.channels.mode.sessions[0].cursor,
            255
        );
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
            ferrex_player_repository::media_repo::MediaRepo::new(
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
