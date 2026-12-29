//! Deterministic directory, current turn and preview with separately scoped
//! occurrences. The preset has no playback or write authority.
use super::{
    MediaID, PlayerScenario, State, id, seed_episode_id, seed_series_id,
};
use ferrex_player_ui::domains::ui::channels::authoring::personal::{
    guide::Facts, model::*,
};

pub(super) fn seed(state: &mut State, scenario: PlayerScenario) {
    use ferrex_player_ui::domains::ui::channels::{self, ChannelsMessage};
    // Bind the preset through the normal directory entry point. Both
    // channel reads and a lineup editor need the same content grant.
    drop(channels::update(state, ChannelsMessage::PersonalDirectory));
    let channels = &mut state.domains.ui.state.channels;
    let s = &mut channels.personal;
    if s.authority.is_none() {
        return;
    }
    s.error = None;
    s.reads.leave_scene();
    s.scene = id(180);
    s.visible = true;
    s.capability_checked = true;
    s.collection_lineups = channels.collection_supported;
    s.standard = Some(serde_json::from_value(serde_json::json!({
        "version":1, "independent_selection_version":1, "recent_activity_version":1,
        "presets":[
            {"preset":"following","source_order":"shuffled_rounds","turn_length":{"kind":"one_item"},
             "source_defaults":{"progress_policy":"ordinary","independent_start":null,"caught_up":"wait","collection_processing":"after_episode"}},
            {"preset":"favorite_reruns","source_order":"shuffled_rounds","turn_length":{"kind":"one_item"},
             "source_defaults":{"progress_policy":"independent","independent_start":"beginning","caught_up":"repeat","collection_processing":"after_turn"}}
        ]
    })).expect("valid fixture starters"));
    s.following_channel = Some(id(102));
    s.limits = Some(Limits {
        max_sources: 50,
        max_turn_items: 50,
        max_forecast_items: 50,
        processing: vec![
            Processing::AfterEpisode,
            Processing::AfterTurn,
            Processing::AfterSeries,
        ],
        source_orders: vec![SourceOrder::Ordered, SourceOrder::ShuffledRounds],
        turn_kinds: vec![
            TurnKind::OneItem,
            TurnKind::EpisodeCount,
            TurnKind::ApproximateTime,
        ],
        caught_up: vec![CaughtUp::Wait, CaughtUp::Repeat],
        refresh_seconds: 60,
        manual_watch: true,
        undo: true,
        follow: true,
    });
    let morning = id(101);
    for (channel, title, personal, count, archived) in [
        (morning, "Evening stories", true, 3, false),
        (id(2), "After hours", false, 3, false),
        (id(102), "Following", true, 8, false),
        (id(1), "A little escape", false, 3, false),
        (id(103), "Saturday mornings", true, 2, false),
        (id(104), "Last summer", false, 9, true),
    ] {
        s.channels.push(ChannelRow {
            id: channel,
            title: title.into(),
            personal,
            archived,
        });
        let mut entry = Facts::new(1, count);
        if channel == morning {
            entry.selected = true;
            entry.current_media = Some(MediaID::Episode(seed_episode_id(0)));
            entry.title = Some(
                "Signal Grove · S01E01 · The Broadcast Cipher, Part 1".into(),
            );
            entry.note = Some("Selected");
            entry.position = 1_056_000;
            entry.duration = Some(47 * 60_000);
        } else if channel == id(102) {
            entry.note = Some("Waiting for new episodes");
        } else if let Some(session) = channels
            .mode
            .sessions
            .iter()
            .find(|v| v.channel_id == channel)
        {
            entry.finite(session, false);
        }
        s.guide.facts.insert(channel, entry);
    }
    let sources = ["Signal Grove", "Out of Range", "The Old Arcade"]
        .into_iter()
        .enumerate()
        .map(|(i, title)| DraftSource {
            id: id(110 + i as u128),
            target: SourceTarget::Series(seed_series_id(i)),
            title: title.to_owned(),
            processing: Processing::AfterTurn,
            progress: if i == 0 {
                Progress::Ordinary
            } else {
                Progress::Independent
            },
            start: None,
            caught_up: if i == 0 {
                CaughtUp::Wait
            } else {
                CaughtUp::Repeat
            },
        })
        .collect::<Vec<_>>();
    let turn = |source: usize, first: usize, names: [&str; 2]| {
        let from = &sources[source];
        TurnView {
            key: format!("turn-{first}"),
            source_id: from.id,
            source_title: from.title.clone(),
            progress: from.progress,
            partial: false,
            items: names
                .into_iter()
                .enumerate()
                .map(|(i, name)| ItemView {
                    media_id: MediaID::Episode(seed_episode_id(first + i)),
                    title: name.into(),
                    // The live channel endpoint supplies the episode numbers.
                    // The player adds the series from its qualified catalogue.
                    subtitle: Some(format!("S01 E{:02}", i + 1)),
                    duration_ms: Some((47 + i as u64) * 60_000),
                    position_ms: if first + i == 0 { 1_056_000 } else { 0 },
                    occurrence_id: (first == 0).then(|| id(144 + i as u128)),
                })
                .collect(),
        }
    };
    let current = turn(
        0,
        0,
        [
            "The Broadcast Cipher, Part 1",
            "The Broadcast Cipher, Part 2",
        ],
    );
    let future = ForecastView {
        revision: "guide-fixture".into(),
        definition_revision: 1,
        scheduler_revision: 1,
        turns: vec![
            turn(1, 2, ["Night train", "A signal in the fog"]),
            turn(2, 4, ["High score", "One more coin"]),
            turn(0, 6, ["Fieldwork", "A borrowed summer"]),
        ],
        ..Default::default()
    };
    let board = Board {
        channel_id: morning,
        definition_revision: 1,
        session_revision: 4,
        title: "Evening stories".into(),
        sources,
        source_order: SourceOrder::ShuffledRounds,
        turn_size: TurnSize::EpisodeCount(2),
        status: PlaybackStatus::Paused,
        has_started: true,
        replaying: false,
        current: Some(current),
        item_index: 0,
        future: future.clone(),
    };
    s.forecast_groups = 3;
    if scenario == PlayerScenario::DesktopChannelsTurn {
        s.presentation.route = Route::Board(morning);
        s.presentation.focus = Some(FocusKey::Play(morning));
    } else if scenario == PlayerScenario::DesktopChannelsSchedule {
        let draft = board.edit();
        s.presentation.route = Route::Sources(draft.id);
        s.presentation.focus = Some(FocusKey::Name(draft.id));
        s.preview = Some(Preview {
            id: id(165),
            expires_at: 1_974_000_000_000,
            content_hash: "schedule-fixture".into(),
            draft_id: draft.id,
            generation: draft.generation,
            initialization: Default::default(),
            forecast: future,
        });
        s.draft = Some(draft);
    }
    s.boards.insert(morning, board);
}
