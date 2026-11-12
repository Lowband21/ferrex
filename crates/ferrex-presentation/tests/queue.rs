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
