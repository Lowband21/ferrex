use ferrex_presentation::{play_intent::MediaKey, queue::*};
use uuid::Uuid;

fn item(key: &str) -> QueueItem {
    QueueItem {
        key: key.into(),
        media_id: Some(MediaKey(Uuid::from_u128(1))),
        title: "The same episode".into(),
        subtitle: "S01 E03".into(),
        poster: None,
        duration_ms: Some(1_000),
        position_ms: 200,
        played: false,
        needs_attention: false,
        available: true,
    }
}
fn facts(source: QueueSource) -> QueueFacts {
    QueueFacts {
        source,
        title: "Series".into(),
        current_key: Some("now".into()),
        total_entries: 300,
        previous: Some(item("before")),
        next: Some(item("after")),
        channel_can_next: true,
        up_next: None,
        channel_next_turn: false,
    }
}

#[test]
fn repeated_media_keeps_occurrence_cursor_and_channel_rows_cannot_jump() {
    let rows = [item("before"), item("now"), item("after")];
    let queue = queue_window(facts(QueueSource::Channel), 0, &rows);
    assert_eq!(queue.entries.iter().filter(|row| row.is_current).count(), 1);
    assert_eq!(queue.entries[1].status, QueueEntryStatus::Current);
    assert!(queue.entries.iter().all(|row| row.locked));
    assert!(!queue.can_previous && !queue.can_jump);
    assert!(queue.can_next);
}

#[test]
fn window_boundary_keeps_real_neighbors_and_does_not_invent_played_progress() {
    let rows = (0..300).map(|n| item(&n.to_string())).collect::<Vec<_>>();
    let queue = queue_window(facts(QueueSource::Series), 256, &rows[256..]);
    assert_eq!(queue.entries.len(), 44);
    assert_eq!(queue.offset, 256);
    assert!(queue.can_previous && queue.can_next && queue.can_jump);
    assert_eq!(queue.entries[0].status, QueueEntryStatus::Upcoming);
    assert!(queue.next_label.contains("S01 E03"));
    assert_eq!(
        queue_window(facts(QueueSource::Series), 0, &rows)
            .entries
            .len(),
        256
    );
}

#[test]
fn end_of_series_and_missing_targets_disable_transport() {
    let mut source = facts(QueueSource::Series);
    source.next = None;
    source.previous.as_mut().unwrap().available = false;
    let queue = queue_window(source, 0, &[item("now")]);
    assert!(!queue.can_previous && !queue.can_next);
    assert_eq!(queue.up_next_label, "End of series");
    let queue = queue_window(facts(QueueSource::OneOff), 0, &[item("now")]);
    assert!(!queue.can_previous && !queue.can_next && !queue.can_jump);
}

#[test]
fn error_status_retains_current_identity_and_progress_is_bounded() {
    let mut row = item("now");
    row.needs_attention = true;
    row.position_ms = u64::MAX;
    let queue = queue_window(facts(QueueSource::Channel), 0, &[row]);
    assert!(queue.entries[0].is_current);
    assert_eq!(queue.entries[0].status, QueueEntryStatus::NeedsAttention);
    assert_eq!(queue.entries[0].item.position_ms, 1_000);
    assert_eq!(queue.entries[0].progress_bp, Some(10_000));
}

#[test]
fn follower_can_inspect_but_only_current_leader_can_advance() {
    let source = facts(QueueSource::Series);
    let rows = [item("before"), item("now"), item("after")];
    let queue = queue_for_role(queue_window(source.clone(), 0, &rows), true);
    assert!(!queue.can_previous && !queue.can_next && !queue.can_jump);
    assert!(queue.entries.iter().all(|entry| entry.locked));
    assert!(queue.entries[1].is_current);
    let promoted = queue_for_role(queue_window(source, 0, &rows), false);
    assert!(promoted.can_previous && promoted.can_next && promoted.can_jump);
    assert!(!promoted.entries[0].locked);
}

#[test]
fn initial_window_contains_current_at_every_page_boundary_with_true_neighbors()
{
    let items = (0..800).map(|n| item(&n.to_string())).collect::<Vec<_>>();
    for cursor in [0usize, 255, 256, 257, 511, 512, 513, 799] {
        let mut source = facts(QueueSource::Series);
        source.total_entries = items.len() as u32;
        source.current_key = Some(items[cursor].key.clone());
        source.previous = cursor.checked_sub(1).map(|i| items[i].clone());
        source.next = items.get(cursor + 1).cloned();
        let offset = queue_window_offset(cursor as u32);
        let queue = queue_window(source, offset, &items[offset as usize..]);
        assert!(
            queue.entries.iter().any(|row| row.is_current),
            "cursor {cursor}"
        );
        assert_eq!(queue.can_previous, cursor > 0);
        assert_eq!(queue.can_next, cursor + 1 < items.len());
    }
}

#[test]
fn personal_next_skips_turn_while_natural_up_next_stays_within_turn() {
    let mut source = facts(QueueSource::Channel);
    let mut a2 = item("a2");
    a2.title = "A2".into();
    let mut b1 = item("b1");
    b1.title = "B1".into();
    source.channel_next_turn = true;
    source.up_next = Some(a2.clone());
    source.next = Some(b1.clone());
    let queue = queue_window(source.clone(), 0, &[item("now"), a2, b1.clone()]);
    assert!(queue.up_next_label.ends_with("A2"));
    assert!(queue.next_label.starts_with("Next turn:"));
    assert!(queue.next_label.ends_with("B1"));
    source.current_key = Some("a2".into());
    source.up_next = Some(b1.clone());
    let queue = queue_window(source, 0, &[item("a2"), b1]);
    assert!(
        queue.up_next_label.ends_with("B1") && queue.next_label.ends_with("B1")
    );
    assert!(!queue.can_jump && queue.can_next);
}
