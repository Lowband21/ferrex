use super::*;
use ferrex_model::MovieID;
fn media(n: u128) -> MediaID {
    MediaID::Movie(MovieID(Uuid::from_u128(n)))
}
fn fixture() -> Session {
    Session::new(
        CollectionId(Uuid::from_u128(100)),
        "Fixture".into(),
        (1..=12)
            .map(|n| Work {
                id: media(n),
                study_ref: format!("movie-{n:02}"),
                title: format!("Work{n}"),
                overview: String::new(),
                year: 2000,
                genres: vec![],
                runtime_minutes: None,
            })
            .collect(),
        vec![media(1)],
        vec![
            RouteReply {
                operation: OperationKind::Initial,
                source: None,
                facet: None,
                results: vec![media(2), media(3), media(4)],
            },
            RouteReply {
                operation: OperationKind::Append,
                source: None,
                facet: None,
                results: vec![media(8), media(9)],
            },
        ],
        vec![],
        String::new(),
    )
}
fn initial(s: &mut Session) {
    let (t, r) = s.begin(Operation::Initial).unwrap();
    s.receive(t, r);
}
fn draft(s: &mut Session, id: Uuid, facet: &str) {
    s.draft = Some(Feedback {
        occurrence: Some(id),
        facet: facet.into(),
        direction: Direction::Less,
        scope: Scope::ThisSuggestion(id),
    });
}
#[test]
fn local_undo_preserves_intervening_save_future_policy_and_seen() {
    let mut s = fixture();
    initial(&mut s);
    let id = s.pool[1].id;
    draft(&mut s, id, "animation");
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.receive(t, Ok(vec![media(5)]));
    s.observe_membership(media(2), s.destination, Presence::Present);
    s.feedback.push(Feedback {
        occurrence: None,
        facet: "unexpected".into(),
        direction: Direction::More,
        scope: Scope::NextSuggestions,
    });
    s.future_facet = Some("unexpected".into());
    let seen = s.seen.clone();
    let generation = s.generation;
    assert!(s.undo());
    assert_eq!(s.occurrence(id).unwrap().media, media(3));
    assert!(s.is_member(media(2)));
    assert_eq!(s.seen, seen);
    assert!(s.generation > generation);
    assert_eq!(s.feedback.len(), 1);
    assert_eq!(s.feedback[0].facet, "unexpected");
    assert_eq!(s.future_facet.as_deref(), Some("unexpected"));
}
#[test]
fn remaining_compare_preserves_saved_skipped_and_unchanged_slot() {
    let mut s = fixture();
    initial(&mut s);
    s.observe_membership(media(2), s.destination, Presence::Present);
    let skipped = s.pool[1].id;
    s.decide(skipped, Decision::Skipped);
    let unchanged = s.pool[2].clone();
    let (t, _) = s.begin(Operation::ReviseRemaining).unwrap();
    assert_eq!(t.affected, vec![(unchanged.id, unchanged.revision)]);
    s.receive(t, Ok(vec![media(6)]));
    assert_eq!(s.pool[2], unchanged);
    s.observe_membership(media(4), s.destination, Presence::Present);
    s.apply_remaining();
    assert_eq!(s.status, Status::Failed);
    assert_eq!(s.pool[2], unchanged);
    assert!(s.pending.is_none());
    assert!(s.is_member(media(4)));
}
#[test]
fn stale_cancel_account_and_current_invalid_reply_never_leave_spinner() {
    let mut s = fixture();
    initial(&mut s);
    let id = s.pool[0].id;
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.invalidate();
    let pool = s.pool.clone();
    s.receive(t, Ok(vec![media(5)]));
    assert_eq!(s.pool, pool);
    assert!(s.pending.is_none());
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.account = "another-api".into();
    s.receive(t, Ok(vec![media(5)]));
    assert_eq!(s.status, Status::Failed);
    assert!(s.pending.is_none());
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.observe_membership(media(2), s.destination, Presence::Present);
    s.receive(t, Ok(vec![media(5)]));
    assert_eq!(s.status, Status::Failed);
    assert!(s.pending.is_none());
}
#[test]
fn finite_append_exhaustion_is_truthful_and_seen_is_not_a_ban() {
    let mut s = fixture();
    initial(&mut s);
    let (t, r) = s.begin(Operation::Append).unwrap();
    s.receive(t, r);
    let pool = s.pool.clone();
    let (t, r) = s.begin(Operation::Append).unwrap();
    assert_eq!(r, Ok(vec![]));
    s.receive(t, r);
    assert_eq!(s.status, Status::NoAlternative);
    assert_eq!(s.pool, pool);
    let id = s.pool[0].id;
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.receive(t, Ok(vec![media(7)]));
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.receive(t, Ok(vec![media(2)]));
    assert_eq!(s.occurrence(id).unwrap().media, media(2));
}
#[test]
fn malformed_and_empty_replies_preserve_draft_usable_pool() {
    let mut s = fixture();
    initial(&mut s);
    let pool = s.pool.clone();
    let id = s.pool[0].id;
    draft(&mut s, id, "animation");
    let (t, _) = s.begin(Operation::ReplaceOccurrence(id)).unwrap();
    s.receive(t, Ok(vec![]));
    assert_eq!(s.status, Status::NoAlternative);
    assert!(s.draft.is_some());
    let (t, _) = s.begin(Operation::Append).unwrap();
    s.receive(t, Ok(vec![media(5), media(5)]));
    assert_eq!(s.status, Status::Failed);
    assert_eq!(s.pool, pool);
    assert!(s.pending.is_none());
}
#[test]
fn unknown_receipt_never_rewinds_confirmed_membership() {
    let mut s = fixture();
    s.observe_membership(media(1), s.destination, Presence::Unconfirmed);
    assert!(s.is_member(media(1)));
    assert_eq!(s.unresolved, vec![(media(1), s.destination)]);
    s.observe_membership(media(1), s.destination, Presence::Absent);
    assert!(!s.is_member(media(1)));
    assert!(s.unresolved.is_empty());
}

#[test]
fn remaining_apply_changes_only_deltas_and_cancel_keeps_seen_proposal() {
    let mut s = fixture();
    initial(&mut s);
    s.observe_membership(media(2), s.destination, Presence::Present);
    let held = s.pool[2].clone();
    let replaced = s.pool[1].clone();
    let (ticket, _) = s.begin(Operation::ReviseRemaining).unwrap();
    s.receive(ticket, Ok(vec![media(6), held.media]));
    assert_eq!(s.pool[1], replaced);
    assert!(s.seen.contains(&media(6)));
    s.invalidate();
    assert_eq!(s.pool[1], replaced);
    assert!(s.seen.contains(&media(6)));
    let (ticket, _) = s.begin(Operation::ReviseRemaining).unwrap();
    s.receive(ticket, Ok(vec![media(6), held.media]));
    s.apply_remaining();
    assert_eq!(s.pool[2], held);
    assert_eq!(s.undo.as_ref().unwrap().before.len(), 1);
    assert!(s.undo());
    assert_eq!(s.pool[1].media, replaced.media);
    assert_eq!(s.pool[2], held);
    assert!(s.is_member(media(2)));
}
