//! Private guide extension responses must refer to the exact grant, series
//! revision and definition, including when a local series has been rematched.
use super::*;
use crate::channels::{
    ChannelBase, ChannelEpisodeEdit, ChannelEpisodeRange as Range, ChannelKind,
    ChannelSchedule, normalized_ranges,
};

fn extended() -> ChannelClient {
    let c = client();
    assert!(!c.extras().episodes && !c.extras().activity);
    assert!(c.activity(&id(1).to_string(), None).is_err());
    let caps = StandardDesktopChannelsCapabilityV1 {
        version: 1,
        home_summaries_version: Some(1),
        independent_selection_version: Some(1),
        recent_activity_version: Some(1),
        presets: vec![PresetDescriptorV1 {
            preset: ChannelPresetV1::FavoriteReruns,
            source_order: SourceOrder::ShuffledRounds,
            turn_length: TurnLength::OneItem,
            source_defaults: PresetSourceDefaultsV1 {
                progress_policy: ChannelProgressPolicy::Independent,
                independent_start: Some(IndependentStart::Beginning),
                caught_up: CaughtUpBehavior::Repeat,
                collection_processing: CollectionProcessing::AfterTurn,
            },
        }],
    };
    let mut document = serde_json::to_value(caps).unwrap();
    document["presets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"preset":"future_preset"}));
    let c = c.with_extras(200, None, &bytes(&document)).unwrap();
    assert!(c.extras().reruns && c.extras().episodes && c.extras().activity);
    c
}

#[test]
fn history_redacts_expired_items_and_rejects_other_occurrences() {
    let c = extended();
    let channel = id(0xca2);
    let request = c
        .activity(&channel.to_string(), Some("a+b/c==&another"))
        .unwrap();
    assert_eq!(request.path, format!("/api/v1/channels/{channel}/activity"));
    assert!(request.read_only);
    assert!(
        request
            .query
            .iter()
            .any(|p| p.name == "cursor" && p.value == "a+b/c==&another")
    );
    assert!(
        c.activity(&channel.to_string(), Some("bad\ncursor"))
            .is_err()
    );
    let mut answer = ChannelActivityPageV1 {
        version: 1,
        channel_id: channel,
        items: vec![ChannelActivityItemV1 {
            event_id: id(8),
            recorded_at_ms: 1000,
            kind: ChannelActivityKindV1::Skipped,
            occurrence_id: id(4),
            viewing_id: None,
            turn_id: None,
            source_id: None,
            item: None,
        }],
        next_cursor: None,
    };
    let read = |page: &ChannelActivityPageV1| {
        c.decode_activity(&channel.to_string(), 200, None, &bytes(page))
    };
    let event = read(&answer).unwrap().events.remove(0);
    assert!(event.skipped && event.item.is_none() && event.title.is_none());
    answer.items[0].item = Some(ChannelSummaryItemV1 {
        media_id: MediaID::Movie(MovieID(id(43))),
        canonical_media_key: None,
        occurrence_id: Some(id(9)),
        source_id: None,
        turn_id: None,
        title: "Coast".into(),
    });
    assert!(read(&answer).is_err());
    answer.items[0].occurrence_id = id(9);
    assert_eq!(
        read(&answer).unwrap().events[0].title.as_deref(),
        Some("Coast")
    );
    answer.items.push(answer.items[0].clone());
    assert!(read(&answer).is_err());
    answer.items.pop();
    answer.channel_id = id(18);
    assert!(read(&answer).is_err());
}

#[test]
fn episode_ranges_form_a_bounded_union_treating_season_zero_as_a_season() {
    let episode = |season, first, last| Range {
        season,
        first: Some(first),
        last: Some(last),
    };
    let all = Range {
        season: 0,
        first: None,
        last: None,
    };
    assert_eq!(
        normalized_ranges(&[
            episode(0, 1, 3),
            episode(2, 7, 10),
            episode(2, 1, 6),
            episode(2, 1, 2),
            all.clone()
        ]),
        Some(vec![all, episode(2, 1, 10)])
    );
    assert_eq!(
        normalized_ranges(&[episode(2, 0, u16::MAX), episode(2, 1, 3)]),
        Some(vec![episode(2, 0, u16::MAX)])
    );
    assert_eq!(normalized_ranges(&[]), Some(vec![]));
    assert!(normalized_ranges(&[episode(1, 7, 4)]).is_none());
    assert!(
        normalized_ranges(&[Range {
            season: 0,
            first: Some(1),
            last: None
        }])
        .is_none()
    );
    assert!(
        normalized_ranges(
            &(0..101).map(|i| episode(i, 1, 2)).collect::<Vec<_>>()
        )
        .is_none()
    );
}

#[test]
fn a_mismatched_episode_edit_cannot_supply_a_save() {
    let c = extended();
    let mut channel = personal();
    channel.sources[0].progress_policy = ChannelProgressPolicy::Independent;
    channel.sources[0].independent_start = Some(IndependentStart::Beginning);
    let base = ChannelBase {
        id: channel.id.to_string(),
        kind: ChannelKind::Personal,
        revision: 5,
    };
    let key = CanonicalSeriesKey {
        provider: CanonicalProvider::Tmdb,
        series_id: 400,
    };
    let edit = ChannelEpisodeEdit {
        key: key.storage_key(),
        series: id(0x201).to_string(),
        revision: 6,
        ranges: Some(vec![]),
    };
    let schedule = ChannelSchedule::from(&channel);
    let draft = c
        .choose_episodes(
            &channel.title,
            &schedule,
            Some(base.clone()),
            vec![edit.clone()],
        )
        .unwrap();
    assert!(
        c.choose_episodes(
            &channel.title,
            &schedule,
            None,
            vec![edit.clone(), edit]
        )
        .is_err()
    );
    let request = draft.request().unwrap();
    assert!(
        request.read_only
            && request.path == "/api/v1/channels/selection-preview"
    );
    let input: SelectionAwarePersonalPreviewRequestV1 =
        serde_json::from_slice(&request.body.unwrap()).unwrap();
    assert_eq!(input.edits[0].expected_selection_revision, 6);
    let choice = QualifiedIndependentSelectionV1 {
        canonical_series_key: key,
        selection: IndependentSeriesSelectionV1::Only { windows: vec![] },
        selection_revision: 6,
        content_revision: 11,
        policy_revision: 7,
        series_id: Some(MediaID::Series(SeriesID(id(0x208)))),
        title: Some("Pacific".into()),
        editable: true,
    };
    let mut answer = SelectionAwarePersonalPreviewV1 {
        version: 1,
        channel_id: Some(channel.id),
        expected_definition_revision: Some(5),
        selections: vec![choice.clone()],
        preview: PersonalChannelPreviewV2 {
            schema_version: 2,
            preview_id: id(1),
            expires_at: 1_700_000_000_000,
            content_hash: "opaque".into(),
            channel_id: Some(channel.id),
            expected_definition_revision: Some(5),
            draft: input.preview.draft,
            source_evidence: vec![SourceEvidence {
                source_id: id(0xc01),
                source_revision: 1,
                programming_hash: "opaque".into(),
                policy_revision: 7,
                corpus_revision: 11,
                collection_evidence: None,
                canonical_series_key: Some(key),
                complete: true,
                evaluated_at: 0,
            }],
            initialization: vec![],
            forecast: forecast(),
            warnings: vec![],
        },
    };
    let confirm = |v: &SelectionAwarePersonalPreviewV1| {
        draft.confirm(200, None, &bytes(v))
    };
    let preview = confirm(&answer).unwrap();
    let series = preview.episodes();
    assert_eq!(series[0].ranges, Some(vec![]));
    assert_eq!(series[0].series, Some(id(0x208).to_string()));
    assert!(preview.save(&grant(), &id(23).to_string(), 100).is_ok());
    answer.selections[0].selection_revision = 7;
    assert!(confirm(&answer).is_err());
    answer.selections[0] = choice.clone();
    answer.selections[0].selection = IndependentSeriesSelectionV1::All;
    assert!(confirm(&answer).is_err());
    answer.selections.clear();
    assert!(confirm(&answer).is_err());
    let mut page = IndependentSelectionsV1 {
        version: 1,
        channel_id: channel.id,
        definition_revision: 5,
        items: vec![choice],
        next_cursor: None,
    };
    let saved = |p: &IndependentSelectionsV1| {
        c.decode_saved_episodes(&base, 200, None, &bytes(p))
    };
    assert_eq!(saved(&page).unwrap().series, series);
    page.items[0].content_revision = 12;
    assert!(saved(&page).is_err());
    page.items[0].content_revision = 11;
    page.definition_revision = 6;
    assert!(saved(&page).is_err());
}

#[test]
fn home_summaries_must_account_for_each_visible_slot_once_and_remain_read_only()
{
    let c = extended();
    let wanted = vec![id(4).to_string(), id(5).to_string()];
    let request = c.home_summaries(&wanted).unwrap();
    assert!(request.read_only);
    assert_eq!(request.path, "/api/v1/channels/home-summaries");
    assert!(
        c.home_summaries(&[wanted[0].clone(), wanted[0].clone()])
            .is_err()
    );
    let mut answer = HomeChannelSummariesV1 {
        version: 1,
        mode: ChannelMode::default(),
        unavailable_channel_ids: vec![id(4)],
        cards: vec![HomeChannelSummaryV1 {
            channel_id: id(5),
            kind: HomeChannelKindV1::Finite,
            title: "Shore".into(),
            definition_revision: 2,
            session_id: id(6),
            session_revision: 12,
            server_state: HomeChannelServerStateV1::Finite(
                ChannelSessionStatus::Paused,
            ),
            follow_role: None,
            source_count: 1,
            future_empty: false,
            current: Some(ChannelSummaryItemV1 {
                media_id: MediaID::Movie(MovieID(id(10))),
                canonical_media_key: None,
                title: "Coast".into(),
                occurrence_id: Some(id(43)),
                source_id: None,
                turn_id: None,
            }),
            next_preview: None,
            preview_revision: None,
            preview_stale: false,
        }],
    };
    let read = |p: &HomeChannelSummariesV1| {
        c.decode_home_summaries(&wanted, 200, None, &bytes(p))
    };
    let first = read(&answer).unwrap().remove(0);
    assert_eq!(first.session, id(6).to_string());
    assert_eq!(first.revision, 12);
    assert_eq!(first.programme_title.as_deref(), Some("Coast"));
    answer.unavailable_channel_ids = vec![id(5)];
    assert!(read(&answer).is_err());
    answer.unavailable_channel_ids = vec![];
    assert!(read(&answer).is_err());
    answer.unavailable_channel_ids = vec![id(4)];
    answer.cards[0].kind = HomeChannelKindV1::Personal;
    assert!(read(&answer).is_err());
}

#[test]
fn scoped_filters_round_trip_exactly_and_unknown_rules_remain_read_only() {
    use crate::channels::ChannelLineupFilter;
    let c = client();
    let fields = ChannelLineupFilter {
        libraries: grant().permitted_libraries,
        genre: "Comedy".into(),
        title: "Night".into(),
        minutes: Some(90),
    };
    let draft = c.filtered("Friday", &fields, 12, None).unwrap();
    let read = draft.request().unwrap();
    assert!(read.read_only && read.path == "/api/v1/channels/preview");
    let mut definition = finite();
    definition.preview.request =
        serde_json::from_slice(&read.body.unwrap()).unwrap();
    assert_eq!(
        definition.preview.request.additional_library_ids,
        vec![LibraryId(id(0xa2))]
    );
    let request = serde_json::to_value(&definition.preview.request).unwrap();
    let rule = &request["source"]["rule"];
    assert_eq!(
        rule["sort"],
        serde_json::json!({"schema_version":1,"tie_breaker":"stable_media_key"})
    );
    assert_eq!(
        rule["limit"],
        serde_json::json!({"schema_version":1,"window":"all"})
    );
    assert_eq!(
        rule["predicate"]["clauses"][2]["value"],
        serde_json::json!({"type":"integer","value":90})
    );
    let detail = |d: &ChannelDefinition| {
        c.decode_definition(
            &d.id.to_string(),
            200,
            None,
            &bytes(&ChannelDocument::Finite(d.clone())),
        )
        .unwrap()
    };
    let decoded = detail(&definition).lineup.unwrap();
    assert_eq!(decoded.filter.as_ref(), Some(&fields));
    assert!(decoded.items.is_empty() && decoded.collection.is_none());
    assert!(
        draft
            .confirm(200, None, &bytes(&definition.preview))
            .is_ok()
    );
    if let ChannelSource::Filter { rule } =
        &mut definition.preview.request.source
    {
        rule.limit.max_items = Some(3);
    }
    assert!(detail(&definition).lineup.is_none());
    assert!(
        draft
            .confirm(200, None, &bytes(&definition.preview))
            .is_err()
    );
    for scope in [
        vec![],
        vec![id(0xd5).to_string()],
        vec![id(0xa1).to_string(); 2],
    ] {
        let invalid = ChannelLineupFilter {
            libraries: scope,
            ..fields.clone()
        };
        assert!(c.filtered("Friday", &invalid, 12, None).is_err());
    }
    let invalid = ChannelLineupFilter {
        minutes: Some(0),
        ..fields
    };
    assert!(c.filtered("Friday", &invalid, 12, None).is_err());
}
