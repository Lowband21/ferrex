//! Android, Swift and Rust replay the same server-produced channel documents.
#[cfg(test)]
mod cover;
#[cfg(test)]
mod extras;
#[cfg(test)]
mod playback;
use super::{STATUS, id, references::grant, unit_enum};
use crate::{
    channels::ChannelClient,
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::{ApiResponse, channels::*},
    types::{EpisodeID, LibraryId, MediaID, MovieID, SeriesID},
};
use uuid::Uuid;

fn bytes(v: &impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(v)).unwrap()
}

pub(super) fn caps() -> ChannelCapabilities {
    ChannelCapabilities {
        receipt_only_version: Some(1),
        item_navigation_version: Some(1),
        retained_resume_version: Some(1),
        proposal_authoring: true,
        collection_source: Some(CollectionSourceCapability::default()),
        personal_channels: Some(PersonalChannelsCapability {
            version: 1,
            definition_schema_version: 2,
            session_schema_version: 2,
            source_orders: vec![
                SourceOrder::Ordered,
                SourceOrder::ShuffledRounds,
            ],
            turn_lengths: vec![
                "one_item".into(),
                "episode_count".into(),
                "approximate_time".into(),
            ],
            collection_processing: vec![
                CollectionProcessing::AfterEpisode,
                CollectionProcessing::AfterTurn,
                CollectionProcessing::AfterSeries,
            ],
            progress_policies: vec![
                ChannelProgressPolicy::Ordinary,
                ChannelProgressPolicy::Independent,
            ],
            independent_start: vec![
                IndependentStart::FromOrdinary,
                IndependentStart::Beginning,
            ],
            caught_up: vec![CaughtUpBehavior::Wait, CaughtUpBehavior::Repeat],
            follow: true,
            identified_ordinary_viewings: true,
            manual_watch_commands: true,
            bulk_watch_commands: true,
            undo: true,
            max_sources: 50,
            max_turn_items: 50,
            max_forecast_items: 50,
            refresh_after_ms: 30_000,
        }),
        takeover_supported: true,
        ..Default::default()
    }
}

pub(super) fn client() -> ChannelClient {
    ChannelClient::decode(grant(), 200, None, &bytes(&caps())).unwrap()
}

pub(super) fn finite() -> ChannelDefinition {
    let media_id = MediaID::Movie(MovieID(id(0x110)));
    ChannelDefinition {
        id: id(0xca1),
        schema_version: 1,
        revision: 4,
        archived: false,
        collection_source_state: None,
        preview: ChannelPreview {
            preview_id: id(0xca0),
            schema_version: 1,
            expires_at: 1_700_000_000,
            content_hash: format!("v1:{}", "a".repeat(64)),
            request: ChannelPreviewRequest {
                title: "Coast".into(),
                library_id: LibraryId(id(0xa1)),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![media_id],
                },
                policy: ChannelPolicy {
                    max_entries: 50,
                    repeat: ChannelRepeat::Stop,
                },
            },
            entries: vec![ChannelEntry {
                occurrence_id: id(0xacf),
                media_id,
                title: "Harbour".into(),
                duration_ms: Some(700_000),
                resume_position_ms: 91_500,
                source_media_id: media_id,
                locked: false,
            }],
            warnings: vec![],
            authoring_provenance: None,
            collection_source: None,
        },
    }
}

pub(super) fn personal() -> PersonalChannelDefinitionV2 {
    PersonalChannelDefinitionV2 {
        id: id(0xca2),
        schema_version: 2,
        revision: 6,
        title: "Following".into(),
        archived: false,
        source_order: SourceOrder::Ordered,
        turn_length: TurnLength::OneItem,
        follow_role: Some(ChannelFollowRole::NormalPersonal),
        sources: vec![SourceEntryDraft {
            source_id: id(0xc01),
            source: PersonalChannelSource::Series {
                media_id: MediaID::Series(SeriesID(id(0x201))),
            },
            collection_processing: CollectionProcessing::AfterEpisode,
            progress_policy: ChannelProgressPolicy::Ordinary,
            independent_start: None,
            caught_up: CaughtUpBehavior::Wait,
        }],
    }
}

pub(super) fn forecast() -> ChannelForecastV2 {
    ChannelForecastV2 {
        forecast_revision: "f1".into(),
        definition_revision: 6,
        scheduler_revision: 3,
        watch_revision: 10,
        policy_revision: 7,
        corpus_revision: 11,
        evaluated_at: 1_700_000_000,
        refresh_after_ms: 30_000,
        stale: false,
        turns: vec![ForecastTurn {
            preview_turn_key: "t1".into(),
            source_id: id(0xc01),
            progress_policy: ChannelProgressPolicy::Ordinary,
            items: vec![ForecastItem {
                media_id: MediaID::Episode(EpisodeID(id(0x401))),
                canonical_media_key: CanonicalMediaKey::Episode {
                    provider: CanonicalProvider::Tmdb,
                    series_id: 400,
                    season_number: 1,
                    episode_number: 1,
                },
                title: "In Perpetuity".into(),
                duration_ms: Some(1_300_000),
                resume_position_ms: 40_000,
            }],
            partial: false,
        }],
        notices: vec![],
        has_more: false,
    }
}

pub(super) fn session() -> ChannelSession {
    let definition = finite();
    let entry = &definition.preview.entries[0];
    let ticket = ChannelPlaybackTicket {
        directive_id: id(0xdd1),
        channel_id: definition.id,
        session_id: id(0xc33),
        occurrence_id: entry.occurrence_id,
        server_generation: 9,
        lease_epoch: None,
        media_id: entry.media_id,
        resume_position_ms: entry.resume_position_ms,
    };
    ChannelSession {
        id: ticket.session_id,
        channel_id: definition.id,
        revision: 2,
        lineup: ChannelLineup {
            id: id(0xc34),
            definition_revision: 4,
            content_hash: definition.preview.content_hash,
            entries: definition.preview.entries,
        },
        cursor: 0,
        has_started: true,
        position_ms: 92_300,
        duration_ms: Some(700_000),
        status: ChannelSessionStatus::Playing,
        ticket: Some(ticket),
        last_engine_generation: Some(1),
        last_event_sequence: Some(2),
    }
}

pub(super) fn mode() -> ChannelMode {
    ChannelMode {
        revision: 8,
        active_channel_id: Some(id(0xca1)),
        device_id: Some(id(0xd1)),
        generation: 9,
    }
}

fn both() -> Vec<ChannelDocument> {
    vec![
        ChannelDocument::Finite(finite()),
        ChannelDocument::Personal(personal()),
    ]
}

pub(super) fn root() -> Root {
    Root {
        name: "channel_capabilities",
        what: "GET /api/v1/channels/capabilities",
        fixtures: || {
            vec![
                Fixture::success("negotiated", caps()),
                Fixture::success("legacy", ChannelCapabilities::default()),
            ]
        },
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                ChannelClient::decode(grant(), s, r, b)?.support()
            ))
        },
        enums: || {
            vec![
                ("$.data.repeat[]", unit_enum!(ChannelRepeat, Stop)),
                (
                    "$.data.personal_channels.source_orders[]",
                    unit_enum!(SourceOrder, Ordered, ShuffledRounds),
                ),
                (
                    "$.data.personal_channels.collection_processing[]",
                    unit_enum!(
                        CollectionProcessing,
                        AfterEpisode,
                        AfterTurn,
                        AfterSeries
                    ),
                ),
                (
                    "$.data.personal_channels.progress_policies[]",
                    unit_enum!(ChannelProgressPolicy, Ordinary, Independent),
                ),
                (
                    "$.data.personal_channels.independent_start[]",
                    unit_enum!(IndependentStart, FromOrdinary, Beginning),
                ),
                (
                    "$.data.personal_channels.caught_up[]",
                    unit_enum!(CaughtUpBehavior, Wait, Repeat),
                ),
            ]
        },
        refused: &[],
        checked: &[
            STATUS,
            ("$.data.clock_policy", "Only the selected channel advances"),
        ],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn directory_root() -> Root {
    Root {
        name: "channel_directory",
        what: "GET /api/v1/channels, negotiated ChannelDocument vector",
        fixtures: || vec![Fixture::success("both", both())],
        decode: |s, r, b| Ok(format!("{:#?}\n", client().cards(s, r, b)?)),
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[(
            "$.data[]",
            "Disjoint negotiated documents are checked as server types. Tests cover both negotiated tags and legacy untagged definitions.",
        )],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn forecast_root() -> Root {
    Root {
        name: "channel_forecast",
        what: "GET /api/v1/channels/{id}/forecast",
        fixtures: || vec![Fixture::success("personal", forecast())],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                client().decode_forecast(6, 50, s, r, b)?
            ))
        },
        enums: || {
            vec![
                (
                    "$.data.turns[].progress_policy",
                    unit_enum!(ChannelProgressPolicy, Ordinary, Independent),
                ),
                ("$.data.turns[].items[].media_id", super::media_ids()),
            ]
        },
        refused: &[
            ("$.data.turns[].items[].media_id", "Movie"),
            ("$.data.turns[].items[].media_id", "Series"),
            ("$.data.turns[].items[].media_id", "Season"),
        ],
        checked: &[STATUS],
        opaque: &[(
            "$.data.turns[].items[].canonical_media_key",
            "Provider key has its own discriminant and validity checks.",
        )],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn mode_root() -> Root {
    Root {
        name: "channel_mode",
        what: "GET /api/v1/channel-mode, negotiated mode",
        fixtures: || {
            vec![Fixture::success(
                "active",
                NegotiatedChannelModeResponse {
                    mode: mode(),
                    sessions: vec![ChannelSessionDocument::Finite(session())],
                },
            )]
        },
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                client().decode_mode(&id(0xd1).to_string(), s, r, b)?
            ))
        },
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[(
            "$.data.sessions[]",
            "A session can carry a finite or personal ticket. A mismatch cannot supply even a current media ID.",
        )],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn legacy_and_negotiated_shapes_do_not_mix() {
    let old = ChannelClient::decode(
        grant(),
        200,
        None,
        &bytes(&ChannelCapabilities::default()),
    )
    .unwrap();
    assert!(old.directory().query.is_empty());
    let legacy = bytes(&vec![finite()]);
    assert_eq!(old.cards(200, None, &legacy).unwrap().len(), 1);
    assert!(client().cards(200, None, &legacy).is_err());
    assert!(old.cards(200, None, &bytes(&both())).is_err());
    assert!(old.forecast(&id(5).to_string(), 1).is_err());
    assert!(old.following().is_err());
    let mut future = serde_json::to_value(caps()).unwrap();
    future["personal_channels"] =
        serde_json::json!({"version":2,"future":true});
    let limited =
        ChannelClient::decode(grant(), 200, None, &bytes(&future)).unwrap();
    assert!(!limited.support().personal);
    assert!(limited.support().collections);
}

#[test]
fn duplicate_or_foreign_programming_cannot_supply_an_open() {
    let client = client();
    let mut rows = both();
    rows.push(ChannelDocument::Finite(finite()));
    assert!(client.cards(200, None, &bytes(&rows)).is_err());
    let mut foreign = finite();
    foreign.preview.request.library_id = LibraryId(id(0xbb));
    let reply = bytes(&ChannelDocument::Finite(foreign));
    let view = client
        .decode_definition(&id(0xca1).to_string(), 200, None, &reply)
        .unwrap();
    assert!(view.card.unavailable && view.programme.is_empty());
    assert!(!format!("{view:?}").contains("Coast"));
    assert!(
        client
            .decode_definition(&id(0xca2).to_string(), 200, None, &reply)
            .is_err()
    );
}

#[test]
fn forecasts_require_current_authority_and_revision_and_are_bounded() {
    let client = client();
    let read = |v| client.decode_forecast(6, 1, 200, None, &bytes(&v));
    let mut row = forecast();
    assert_eq!(read(row.clone()).unwrap().programme.len(), 1);
    row.stale = true;
    assert!(read(row).unwrap().programme.is_empty());
    let edits: &[fn(&mut ChannelForecastV2)] = &[
        |f| f.policy_revision += 1,
        |f| f.corpus_revision += 1,
        |f| f.definition_revision += 1,
        |f| f.refresh_after_ms = 0,
        |f| f.turns[0].source_id = Uuid::nil(),
        |f| f.turns[0].items[0].media_id = MediaID::Movie(MovieID(id(9))),
        |f| f.turns.push(f.turns[0].clone()),
    ];
    for edit in edits {
        let mut row = forecast();
        edit(&mut row);
        assert!(read(row).is_err());
    }
}

#[test]
fn forecast_distinguishes_repeat_turns_and_reports_a_truncated_turn() {
    use crate::channels::ChannelTurnCoverage::{Complete, PreviewLimit, Short};
    // One source can recur, even with the same episode. A partial final
    // turn must not be presented as a complete one-title turn.
    let mut data = forecast();
    let mut later = data.turns[0].clone();
    later.preview_turn_key = "t2:next".into();
    later.partial = true;
    later.progress_policy = ChannelProgressPolicy::Independent;
    let repeated = data.turns[0].items[0].clone();
    data.turns[0].items.push(repeated);
    data.turns.push(later);
    let client = client();
    let rows = client
        .decode_forecast(6, 3, 200, None, &bytes(&data))
        .unwrap()
        .programme;
    let positions: Vec<_> = rows
        .iter()
        .map(|row| {
            let turn = row.turn.as_ref().unwrap();
            assert_eq!(turn.source_id, id(0xc01).to_string());
            (
                turn.number,
                turn.position,
                turn.count,
                turn.coverage,
                turn.independent,
            )
        })
        .collect();
    assert_eq!(
        positions,
        [
            (1, 1, 2, Complete, false),
            (1, 2, 2, Complete, false),
            (2, 1, 1, Short, true)
        ]
    );
    assert_ne!(rows[0].key, rows[1].key);
    assert_ne!(rows[1].key, rows[2].key);
    data.has_more = true;
    let capped = client
        .decode_forecast(6, 3, 200, None, &bytes(&data))
        .unwrap()
        .programme;
    assert_eq!(capped[2].turn.as_ref().unwrap().coverage, PreviewLimit);
    data.stale = true;
    assert!(
        client
            .decode_forecast(6, 3, 200, None, &bytes(&data))
            .unwrap()
            .programme
            .is_empty()
    );
}

#[test]
fn a_saved_ticket_must_match_its_occurrence() {
    let channel = id(0xca1).to_string();
    let client = client();
    let read = |v| {
        client.decode_session(
            &channel,
            200,
            None,
            &bytes(&ChannelSessionDocument::Finite(v)),
        )
    };
    assert_eq!(read(session()).unwrap().position_ms, 92_300);
    let mut row = session();
    row.ticket.as_mut().unwrap().occurrence_id = id(34);
    assert!(read(row).is_err());
    let mut row = session();
    row.cursor = 2;
    assert!(read(row).is_err());
}

#[test]
fn session_programme_keeps_retained_order_without_repeating_the_current_title()
{
    let client = client();
    let read = |v| {
        client.decode_session_programme(
            &base().id,
            200,
            None,
            &bytes(&ChannelSessionDocument::Finite(v)),
        )
    };
    let mut s = session();
    let mut also = s.lineup.entries[0].clone();
    also.occurrence_id = id(0x199);
    also.locked = true;
    s.lineup.entries.push(also);
    let view = read(s.clone()).unwrap();
    assert_eq!(view.current.unwrap().resume_ms, 92_300);
    assert!(!view.can_move_first);
    assert_eq!(view.remaining.len(), 1);
    assert!(view.remaining[0].locked);
    assert_eq!(view.remaining[0].key, id(0x199).to_string());
    s.has_started = false;
    s.status = ChannelSessionStatus::Paused;
    s.ticket = None;
    s.position_ms = 0;
    assert!(read(s.clone()).unwrap().can_move_first);
    s.cursor = 1;
    s.has_started = true;
    let after = read(s.clone()).unwrap();
    assert_eq!(after.current.unwrap().key, id(0x199).to_string());
    assert!(after.remaining.is_empty());
    s.channel_id = id(0x543);
    assert!(read(s).is_err());
}

#[test]
fn a_programming_source_is_never_flattened_into_the_visible_forecast() {
    let client = client();
    let read = |row| {
        client
            .decode_definition(
                &base().id,
                200,
                None,
                &bytes(&ChannelDocument::Finite(row)),
            )
            .unwrap()
    };
    let mut row = finite();
    let series = MediaID::Series(SeriesID(id(0x212)));
    row.preview.request.source = ChannelSource::Manual {
        media_ids: vec![series],
    };
    row.preview.request.policy.max_entries = 9;
    row.preview.entries[0].source_media_id = series;
    row.preview.entries[0].media_id = MediaID::Episode(EpisodeID(id(0x213)));
    let origin = read(row.clone()).lineup.unwrap();
    assert_eq!(
        origin.items,
        vec![crate::references::ContentId::from(series)]
    );
    assert_eq!(origin.limit, 9);
    row.preview.entries[0].locked = true;
    assert!(read(row.clone()).lineup.is_none());
    row.preview.entries[0].locked = false;
    row.preview.request.source = ChannelSource::Proposal {
        proposal_id: id(0x123),
    };
    assert!(read(row).lineup.is_none());
}

#[test]
fn saved_selections_reexpand_with_original_scope_and_required_sources() {
    let client = client();
    let mut row = finite();
    let mut active = base();
    active.revision = row.revision;
    let source = MediaID::Series(SeriesID(id(0x212)));
    row.preview.request.source = ChannelSource::Proposal {
        proposal_id: id(0x123),
    };
    row.preview.request.policy.max_entries = 4;
    row.preview.authoring_provenance =
        Some(serde_json::json!({"selection": "internal-metadata"}));
    row.preview.entries[0].media_id = MediaID::Episode(EpisodeID(id(0x213)));
    row.preview.entries[0].source_media_id = source;
    row.preview.entries[0].locked = true;

    let bytes_for =
        |row: &ChannelDefinition| bytes(&ChannelDocument::Finite(row.clone()));
    let (detail, saved) = client
        .decode_for_edit(&active.id, 200, None, &bytes_for(&row))
        .unwrap();
    assert!(detail.lineup.is_none());
    let saved = saved.unwrap();
    assert!(saved.authored());
    assert_eq!(saved.limit(), 4);
    let mut stale = grant();
    stale.policy_revision += 1;
    assert!(saved.preview(&stale, &active, "More").is_err());
    assert!(saved.preview(&grant(), &base(), "More").is_err());
    let draft = saved.preview(&grant(), &active, " More ").unwrap();
    let request = draft.request().unwrap();
    let body = request.body.unwrap();
    assert!(request.read_only);
    assert!(!String::from_utf8_lossy(&body).contains("internal-metadata"));
    assert!(!format!("{draft:?}").contains("internal-metadata"));
    let mut answer = row.preview.clone();
    answer.request.title = "More".into();
    assert_eq!(
        serde_json::from_slice::<ChannelPreviewRequest>(&body).unwrap(),
        answer.request
    );
    answer.preview_id = id(0x45);
    answer.entries[0].media_id = MediaID::Episode(EpisodeID(id(0xb0)));
    answer.entries[0].occurrence_id = id(0xb1);
    let confirmed = draft.confirm(200, None, &bytes(&answer)).unwrap();
    assert!(confirmed.view().programme[0].locked);
    let update = confirmed
        .save(&grant(), &id(7).to_string(), 1000)
        .unwrap()
        .request(&grant())
        .unwrap();
    let sent: UpdateChannelRequest =
        serde_json::from_slice(&update.body.unwrap()).unwrap();
    assert_eq!(sent.expected_revision, active.revision);
    assert_eq!(sent.preview_id, answer.preview_id);
    for variant in 0..6 {
        let mut changed = answer.clone();
        match variant {
            0 => changed.entries.clear(),
            1 => changed.entries[0].locked = false,
            2 => changed.authoring_provenance = None,
            3 => changed.request.policy.max_entries = 3,
            4 => {
                changed.entries[0].source_media_id =
                    MediaID::Series(SeriesID(id(49)))
            }
            _ => {
                let mut extra = changed.entries[0].clone();
                extra.occurrence_id = id(0xace);
                extra.locked = false;
                changed.entries.push(extra);
            }
        }
        assert!(draft.confirm(200, None, &bytes(&changed)).is_err());
    }
    let mut limited = caps();
    limited.proposal_authoring = false;
    let ordinary =
        ChannelClient::decode(grant(), 200, None, &bytes(&limited)).unwrap();
    assert!(
        ordinary
            .decode_for_edit(&active.id, 200, None, &bytes_for(&row))
            .unwrap()
            .1
            .is_none()
    );
    row.archived = true;
    assert!(
        client
            .decode_for_edit(&active.id, 200, None, &bytes_for(&row))
            .unwrap()
            .1
            .is_none()
    );
    row.archived = false;
    row.preview.request.library_id = LibraryId(id(1234));
    let (hidden, saved) = client
        .decode_for_edit(&active.id, 200, None, &bytes_for(&row))
        .unwrap();
    assert!(hidden.card.unavailable && saved.is_none());
}

#[test]
fn advanced_filters_are_reused_intact_and_unknown_extensions_stay_read_only() {
    use ferrex_api_types::api::types::collections::DynamicCollectionRule;

    let client = client();
    let mut row = finite();
    let mut rule = DynamicCollectionRule::default();
    rule.limit.max_items = Some(4);
    row.preview.request.source = ChannelSource::Filter { rule: rule.clone() };
    let mut active = base();
    active.revision = row.revision;
    let encoded = bytes(&ChannelDocument::Finite(row.clone()));
    let (detail, source) = client
        .decode_for_edit(&active.id, 200, None, &encoded)
        .unwrap();
    assert!(detail.lineup.is_none());
    let source = source.unwrap();
    assert!(!source.authored());
    let draft = source.preview(&grant(), &active, "Coast").unwrap();
    let answer = bytes(&row.preview);
    assert!(draft.confirm(200, None, &answer).is_ok());
    let mut changed: serde_json::Value =
        serde_json::from_slice(&answer).unwrap();
    changed["data"]["request"]["source"]["rule"]["new_constraint"] =
        true.into();
    assert!(
        draft
            .confirm(200, None, &serde_json::to_vec(&changed).unwrap())
            .is_err()
    );

    for max in [Some(4), None] {
        rule.limit.max_items = max;
        row.preview.request.source =
            ChannelSource::Filter { rule: rule.clone() };
        let doc = bytes(&ChannelDocument::Finite(row.clone()));
        let mut other: serde_json::Value =
            serde_json::from_slice(&doc).unwrap();
        other["data"]["definition"]["preview"]["request"]["source"]["rule"]["new_constraint"] =
            true.into();
        let (detail, saved) = client
            .decode_for_edit(
                &active.id,
                200,
                None,
                &serde_json::to_vec(&other).unwrap(),
            )
            .unwrap();
        assert_eq!(detail.programme.len(), 1);
        assert!(detail.lineup.is_none() && saved.is_none());
    }
}

fn base() -> crate::channels::ChannelBase {
    crate::channels::ChannelBase {
        id: id(0xca1).to_string(),
        kind: crate::channels::ChannelKind::Finite,
        revision: 3,
    }
}

fn route() -> crate::references::ContentRoute {
    crate::references::ContentRoute {
        item: MediaID::Movie(MovieID(id(0x110))).into(),
        library_id: id(0xa1).to_string(),
        series_id: None,
        season_id: None,
    }
}

pub(super) fn preview_root() -> Root {
    Root {
        name: "channel_preview",
        what: "POST /api/v1/channels/preview, manual programming",
        fixtures: || vec![Fixture::success("manual", finite().preview)],
        decode: |s, r, b| {
            let result = client()
                .manual("Coast", &[route()], 50, Some(base()))
                .unwrap()
                .confirm(s, r, b)?;
            Ok(format!("{:#?}\n", result.view()))
        },
        enums: || {
            vec![
                ("$.data.entries[].media_id", super::media_ids()),
                ("$.data.entries[].source_media_id", super::media_ids()),
            ]
        },
        refused: &[
            ("$.data.entries[].media_id", "Series"),
            ("$.data.entries[].media_id", "Episode"),
            ("$.data.entries[].media_id", "Season"),
            ("$.data.entries[].source_media_id", "Series"),
            ("$.data.entries[].source_media_id", "Season"),
            ("$.data.entries[].source_media_id", "Episode"),
        ],
        checked: &[STATUS],
        opaque: &[(
            "$.data.request",
            "The entire echoed request must match the exact input to its typed preview.",
        )],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn finite_preview_deadline_and_revision_are_bound_before_saving() {
    let draft = client()
        .manual(" Coast ", &[route()], 50, Some(base()))
        .unwrap();
    assert!(draft.request().unwrap().query.is_empty());
    let mut messages = finite().preview;
    messages.warnings = vec![
        "Private title is unavailable and was omitted.".into(),
        "More private text is unavailable and was omitted.".into(),
        "Lineup was limited to the requested size.".into(),
        "Unknown server warning containing a private name.".into(),
    ];
    let display = draft.confirm(200, None, &bytes(&messages)).unwrap().view();
    use crate::channels::ChannelReviewNotice;
    assert_eq!(display.warning_count, 4);
    assert_eq!(
        display.notices,
        [
            ChannelReviewNotice::Omitted,
            ChannelReviewNotice::Limited,
            ChannelReviewNotice::Other
        ]
    );
    let verified = draft.confirm(200, None, &bytes(&finite().preview)).unwrap();
    let expires = verified.view().expires_ms;
    assert_eq!(expires, 1_700_000_000_000);
    let op = id(1).to_string();
    assert!(verified.save(&grant(), &op, expires).is_err());
    let mutation = verified.save(&grant(), &op, expires - 1).unwrap();
    let request = mutation.request(&grant()).unwrap();
    assert!(!request.read_only);
    assert_eq!(request.method, crate::feature::FeatureMethod::Put);
    let body: UpdateChannelRequest =
        serde_json::from_slice(&request.body.unwrap()).unwrap();
    assert_eq!(body.command_id, id(1));
    assert_eq!(body.expected_revision, 3);
    assert_eq!(body.preview_id, id(0xca0));
    let mut stale = grant();
    stale.corpus_revision += 1;
    assert!(mutation.request(&stale).is_err());
    let confirm =
        |row| mutation.decode(200, None, &bytes(&ChannelDocument::Finite(row)));
    assert_eq!(confirm(finite()).unwrap().revision, 4);
    for change in [0, 1, 2] {
        let mut other = finite();
        match change {
            0 => other.id = id(1),
            1 => other.preview.preview_id = id(1),
            _ => other.revision = 3,
        }
        assert!(confirm(other).is_err());
    }
    let mut other = finite().preview;
    other.request.policy.max_entries = 10;
    assert!(draft.confirm(200, None, &bytes(&other)).is_err());
    let mut foreign = route();
    foreign.library_id = id(9).to_string();
    assert!(client().manual("Coast", &[foreign], 50, None).is_err());
    let mut season = route();
    season.item.kind = crate::references::ContentKind::Season;
    assert!(client().manual("Coast", &[season], 50, None).is_err());
    assert!(
        client()
            .manual(&"💬".repeat(51), &[route()], 50, None)
            .is_err()
    );
}

#[test]
fn archive_is_revisioned_but_never_replayed() {
    let command = client().archive(base(), true).unwrap();
    assert!(command.operation().is_none());
    let request = command.request(&grant()).unwrap();
    assert!(!request.read_only);
    let submitted: ArchiveChannelRequest =
        serde_json::from_slice(&request.body.unwrap()).unwrap();
    assert_eq!(submitted.expected_revision, 3);
    assert!(submitted.archived);
    let acknowledge = |channel_id, revision, archived| {
        command.decode(
            200,
            None,
            &bytes(&CollectionChannelArchiveReceipt {
                channel_id,
                revision,
                archived,
            }),
        )
    };
    assert!(acknowledge(id(0xca1), 4, true).unwrap().archived);
    assert!(acknowledge(id(0xca1), 3, true).is_err());
    assert!(acknowledge(id(1), 4, true).is_err());
    assert!(acknowledge(id(0xca1), 4, false).is_err());
    let legacy = ChannelClient::decode(
        grant(),
        200,
        None,
        &bytes(&ChannelCapabilities::default()),
    )
    .unwrap();
    let legacy = legacy.archive(base(), true).unwrap();
    let mut row = finite();
    row.archived = true;
    assert!(legacy.decode(200, None, &bytes(&row)).unwrap().archived);
    assert!(command.decode(200, None, &bytes(&row)).is_err());
}

#[test]
fn follow_validates_the_canonical_series_but_accepts_a_retained_alias() {
    let item = MediaID::Series(SeriesID(id(0x209))).into();
    let follow = client().follow(&id(0xabc).to_string(), &item, 400).unwrap();
    let answer = |series_id| FollowChannelResponse {
        channel: personal(),
        source_id: id(0xc01),
        canonical_series_key: CanonicalSeriesKey {
            provider: CanonicalProvider::Tmdb,
            series_id,
        },
        already_member: true,
    };
    assert!(
        follow
            .decode(200, None, &bytes(&answer(400)))
            .unwrap()
            .already_following
    );
    assert!(follow.decode(200, None, &bytes(&answer(401))).is_err());
    let mut other = answer(400);
    other.channel.sources[0].progress_policy =
        ChannelProgressPolicy::Independent;
    assert!(follow.decode(200, None, &bytes(&other)).is_err());
    let member = |key| FollowingMember {
        channel_id: personal().id,
        source_id: id(key),
        canonical_series_key: answer(400).canonical_series_key,
    };
    let read = |a, b| {
        client().decode_following(
            200,
            None,
            &bytes(&FollowingResponse {
                members: vec![member(a), member(b)],
            }),
        )
    };
    assert_eq!(read(1, 2).unwrap().len(), 2);
    assert!(read(1, 1).is_err());
}

#[test]
fn a_personal_preview_uses_milliseconds_and_requires_matching_policies_and_sources()
 {
    use crate::channels::{ChannelBase, ChannelKind, ChannelSchedule};
    let row = personal();
    let base = ChannelBase {
        id: row.id.to_string(),
        kind: ChannelKind::Personal,
        revision: 5,
    };
    let schedule = ChannelSchedule::from(&row);
    let draft = client()
        .personal(&row.title, &schedule, Some(base))
        .unwrap();
    let request: PersonalChannelPreviewRequest =
        serde_json::from_slice(&draft.request().unwrap().body.unwrap())
            .unwrap();
    let answer = PersonalChannelPreviewV2 {
        schema_version: 2,
        preview_id: id(1),
        expires_at: 1_700_000_000_000,
        content_hash: "opaque".into(),
        channel_id: Some(row.id),
        expected_definition_revision: Some(5),
        draft: request.draft,
        source_evidence: vec![SourceEvidence {
            source_id: id(0xc01),
            source_revision: 1,
            programming_hash: "opaque".into(),
            policy_revision: 7,
            corpus_revision: 11,
            collection_evidence: None,
            canonical_series_key: Some(CanonicalSeriesKey {
                provider: CanonicalProvider::Tmdb,
                series_id: 400,
            }),
            complete: true,
            evaluated_at: 0,
        }],
        initialization: vec![],
        forecast: forecast(),
        warnings: vec![],
    };
    let confirm =
        |v: &PersonalChannelPreviewV2| draft.confirm(200, None, &bytes(v));
    let preview = confirm(&answer).unwrap();
    assert_eq!(preview.view().expires_ms, answer.expires_at);
    let mut messages = answer.clone();
    let notice = SourceNotice {
        source_id: id(0xc01),
        state: SourceReadiness::Waiting,
        code: "waiting".into(),
        message: "Private title".into(),
    };
    messages.warnings.push(notice.clone());
    messages.forecast.notices.push(notice);
    assert_eq!(
        confirm(&messages).unwrap().view().notices,
        [crate::channels::ChannelReviewNotice::Waiting {
            source: id(0xc01).to_string()
        }]
    );
    messages.warnings[0].source_id = id(2);
    assert!(confirm(&messages).is_err());
    let command = preview
        .save(&grant(), &id(4).to_string(), answer.expires_at - 1)
        .unwrap();
    assert_eq!(
        command
            .decode(200, None, &bytes(&ChannelDocument::Personal(row)))
            .unwrap()
            .revision,
        6
    );
    let mut bad = answer.clone();
    bad.source_evidence[0].complete = false;
    assert!(confirm(&bad).is_err());
    let mut bad = answer.clone();
    bad.source_evidence.clear();
    assert!(confirm(&bad).is_err());
    let mut bad = answer.clone();
    bad.source_evidence[0].source_id = id(10);
    assert!(confirm(&bad).is_err());
    let mut bad = answer.clone();
    bad.forecast.turns[0].source_id = id(10);
    assert!(confirm(&bad).is_err());
    let mut bad = answer;
    bad.expected_definition_revision = None;
    assert!(confirm(&bad).is_err());
    let mut invalid = schedule;
    invalid.sources[0].repeat_when_caught_up = true;
    assert!(client().personal("Coast", &invalid, None).is_err());
}
fn reference() -> crate::references::ReferenceRequest {
    let key = MediaID::Series(SeriesID(id(0x201)));
    crate::references::ReferenceRequest::new(
        grant(),
        &id(0xbeef).to_string(),
        &[key.into()],
    )
    .unwrap()
}

fn series_reference()->ferrex_api_types::api::types::media_references::ResolveMediaReferencesResponse{
    use ferrex_api_types::api::types::media_references::{
        MediaReferenceAuthority, ResolveMediaReferencesResponse,
        ResolvedMediaReference,
    };
    ResolveMediaReferencesResponse {
        schema_version: 1,
        request_id: id(0xbeef),
        authority: MediaReferenceAuthority {
            account_id: id(0xacc),
            server_id: id(0x5e),
            policy_revision: 7,
            corpus_revision: 11,
        },
        items: vec![ResolvedMediaReference {
            media_id: MediaID::Series(SeriesID(id(0x201))),
            library_id: Some(LibraryId(id(0xa2))),
            reference: Some(super::search::series()),
        }],
    }
}

pub(super) fn series_root() -> Root {
    Root {
        name: "series_reference",
        what: "POST /api/v1/media/references:resolve, provider-bound channel follow target",
        fixtures: || vec![Fixture::success("follow", series_reference())],
        decode: |s, r, b| {
            Ok(format!("{:#?}\n", reference().decode_series(400, s, r, b)?))
        },
        enums: || vec![("$.data.items[].media_id", super::media_ids())],
        refused: &[
            ("$.data.items[].media_id", "Movie"),
            ("$.data.items[].media_id", "Season"),
            ("$.data.items[].media_id", "Episode"),
        ],
        checked: &[STATUS],
        opaque: &[(
            "$.data.items[].reference",
            "Only the matched local series and expected TMDB identity can authorize following.",
        )],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn follow_cannot_silently_retarget_a_rematched_series() {
    let body = bytes(&series_reference());
    let read = reference();
    assert!(read.decode_series(400, 200, None, &body).unwrap().is_some());
    assert!(read.decode_series(401, 200, None, &body).is_err());
    assert!(read.decode_series(0, 200, None, &body).is_err());
    let mut missing = series_reference();
    missing.items[0].reference = None;
    missing.items[0].library_id = None;
    assert!(
        read.decode_series(400, 200, None, &bytes(&missing))
            .unwrap()
            .is_none()
    );
}
