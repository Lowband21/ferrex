//! Presentation checks exercise command admission and authoritative identities.
use super::{board, follow, watch};
use crate::domains::ui::channels::authoring::personal::{
    self, Message, PersonalState, PlaybackIntent, WritePayload, model::*,
};
use ferrex_model::{
    EpisodeID, MediaID, SeriesID,
    channels::{CanonicalProvider, CanonicalSeriesKey},
};
use uuid::Uuid;

fn state() -> PersonalState {
    let mut state = PersonalState::default();
    state.authority = Some(Authority {
        epoch: Uuid::new_v4(),
        account_id: Uuid::new_v4(),
        server: "http://fixture.invalid".into(),
        api_identity: 1,
    });
    state.capability_checked = true;
    state.limits = Some(Limits {
        max_sources: 12,
        max_turn_items: 6,
        max_forecast_items: 18,
        processing: vec![Processing::AfterTurn],
        source_orders: vec![SourceOrder::Ordered],
        turn_kinds: vec![TurnKind::EpisodeCount],
        caught_up: vec![CaughtUp::Wait],
        refresh_seconds: 60,
        manual_watch: false,
        undo: false,
        follow: false,
    });
    state
}

/// Explicit multi-item committed turn. Titles/numbers mirror real projection
/// roles; this synthetic input does not assert a playable catalogue or watches.
fn board() -> Board {
    Board {
        channel_id: Uuid::new_v4(),
        definition_revision: 2,
        session_revision: 9,
        title: "Evening series".into(),
        sources: vec![],
        source_order: SourceOrder::Ordered,
        turn_size: TurnSize::EpisodeCount(3),
        status: PlaybackStatus::Paused,
        has_started: true,
        current: Some(TurnView {
            key: "committed-turn".into(),
            source_id: Uuid::new_v4(),
            source_title: "My series".into(),
            progress: Progress::Independent,
            items: [
                "Welcome to the Playground",
                "Some Mysteries Are Better Left Unsolved",
                "The Base Violence Necessary for Change",
            ]
            .into_iter()
            .enumerate()
            .map(|(index, title)| ItemView {
                media_id: MediaID::Episode(EpisodeID(Uuid::new_v4())),
                title: title.into(),
                subtitle: Some(format!("Arcane · S01 E{:02}", index + 1)),
                duration_ms: None,
                position_ms: if index == 1 { 75_000 } else { 0 },
                occurrence_id: Some(Uuid::new_v4()),
            })
            .collect(),
            partial: false,
        }),
        item_index: 1,
        future: ForecastView::default(),
    }
}

#[test]
fn current_turn_remains_resumable_after_final_source_removal_and_future_failure()
 {
    let mut state = state();
    let board = board();
    state.forecast_error = Some("Unavailable".into());
    assert!(board.sources.is_empty());
    let (label, action) = board::primary(&state, &board);
    assert_eq!(label, "Resume");
    assert!(
        matches!(action, Some(Message::Resume(id)) if id == board.channel_id)
    );
}

#[test]
fn pending_skip_blocks_repeat_play_and_captures_one_existing_next_turn_intent()
{
    let mut state = state();
    let board = board();
    state.boards.insert(board.channel_id, board.clone());
    let action = board::next_turn(&state, &board).expect("committed turn");
    let effects = personal::update(&mut state, action);
    assert!(
        matches!(effects.as_slice(), [personal::Effect::Playback { intent: PlaybackIntent::NextTurn(id), .. }] if *id == board.channel_id)
    );
    assert!(board::primary(&state, &board).1.is_none());
    assert!(board::next_turn(&state, &board).is_none());
    assert!(
        personal::update(&mut state, Message::NextTurn(board.channel_id))
            .is_empty()
    );
    assert_eq!(
        state.boards[&board.channel_id]
            .current
            .as_ref()
            .unwrap()
            .items[1]
            .position_ms,
        75_000
    );
}

#[test]
fn capability_loss_cannot_turn_personal_play_into_ordinary_play() {
    let mut state = state();
    state.limits = None;
    let board = board();
    assert!(board::primary(&state, &board).1.is_none());
    assert!(
        personal::update(&mut state, Message::Resume(board.channel_id))
            .is_empty()
    );
}

#[test]
fn manual_watch_and_undo_require_current_status_capabilities_and_receipt() {
    let mut state = state();
    let id = MediaID::Episode(EpisodeID(Uuid::new_v4()));
    state.global.observe(GlobalItem {
        media_id: id,
        canonical_key: "episode:fixture".into(),
        watched: false,
        completion_count: 3,
        revision: 4,
    });
    assert!(watch::actions(&state, id).is_empty());
    state.limits.as_mut().unwrap().manual_watch = true;
    assert_eq!(watch::actions(&state, id).len(), 2);
    let alias = MediaID::Episode(EpisodeID(Uuid::new_v4()));
    assert!(watch::actions(&state, alias).is_empty());
    state.global.observe(GlobalItem {
        media_id: alias,
        canonical_key: "episode:fixture".into(),
        watched: false,
        completion_count: 3,
        revision: 4,
    });
    let receipt = Uuid::new_v4();
    state.manual_receipts.insert(id, receipt);
    assert_eq!(state.manual_receipt(alias), Some((id, receipt)));
    assert_eq!(watch::actions(&state, alias).len(), 2);
    state.limits.as_mut().unwrap().undo = true;
    assert!(
        matches!(watch::actions(&state, alias).last(), Some((_, Message::Undo(media))) if *media == alias)
    );
    state.limits.as_mut().unwrap().manual_watch = false;
    assert!(watch::actions(&state, id).is_empty());
    assert!(watch::actions(&state, alias).is_empty());
    state.limits.as_mut().unwrap().manual_watch = true;
    let attempt = WriteAttempt::new(
        state.authority.clone().unwrap(),
        Uuid::new_v4(),
        WritePayload::Manual {
            media_id: id,
            canonical_key: "episode:fixture".into(),
            expected_revision: 4,
            action: personal::ManualAction::Watched,
        },
    );
    state.writes.insert(attempt.command_id, attempt);
    assert!(watch::actions(&state, id).is_empty());
    assert!(watch::actions(&state, alias).is_empty());
}

#[test]
fn following_uses_canonical_alias_and_open_never_plays() {
    let mut state = state();
    let series = SeriesID(Uuid::new_v4());
    let alias = SeriesID(Uuid::new_v4());
    let key = CanonicalSeriesKey {
        provider: CanonicalProvider::Tmdb,
        series_id: 94605,
    };
    let channel = Uuid::new_v4();
    state.limits.as_mut().unwrap().follow = true;
    state.follow_context = Some(FollowContext {
        series_id: series,
        canonical_series_key: Some(key),
    });
    state.following.bind_alias(series, key);
    state.following.confirmed(
        alias,
        FollowMembership {
            canonical_series_key: key,
            channel_id: channel,
            source_id: Uuid::new_v4(),
        },
    );
    assert!(
        matches!(follow::available_action(&state, series), Some(Message::OpenFollowing(id)) if id == series)
    );
    let effects = personal::update(&mut state, Message::OpenFollowing(series));
    assert!(
        matches!(effects.as_slice(), [personal::Effect::OpenPersonal(id)] if *id == channel)
    );
    assert!(state.playback_pending.is_none());
    personal::update(&mut state, Message::FollowContext(None));
    assert!(follow::available_action(&state, series).is_none());
}
