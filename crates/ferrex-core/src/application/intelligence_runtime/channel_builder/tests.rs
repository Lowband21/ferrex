use super::*;
use crate::{
    domain::intelligence::IntelligenceProviderResult,
    infra::intelligence::{
        DiscoveryChatTurnResponse, DiscoveryClassificationRequest,
        DiscoveryClassificationResponse, DiscoveryResearchRequest,
        DiscoveryResearchResponse,
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};

fn request(prompt: &str) -> ChannelBuildRequest {
    ChannelBuildRequest {
        request_id: Uuid::new_v4(),
        prompt: prompt.into(),
        answers: vec![],
        use_defaults: false,
    }
}

fn personal() -> Value {
    json!({"step":{
        "kind":"personal","title":"Weekend", "order":"shuffled_rounds",
        "sources":[
            {"idea":{"kind":"series","title":"The River"},"turn_unit":"minutes","turn_size":45,
                "position":"resume","progress":"normal","repeat":false,"rotation":"after_turn"},
            {"idea":{"kind":"saved_collection","title":"Mysteries"},"turn_unit":"minutes","turn_size":45,
                "position":"first_episode","progress":"separate","repeat":true,"rotation":"after_series"},
            {"idea":{"kind":"build_collection","title":"Short comedies","prompt":"Choose comedy series under 30 minutes.","target_count":8},
                "turn_unit":"minutes","turn_size":45,"position":"resume","progress":"separate","repeat":false,"rotation":"after_episode"}
        ]
    }})
}

#[test]
fn schedule_uses_existing_turn_units_and_separate_progress_for_reruns() {
    let idea = request("Alternate new episodes, reruns and short comedies");
    let result = interpret(&personal().to_string(), &idea).unwrap();
    let ChannelSuggestion::Personal {
        turn_length,
        source_order,
        sources,
        ..
    } = result.suggestion
    else {
        panic!("expected a schedule")
    };
    assert_eq!(source_order, SourceOrder::ShuffledRounds);
    assert_eq!(
        turn_length,
        TurnLength::ApproximateTime {
            target_ms: 2_700_000
        }
    );
    assert_eq!(sources[0].progress_policy, ChannelProgressPolicy::Ordinary);
    assert_eq!(sources[0].independent_start, None);
    assert_eq!(sources[0].caught_up, CaughtUpBehavior::Wait);
    assert_eq!(
        sources[1].progress_policy,
        ChannelProgressPolicy::Independent
    );
    assert_eq!(
        sources[1].independent_start,
        Some(IndependentStart::Beginning)
    );
    assert_eq!(sources[1].caught_up, CaughtUpBehavior::Repeat);
    assert_eq!(
        sources[1].collection_processing,
        CollectionProcessing::AfterSeries
    );
    assert_eq!(
        sources[2].independent_start,
        Some(IndependentStart::FromOrdinary)
    );
    assert_eq!(sources[2].caught_up, CaughtUpBehavior::Wait);
    assert_eq!(
        sources[2].collection_processing,
        CollectionProcessing::AfterEpisode
    );
    assert!(
        matches!(&sources[2].idea, SourceIdea::BuildCollection { prompt, target_count: Some(8), .. }
        if prompt == "Choose comedy series under 30 minutes.")
    );
}

#[test]
fn unequal_turns_offer_the_actual_choices_and_respect_a_reply_or_defaults() {
    let mut idea = request("Longer turns for mysteries than comedies");
    let mut output = personal();
    output["step"]["sources"][1]["turn_unit"] = json!("titles");
    output["step"]["sources"][1]["turn_size"] = json!(2);
    let data = output.to_string();
    let ChannelSuggestion::Question { question, choices } =
        interpret(&data, &idea).unwrap().suggestion
    else {
        panic!("different turns need a common length")
    };
    assert_eq!(
        choices,
        ["After about 45 minutes", "After 2 episodes or one movie"]
    );
    idea.use_defaults = true;
    assert!(matches!(
        interpret(&data, &idea).unwrap().suggestion,
        ChannelSuggestion::Personal {
            turn_length: TurnLength::ApproximateTime {
                target_ms: 2_700_000
            },
            ..
        }
    ));
    idea.use_defaults = false;
    idea.answers.push(ChannelAnswer {
        question,
        answer: choices[1].clone(),
    });
    assert!(matches!(
        interpret(&data, &idea).unwrap().suggestion,
        ChannelSuggestion::Personal {
            turn_length: TurnLength::EpisodeCount { episodes: 2 },
            ..
        }
    ));

    // An answer can introduce a completely different turn length.
    idea.answers[0].answer = "Actually just one episode each".into();
    for row in output["step"]["sources"].as_array_mut().unwrap() {
        row["turn_unit"] = json!("titles");
        row["turn_size"] = json!(1);
    }
    assert!(matches!(
        interpret(&output.to_string(), &idea).unwrap().suggestion,
        ChannelSuggestion::Personal {
            turn_length: TurnLength::OneItem,
            ..
        }
    ));
}

#[test]
fn starting_position_and_looping_are_independent_and_loops_never_rewrite_history()
 {
    let idea =
        request("Restart one show and loop another from my usual position");
    let mut output = personal();
    output["step"]["sources"][0]["repeat"] = json!(true);
    output["step"]["sources"][1]["repeat"] = json!(false);
    output["step"]["sources"][1]["progress"] = json!("normal");
    output["step"]["sources"][2]["repeat"] = json!(true);
    let ChannelSuggestion::Personal { sources, .. } =
        interpret(&output.to_string(), &idea).unwrap().suggestion
    else {
        panic!("expected a personal rotation")
    };
    for i in [0, 2] {
        assert_eq!(
            sources[i].progress_policy,
            ChannelProgressPolicy::Independent
        );
        assert_eq!(
            sources[i].independent_start,
            Some(IndependentStart::FromOrdinary)
        );
        assert_eq!(sources[i].caught_up, CaughtUpBehavior::Repeat);
    }
    assert_eq!(
        sources[1].independent_start,
        Some(IndependentStart::Beginning)
    );
    assert_eq!(sources[1].caught_up, CaughtUpBehavior::Wait);
}

#[test]
fn no_model_ids_writes_invalid_turns_or_partial_sources_are_accepted() {
    let idea = request("Alternate these shows");
    for (pointer, value) in [
        ("/step/sources/0/turn_size", json!(0)),
        ("/step/sources/2/turn_size", json!(51)),
        ("/step/sources", json!([])),
        ("/step/sources/0/position", json!("unknown")),
        ("/step/sources/1/progress", json!("ordinary_repeat")),
        ("/step/sources/1/repeat", json!("always")),
        (
            "/step/sources/1/idea",
            json!({"kind":"saved_collection","title":"a","id":Uuid::new_v4()}),
        ),
        ("/step/sources/2/idea/prompt", json!(" ")),
        ("/step/sources/2/idea/target_count", json!(0)),
        ("/step/sources/2/idea/target_count", json!(10_001)),
        ("/step/title", json!("é".repeat(101))),
        ("/step/kind", json!("save")),
    ] {
        let mut value_to_check = personal();
        for row in value_to_check["step"]["sources"].as_array_mut().unwrap() {
            row["turn_unit"] = json!("titles");
            row["turn_size"] = json!(1);
        }
        *value_to_check.pointer_mut(pointer).unwrap() = value;
        assert_eq!(
            interpret(&value_to_check.to_string(), &idea),
            Err(ChannelBuildError::InvalidSuggestion),
            "{pointer}"
        );
    }
}

#[test]
fn finite_lineup_is_a_bounded_snapshot_from_one_collection() {
    let idea = request("A single double bill");
    let mut step = json!({"step":{
        "kind":"lineup","title":"Double bill","max_entries":2,
        "collection":{"kind":"build_collection","title":"Thrillers","prompt":"Two thrillers"}
    }});
    assert!(matches!(
        interpret(&step.to_string(), &idea).unwrap().suggestion,
        ChannelSuggestion::Lineup { max_entries: 2, .. }
    ));
    step["step"]["collection"] = json!({
        "kind":"build_collection","prompt":"Two thrillers","target_count":2
    });
    assert!(matches!(
        interpret(&step.to_string(), &idea).unwrap().suggestion,
        ChannelSuggestion::Lineup { collection: SourceIdea::BuildCollection { title, target_count: Some(2), .. }, .. } if title == "Double bill"
    ));
    step["step"]["max_entries"] = json!(51);
    assert!(interpret(&step.to_string(), &idea).is_err());
    step["step"]["max_entries"] = json!(2);
    step["step"]["collection"] = json!({"kind":"saved_collection"});
    assert!(interpret(&step.to_string(), &idea).is_err());
    step["step"]["collection"] = json!({"kind":"series","title":"The River"});
    assert!(interpret(&step.to_string(), &idea).is_err());
}

#[test]
fn questions_must_offer_choices_and_end_after_answers_or_a_skip() {
    let mut idea = request("Surprise me");
    let mut question = json!({"step":{
        "kind":"question","question":"What would you enjoy?",
        "choices":["Comedies"," Comedies "]
    }});
    assert!(interpret(&question.to_string(), &idea).is_err());
    question["step"]["choices"][1] = json!("Mysteries");
    assert!(interpret(&question.to_string(), &idea).is_ok());
    idea.use_defaults = true;
    assert!(interpret(&question.to_string(), &idea).is_err());
    idea.use_defaults = false;
    idea.answers.push(ChannelAnswer {
        question: "What would you enjoy?".into(),
        answer: "Movies".into(),
    });
    assert!(interpret(&question.to_string(), &idea).is_err());
    question["step"]["question"] = json!("What sort of movies?");
    assert!(interpret(&question.to_string(), &idea).is_ok());
    idea.answers.resize(MAX_ANSWERS, idea.answers[0].clone());
    assert!(!idea.may_ask());
    assert!(interpret(&question.to_string(), &idea).is_err());
    idea.answers.push(idea.answers[0].clone());
    assert!(!idea.valid());
    assert!(!request("  ").valid());
    assert!(!request(&"é".repeat(MAX_PROMPT_BYTES / 2 + 1)).valid());
}

struct Script(AtomicUsize);
#[async_trait::async_trait]
impl DiscoveryPipelineProvider for Script {
    async fn chat(
        &self,
        request: DiscoveryChatTurnRequest,
        options: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryChatTurnResponse> {
        assert_eq!(options.max_retries, Some(0));
        assert!(request.tools.is_empty());
        assert_eq!(request.stage, DiscoveryGenerationStage::Planning);
        assert_eq!(request.messages.len(), 2);
        let packet: Value = serde_json::from_str(
            request.messages[1]["content"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(packet["answers"][0]["answer"], "Reruns");
        assert!(packet.get("request_id").is_none());
        let call = self.0.fetch_add(1, Ordering::SeqCst);
        Ok(DiscoveryChatTurnResponse {
            message: Value::Null,
            tool_calls: vec![],
            content: Some(if call == 0 {
                "malformed".into()
            } else {
                personal().to_string()
            }),
            model_snapshot: String::new(),
            response_model: String::new(),
            provider: String::new(),
            usage: Value::Null,
        })
    }
    async fn classify(
        &self,
        _: DiscoveryClassificationRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryClassificationResponse> {
        panic!("no classification")
    }
    async fn research(
        &self,
        _: DiscoveryResearchRequest,
        _: IntelligenceProviderRequestOptions,
    ) -> IntelligenceProviderResult<DiscoveryResearchResponse> {
        panic!("no research")
    }
}

#[tokio::test]
async fn one_call_per_action_even_on_malformed_output() {
    let provider = Script(AtomicUsize::new(0));
    let mut idea = request("Weekend TV");
    idea.answers.push(ChannelAnswer {
        question: "New or familiar?".into(),
        answer: "Reruns".into(),
    });
    let timeout = Duration::from_secs(30);
    assert_eq!(
        suggest(&provider, &idea, timeout, 32000).await,
        Err(ChannelBuildError::InvalidSuggestion)
    );
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    let response = suggest(&provider, &idea, timeout, 32000).await.unwrap();
    assert!(response.valid_for(&idea));
    idea.request_id = Uuid::new_v4();
    assert!(!response.valid_for(&idea));
    assert_eq!(provider.0.load(Ordering::SeqCst), 2);
}
