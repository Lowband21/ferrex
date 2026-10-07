use super::*;
use serde_json::json;
use uuid::Uuid;

fn make_request(prompt: &str) -> DiscoveryRequest {
    serde_json::from_value(json!({"request_id":Uuid::from_u128(1),"pipeline":DiscoveryPipelineOptions::default(),"prompt":prompt,"language":null})).unwrap()
}
#[test]
fn explicit_conjunction_and_year_intersect_without_altering_request_or_or_semantics()
 {
    let mut request =
        make_request("older animated comedies prior to 2010 for date night");
    request.filters.genres_any = vec!["Comedy".into(), "Drama".into()];
    request.filters.min_year = Some(1950);
    let before = serde_json::to_value(&request).unwrap();
    let result = resolve(&request).unwrap();
    assert_eq!(result.filters.genres_all, ["Animation", "Comedy"]);
    assert_eq!(result.filters.genres_any, ["Comedy", "Drama"]);
    assert_eq!(result.filters.min_year, Some(1950));
    assert_eq!(result.filters.max_year, Some(2009));
    assert_eq!(serde_json::to_value(&request).unwrap(), before);
    assert_eq!(
        result.recognized_clauses,
        ["animated comedies", "prior to 2010"]
    );
    request.filters.min_year = Some(2010);
    assert!(
        resolve(&request)
            .unwrap_err()
            .to_string()
            .contains("conflict")
    );
    assert!(resolve(&make_request("comedies after 2010 before 2000")).is_err());
}
#[test]
fn ambiguous_and_nonaffirmative_clauses_never_become_hard_requirements() {
    for prompt in [
        "not comedy before 2010",
        "animation or comedy before 2010",
        "animation and comedy if possible",
        "prefer animated comedies before 2010",
        "animated comedies preferably before 2010",
        "movies like 'Comedy Before 2010'",
        "movies similar to comedy before 2010",
        "movies about animation before 2010",
        "animated effects",
        "comedy elements",
        "anything except animation",
        "animation/comedy before 2010",
        "comedy (before 2010?)",
    ] {
        let result = resolve(&make_request(prompt)).unwrap();
        assert!(
            result.recognized_clauses.is_empty(),
            "{prompt}: {:?}",
            result.recognized_clauses
        );
        assert!(result.filters.genres_all.is_empty());
        assert!(result.filters.max_year.is_none());
    }
    for prompt in [
        "older animated comedies for date night",
        "classic sci-fi from before CGI",
    ] {
        let result = resolve(&make_request(prompt)).unwrap();
        assert!(result.filters.max_year.is_none());
        assert!(result.filters.min_year.is_none());
        assert!(!result.filters.genres_all.is_empty());
    }
}
#[test]
fn legacy_filters_omit_new_field_and_structured_steering_keeps_accepted_requirements()
 {
    let legacy = json!({"media_kinds":[],"genres_any":[],"min_year":null,"max_year":null,"max_runtime_minutes":null,"exclude_media_ids":[],"available_only":false});
    let filters: HardFilters = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(filters).unwrap(), legacy);
    let mut request = make_request("animated comedies before 2010");
    request.filters = resolve(&request).unwrap().filters;
    request.prompt = json!({"original_intent":"animated comedies before 2010","semantic_steering":[{"instruction":"maybe newer, like a modern drama"}]}).to_string();
    let result = resolve(&request).unwrap();
    assert_eq!(result.filters.max_year, Some(2009));
    assert_eq!(result.filters.genres_all, ["Animation", "Comedy"]);
}

#[test]
fn release_year_in_context_or_soft_sentence_is_not_hardened() {
    for prompt in [
        "animated comedies for a party before 2010",
        "animated comedies before 2010 would be nice",
        "movies depicting life before 2010",
        "movies before 2010 if possible",
        "comedy elements before 2010",
    ] {
        let result = resolve(&make_request(prompt)).unwrap();
        assert!(result.filters.max_year.is_none(), "{prompt}");
    }
    assert_eq!(
        resolve(&make_request("movies before 2010"))
            .unwrap()
            .filters
            .max_year,
        Some(2009)
    );
    assert_eq!(
        resolve(&make_request("comedies from 1980 to 2009"))
            .unwrap()
            .filters
            .min_year,
        Some(1980)
    );
}
