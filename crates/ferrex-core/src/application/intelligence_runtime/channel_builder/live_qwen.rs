//! Opt-in planning acceptance with synthetic preferences. Uses the local
//! socket directly and never constructs a hosted client or opens a library.
use super::*;
use crate::infra::intelligence::QwenDiscovery;
use std::time::Instant;

fn idea(prompt: &str) -> ChannelBuildRequest {
    ChannelBuildRequest {
        request_id: Uuid::new_v4(),
        prompt: prompt.into(),
        answers: vec![],
        use_defaults: false,
    }
}

type Case = (
    &'static str,
    ChannelBuildRequest,
    fn(&ChannelSuggestion) -> bool,
);

#[tokio::test]
#[ignore = "Requires the local Qwen chat socket"]
async fn local_channel_builder_rules() {
    use CaughtUpBehavior::{Repeat, Wait};
    use ChannelSuggestion::{Lineup, Personal, Question};
    use IndependentStart::{Beginning, FromOrdinary};
    use SourceIdea::{BuildCollection, SavedCollection, Series};
    use SourceOrder::{Ordered, ShuffledRounds};
    use TurnLength::{ApproximateTime, EpisodeCount, OneItem};

    let mut answered = idea("Something for Saturday");
    answered.answers.push(ChannelAnswer {
        question: "How do you want to watch?".into(),
        answer: "Two heist movies, then stop for the night.".into(),
    });
    let mut defaults = idea("Something fun");
    defaults.use_defaults = true;

    let cases: &[Case] = &[
        (
            "alternating",
            idea(
                "Alternate two episodes of Lost and two of Fringe. Follow my library progress and wait for new episodes.",
            ),
            |plan| {
                matches!(plan, Personal { source_order: Ordered, turn_length: EpisodeCount { episodes: 2 }, sources, .. }
                if sources.len() == 2 && matches!(&sources[0].idea, Series { title } if title == "Lost")
                    && matches!(&sources[1].idea, Series { title } if title == "Fringe")
                    && sources.iter().all(|s| s.progress_policy == ChannelProgressPolicy::Ordinary && s.caught_up == Wait))
            },
        ),
        (
            "reruns",
            idea(
                "Endless reruns of Community starting at episode one. Don't touch my usual progress.",
            ),
            |plan| {
                matches!(plan, Personal { sources, .. } if sources.len() == 1
                && matches!(&sources[0].idea, Series { title } if title == "Community")
                && sources[0].independent_start == Some(Beginning) && sources[0].caught_up == Repeat)
            },
        ),
        (
            "time",
            idea(
                "Switch between Lost and Fringe every 45 minutes in that order. Start where I left off but keep separate progress.",
            ),
            |plan| {
                matches!(plan, Personal { source_order: Ordered, turn_length: ApproximateTime { target_ms: 2_700_000 }, sources, .. }
                if sources.len() == 2 && sources.iter().all(|s| s.independent_start == Some(FromOrdinary) && s.caught_up == Wait))
            },
        ),
        (
            "shuffle",
            idea(
                "Shuffle the order of Lost, Fringe and Monk every round, one episode from each series. Continue watching normally.",
            ),
            |plan| matches!(plan, Personal { source_order: ShuffledRounds, turn_length: OneItem, sources, .. } if sources.len() == 3),
        ),
        (
            "collection",
            idea(
                "Use my saved collection called Classics. Finish one series before moving to the next. Keep repeating it.",
            ),
            |plan| {
                matches!(plan, Personal { sources, .. } if sources.len() == 1
                && matches!(&sources[0].idea, SavedCollection { title } if title == "Classics")
                && sources[0].collection_processing == CollectionProcessing::AfterSeries && sources[0].caught_up == Repeat)
            },
        ),
        (
            "theme",
            idea(
                "Make a never-ending rotation of lighthearted mystery series with no horror. Keep progress separate.",
            ),
            |plan| {
                matches!(plan, Personal { sources, .. } if sources.len() == 1 && sources[0].caught_up == Repeat
                && matches!(&sources[0].idea, BuildCollection { prompt, .. } if prompt.to_lowercase().contains("horror")))
            },
        ),
        (
            "count",
            idea(
                "Choose six science fiction shows for a continuous rotation. Play two episodes of one show per turn and repeat them all.",
            ),
            |plan| {
                matches!(plan, Personal { turn_length: EpisodeCount { episodes: 2 }, sources, .. }
                if sources.len() == 1 && sources[0].caught_up == Repeat
                    && matches!(&sources[0].idea, BuildCollection { target_count: Some(6), .. }))
            },
        ),
        (
            "mixed",
            idea(
                "Alternate new episodes of Severance using library progress with reruns from my saved collection Comfort Shows. Loop only the reruns.",
            ),
            |plan| {
                matches!(plan, Personal { sources, .. } if sources.len() == 2
                && matches!(&sources[0].idea, Series { title } if title == "Severance")
                && sources[0].progress_policy == ChannelProgressPolicy::Ordinary
                && matches!(&sources[1].idea, SavedCollection { title } if title == "Comfort Shows")
                && sources[1].caught_up == Repeat)
            },
        ),
        (
            "snapshot",
            idea(
                "Play the first three titles from my saved collection Road Trips just once, then stop.",
            ),
            |plan| matches!(plan, Lineup { max_entries: 3, collection: SavedCollection { title }, .. } if title == "Road Trips"),
        ),
        (
            "clarify",
            idea("I want to make a channel but I'm not sure what I want yet."),
            |plan| matches!(plan, Question { .. }),
        ),
        ("answer", answered, |plan| {
            matches!(plan, Lineup { max_entries: 2, collection: BuildCollection { prompt, .. }, .. }
            if prompt.to_lowercase().contains("heist"))
        }),
        ("defaults", defaults, |plan| {
            !matches!(plan, Question { .. })
        }),
        (
            "episode rotation",
            idea(
                "Use my saved collection Fun Shows for four episodes per turn, switching series after each episode. Continue with my usual progress.",
            ),
            |plan| {
                matches!(plan, Personal { turn_length: EpisodeCount { episodes: 4 }, sources, .. }
                if sources.len() == 1 && sources[0].progress_policy == ChannelProgressPolicy::Ordinary
                    && sources[0].collection_processing == CollectionProcessing::AfterEpisode
                    && matches!(&sources[0].idea, SavedCollection { title } if title == "Fun Shows"))
            },
        ),
        (
            "separate themes",
            idea(
                "Alternate one episode from a group of four detective series with one from a group of six comedy series. Create both groups and loop them.",
            ),
            |plan| {
                matches!(plan, Personal { source_order: Ordered, turn_length: OneItem, sources, .. }
                if sources.len() == 2 && sources.iter().all(|s| s.caught_up == Repeat)
                    && matches!(&sources[0].idea, BuildCollection { target_count: Some(4), .. })
                    && matches!(&sources[1].idea, BuildCollection { target_count: Some(6), .. }))
            },
        ),
        (
            "copy and loop",
            idea(
                "Pick up Monk from my usual place. Keep this channel separate from then on and loop back to the first episode when done.",
            ),
            |plan| {
                matches!(plan, Personal { sources, .. } if sources.len() == 1
                && sources[0].independent_start == Some(FromOrdinary) && sources[0].caught_up == Repeat)
            },
        ),
        (
            "clock",
            idea(
                "Automatically start the next episode of Fringe at exactly 8 PM every Friday.",
            ),
            |plan| matches!(plan, Question { .. }),
        ),
    ];
    exercise(cases).await;
}

#[tokio::test]
#[ignore = "Requires the local Qwen chat socket"]
async fn local_channel_builder_variations() {
    use CaughtUpBehavior::Wait;
    use ChannelSuggestion::{Lineup, Personal, Question};
    use SourceIdea::{BuildCollection, SavedCollection, Series};

    let cases: &[Case] = &[
        (
            "movie night",
            idea("Pick four short animated films and stop when they're over."),
            |plan| {
                matches!(plan, Lineup { max_entries: 4, collection: BuildCollection { prompt, target_count: Some(4), .. }, .. }
                if prompt.to_lowercase().contains("animat") && prompt.to_lowercase().contains("short"))
            },
        ),
        (
            "fresh start",
            idea(
                "Start The Expanse from episode one. Track it separately and wait for new episodes once I'm caught up.",
            ),
            |plan| {
                matches!(plan, Personal { sources, .. } if sources.len() == 1
                && matches!(&sources[0].idea, Series { title } if title == "The Expanse")
                && sources[0].independent_start == Some(IndependentStart::Beginning)
                && sources[0].caught_up == Wait)
            },
        ),
        (
            "unequal turns",
            idea(
                "Alternate three episodes of Lost with a single episode of Monk.",
            ),
            |plan| matches!(plan, Question { .. }),
        ),
        (
            "two collections",
            idea(
                "Rotate one episode at a time between my saved collections Slow TV and Day Trips. Use my usual watch history.",
            ),
            |plan| {
                matches!(plan, Personal { source_order: SourceOrder::Ordered, turn_length: TurnLength::OneItem, sources, .. }
                if sources.len() == 2
                    && matches!(&sources[0].idea, SavedCollection { title } if title == "Slow TV")
                    && matches!(&sources[1].idea, SavedCollection { title } if title == "Day Trips")
                    && sources.iter().all(|s| s.progress_policy == ChannelProgressPolicy::Ordinary && s.caught_up == Wait))
            },
        ),
    ];
    exercise(cases).await;
}

async fn exercise(cases: &[Case]) {
    use ChannelSuggestion::Personal;
    let provider = QwenDiscovery::from_env().unwrap();
    let mut failures = vec![];
    let mut durations = vec![];
    for (label, request, check) in cases {
        let start = Instant::now();
        let result = suggest(
            &provider,
            request,
            QwenDiscovery::REQUEST_TIMEOUT,
            32 * 1024,
        )
        .await;
        let elapsed = start.elapsed().as_millis();
        durations.push(elapsed);
        let ok = result
            .as_ref()
            .is_ok_and(|response| check(&response.suggestion));
        eprintln!("channel-rule {label} ok={ok} elapsed_ms={elapsed}");
        match result.as_ref().map(|r| &r.suggestion) {
            Ok(Personal {
                title,
                source_order,
                turn_length,
                sources,
            }) => {
                eprintln!("{title} {source_order:?} {turn_length:?}");
                for source in sources {
                    eprintln!("{source:?}");
                }
            }
            outcome => eprintln!("{outcome:?}"),
        }
        if !ok {
            failures.push(*label);
        }
    }
    durations.sort_unstable();
    let n = durations.len();
    let median = (durations[(n - 1) / 2] + durations[n / 2]) / 2;
    eprintln!(
        "channel-rule passed={}/{} min_ms={} median_ms={median} max_ms={}",
        n - failures.len(),
        n,
        durations[0],
        durations[n - 1]
    );
    assert!(failures.is_empty(), "missed {failures:?}");
}
