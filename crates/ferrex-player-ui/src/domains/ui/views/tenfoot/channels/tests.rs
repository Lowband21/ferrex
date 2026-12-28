//! Presentation checks exercise command admission and authoritative identities.
use super::{board, watch};
use crate::domains::ui::channels::authoring::personal::{
    self, Message, PersonalState, PlaybackIntent, WritePayload, model::*,
};
use ferrex_model::{
    EpisodeID, MediaID, SeriesID,
    channels::{CanonicalProvider, CanonicalSeriesKey},
};
use uuid::Uuid;

pub(crate) fn state() -> PersonalState {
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
pub(crate) fn board() -> Board {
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
        replaying: false,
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
fn programme_details_require_the_same_occurrence_and_leave_playback_alone() {
    let mut state = state();
    let mut board = board();
    let id = board.channel_id;
    state.visible = true;
    state.presentation.route = Route::Board(id);
    let turn = board.current.as_mut().unwrap();
    let position = board.item_index;
    let open = super::board::detail(
        &state,
        &turn.items[position],
        &turn.key,
        position,
    );
    let item = turn.items[position].media_id;
    state.boards.insert(id, board.clone());
    assert!(
        matches!(personal::update(&mut state,open.clone()).as_slice(),[personal::Effect::Details(media)]if *media==item)
    );
    // A second showing of the same media must have its own UI target.
    board.current.as_mut().unwrap().items[position].occurrence_id =
        Some(Uuid::new_v4());
    state.boards.insert(id, board);
    assert!(personal::update(&mut state, open).is_empty());
    assert!(state.playback_pending.is_none() && state.writes.is_empty());
}

#[test]
fn current_turn_remains_resumable_after_final_source_removal_and_future_failure()
 {
    let mut state = state();
    let board = board();
    state.forecast_error = Some("Unavailable".into());
    assert!(board.sources.is_empty());
    let (label, action) = board::primary(&state, &board, true);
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
    let action =
        board::next_turn(&state, &board, true).expect("committed turn");
    let effects = personal::update(&mut state, action);
    assert!(
        matches!(effects.as_slice(), [personal::Effect::Playback { intent: PlaybackIntent::NextTurn(id), .. }] if *id == board.channel_id)
    );
    assert!(board::primary(&state, &board, true).1.is_none());
    assert!(board::next_turn(&state, &board, true).is_none());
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
fn a_cold_guide_reopens_the_saved_programme_without_advancing_another_delivery()
{
    let state = state();
    let mut board = board();
    let id = board.channel_id;
    assert!(board::next_turn(&state, &board, false).is_none());
    board.status = PlaybackStatus::NeedsAttention;
    assert!(
        matches!(board::primary(&state,&board,true).1,Some(Message::RetryCurrent(v)) if v==id)
    );
    assert!(
        matches!(board::primary(&state,&board,false).1,Some(Message::Resume(v)) if v==id)
    );
    board.current = None;
    board.status = PlaybackStatus::Waiting;
    board.sources.push(DraftSource {
        id: Uuid::new_v4(),
        target: SourceTarget::Series(SeriesID(Uuid::new_v4())),
        title: "A series".into(),
        progress: Progress::Ordinary,
        start: None,
        processing: Processing::AfterTurn,
        caught_up: CaughtUp::Wait,
    });
    assert!(board::next_turn(&state, &board, true).is_none());
    let (label, check) = board::primary(&state, &board, false);
    assert_eq!(label, "Check for episodes");
    assert!(matches!(check,Some(Message::Resume(v)) if v==id));
}

#[test]
fn a_refused_resume_only_offers_takeover_on_the_requested_board() {
    use ferrex_player_api::channels::{
        PersonalChannelCode, PersonalChannelError, PersonalDelivery,
    };
    let mut state = state();
    let board = board();
    let channel = board.channel_id;
    let mut other = board.clone();
    other.channel_id = Uuid::new_v4();
    let _ = personal::update(&mut state, Message::Resume(channel));
    let (intent_id, _) = state.playback_pending.expect("resume intent");
    let authority = state.authority.clone().unwrap();
    let error = PersonalChannelError {
        code: PersonalChannelCode::OtherServer(
            "channel_playback_owned_by_another_device".into(),
        ),
        delivery: PersonalDelivery::Rejected,
        status: Some(409),
        message: None,
    };
    let effects = personal::update(
        &mut state,
        Message::PlaybackCompleted {
            authority,
            intent_id,
            result: Err(error),
        },
    );
    assert!(effects.is_empty());
    assert!(board::next_turn(&state, &board, true).is_none());
    assert!(
        matches!(board::primary(&state,&other,true).1,Some(Message::Resume(id)) if id==other.channel_id)
    );
    // Old servers still need explicit transfer. A fresh guide may show
    // that a group has become available since that refusal.
    let action = board::primary(&state, &board, true)
        .1
        .expect("explicit takeover");
    assert!(matches!(action,Message::TakeOver(id) if id==channel));
    use ferrex_core::api::types::{
        channels::ChannelAccess,
        sharing::{ChannelProgress, SharingVisibility},
    };
    for (progress, label) in [
        (ChannelProgress::Shared, "Play together"),
        (ChannelProgress::Individual, "Join playback"),
    ] {
        state.guide.facts.entry(channel).or_default().access =
            Some(ChannelAccess {
                visibility: SharingVisibility::Public,
                is_owner: true,
                channel_progress: Some(progress),
                shared_bookmark: None,
            });
        let (title, primary) = board::primary(&state, &board, true);
        assert_eq!(title, label);
        let join = primary.unwrap();
        assert_eq!(
            personal::action_id(&join),
            personal::focus_id(&FocusKey::Play(channel))
        );
        assert!(
            matches!(join, Message::Play(id) | Message::Resume(id) if id == channel)
        );
        assert!(board::next_turn(&state, &board, true).is_none());
        let separate = personal::playback::separate(&state, &board);
        if progress == ChannelProgress::Individual {
            assert!(
                matches!(separate.unwrap().message, Message::TakeOver(id) if id == channel)
            );
        } else {
            assert!(separate.is_none());
            assert!(state.playback_error_for(channel).is_none());
        }
    }
    state.guide.facts.remove(&channel);
    let effects = personal::update(&mut state, action);
    assert!(
        matches!(effects.as_slice(),[personal::Effect::Playback{intent:PlaybackIntent::TakeOver(id),..}] if *id==channel)
    );
    assert!(board::primary(&state, &board, true).1.is_none());
}

#[test]
fn capability_loss_cannot_turn_personal_play_into_ordinary_play() {
    let mut state = state();
    state.limits = None;
    let board = board();
    assert!(board::primary(&state, &board, true).1.is_none());
    assert!(
        personal::update(&mut state, Message::Resume(board.channel_id))
            .is_empty()
    );
}

/// D11 on the ten-foot watch record: the shared action set with Rust copy.
/// Without manual support there is no toggle; with it, one toggle by the
/// record's state; Undo needs the server's support and a receipt for the
/// canonical action; a pending write keeps the toggle as a disabled
/// "Updating…" with the Rust reason instead of hiding it.
#[test]
fn manual_watch_and_undo_come_from_the_shared_action_set() {
    let ready = ferrex_presentation::play_intent::Readiness {
        network_actions: true,
        network_message: None,
        substrate: true,
    };
    let labels = |state: &PersonalState, id: MediaID| {
        watch::actions(state, id, state.global.get(&id), ready.clone(), false)
            .into_iter()
            .map(|action| (action.label, action.reason.is_none()))
            .collect::<Vec<_>>()
    };
    let mut state = state();
    let id = MediaID::Episode(EpisodeID(Uuid::new_v4()));
    state.watch_context = Some(id);
    state.global.observe(GlobalItem {
        media_id: id,
        canonical_key: "episode:fixture".into(),
        watched: false,
        completion_count: 3,
        revision: 4,
    });
    assert!(labels(&state, id).is_empty());
    state.limits.as_mut().unwrap().manual_watch = true;
    assert_eq!(labels(&state, id), [("Mark watched".to_string(), true)]);
    assert!(matches!(
        watch::actions(&state, id, state.global.get(&id), ready.clone(), false)[0]
            .send,
        watch::WatchSend::Personal(Message::Mark(media, true)) if media == id
    ));
    // D11 on ten-foot: with progress on the server, Clear progress is in the
    // shared set and goes to the ordinary playback executor.
    assert!(
        watch::actions(&state, id, state.global.get(&id), ready.clone(), true)
            .iter()
            .any(|action| action.label == "Clear progress"
                && action.reason.is_none()
                && matches!(action.send, watch::WatchSend::ClearProgress(media) if media == id))
    );
    let alias = MediaID::Episode(EpisodeID(Uuid::new_v4()));
    state.global.observe(GlobalItem {
        media_id: alias,
        canonical_key: "episode:fixture".into(),
        watched: false,
        completion_count: 3,
        revision: 4,
    });
    state.manual_receipts.insert(alias, Uuid::new_v4());
    assert_eq!(
        labels(&state, id).len(),
        1,
        "Undo needs the server's support"
    );
    state.limits.as_mut().unwrap().undo = true;
    assert_eq!(
        labels(&state, id).last(),
        Some(&("Undo last watch action".to_string(), true))
    );
    assert!(matches!(
        watch::actions(&state, id, state.global.get(&id), ready.clone(), false)
            .last()
            .map(|action| &action.send),
        Some(watch::WatchSend::Personal(Message::Undo(media))) if *media == id
    ));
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
    let pending =
        watch::actions(&state, id, state.global.get(&id), ready.clone(), false);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].label, "Updating…");
    assert_eq!(
        pending[0].reason.as_deref(),
        Some("Watch-state update is already in progress.")
    );
    state.limits.as_mut().unwrap().manual_watch = false;
    assert!(labels(&state, alias).is_empty());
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
    let follow = |state: &PersonalState| {
        use crate::domains::ui::{
            channels::ChannelsMessage, messages::UiMessage,
            views::tv::series_follow_action,
        };
        match series_follow_action(state, series).on_press {
            Some(UiMessage::Channels(ChannelsMessage::Personal(message))) => {
                Some(message)
            }
            _ => None,
        }
    };
    assert!(
        matches!(follow(&state), Some(Message::OpenFollowing(id)) if id == series)
    );
    let effects = personal::update(&mut state, Message::OpenFollowing(series));
    assert!(
        matches!(effects.as_slice(), [personal::Effect::OpenPersonal(id)] if *id == channel)
    );
    assert!(state.playback_pending.is_none());
    personal::update(&mut state, Message::FollowContext(None));
    assert!(follow(&state).is_none());
}
