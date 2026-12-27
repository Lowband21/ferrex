//! Accepted APBio checkpoint; not a provider result or real media availability.
use super::super::*;
use ferrex_core::api::types::collections::GetCollectionDetailRequest;
use ferrex_core::{
    api::types::channels::*,
    application::channels::{
        channel_content_hash, channel_lineup_hash, new_channel_session,
    },
};
use ferrex_player_ui::domains::ui::channels::ChannelDraft;
use ferrex_player_ui::infra::{
    preset_stubs::{TestApiService, api::ChannelAcceptanceConfig},
    services::api::ApiService,
};

const STORY: &str = include_str!(
    "../../../../../../design/fixtures/channel-acceptance-001.json"
);

fn identity(n: u128) -> Uuid {
    Uuid::from_u128(0x6368616e_6163_7000_8000_000000000000 + n)
}

pub(crate) fn acceptance_media_id(key: &str) -> MediaID {
    match key {
        "lego-movie" => collection_continuation::media_id("movie-09"),
        "arcane-s01e01" => MediaID::Episode(EpisodeID(identity(101))),
        "arcane-s01e02" => MediaID::Episode(EpisodeID(identity(102))),
        "blood-zeus-s01e01" => MediaID::Episode(EpisodeID(identity(103))),
        "apbio-s01e01" => MediaID::Episode(EpisodeID(identity(104))),
        _ => panic!("Not in the accepted channel program: {key}"),
    }
}

fn hash(preview: &mut ChannelPreview) {
    preview.content_hash = channel_content_hash(&serde_json::json!({
        "schema_version": CHANNEL_SCHEMA_VERSION,
        "request": preview.request,
        "lineup_hash": channel_lineup_hash(&preview.entries).unwrap(),
        "authoring_provenance": preview.authoring_provenance,
    }))
    .unwrap();
}

/// Build the same production channel draft/API authority for Save and decoder
/// gates. Callers may change only the isolated stream URL/ticket afterward.
pub(crate) fn acceptance_fixture(
    config: &AppConfig,
) -> (State, Arc<TestApiService>) {
    // Isolated renderer tests can also cover cold artwork caches. Production
    // presets and explicit studies still require their real poster files.
    let cached_posters = !cfg!(test)
        || std::env::var_os("FERREX_CHANNEL_TEST_COLD_POSTERS").is_none();
    acceptance_fixture_with_posters(config, cached_posters)
}

pub(crate) fn acceptance_fixture_with_posters(
    config: &AppConfig,
    cached_posters: bool,
) -> (State, Arc<TestApiService>) {
    let (mut state, api) =
        collection_continuation::fixture_with_posters(config, cached_posters);
    // The TestApiService user is the authority for this isolated API. Use that
    // exact identity in the already-authenticated preset, rather than a second
    // random synthetic owner that only happens to have the same display name.
    let user =
        iced::futures::executor::block_on(api.fetch_current_user()).unwrap();
    let owner = user.id;
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .expect("fixture permissions")
        .user_id = owner;
    let mut grant = state
        .content_access
        .as_deref()
        .cloned()
        .expect("isolated fixture grant");
    grant.account_id = owner;
    state.content_access = Some(
        ferrex_player_ui::infra::preset_stubs::api::access_receipt(grant),
    );
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    api.set_content_access_snapshot(state.content_access.as_deref().cloned());
    ferrex_player_ui::connection::testing::bind(&mut state);
    // The collection seed belonged to the previous fixture account. Retain
    // its populated catalogue under the verified channel owner so the next
    // startup tick doesn't return the review to Home.
    ferrex_player_ui::testing::preloaded_catalogue(&mut state);
    let device_id = iced::futures::executor::block_on(
        state.domains.auth.state.auth_service.current_device_id(),
    )
    .unwrap();
    let story: serde_json::Value = serde_json::from_str(STORY).unwrap();
    assert_eq!(story["revision"], "channel-acceptance-001");
    let catalog = collection_continuation::session();
    let collection_id = collection_continuation::collection_id();
    let mut detail =
        iced::futures::executor::block_on(api.get_collection_detail(
            collection_id,
            GetCollectionDetailRequest::default(),
        ))
        .unwrap()
        .collection;
    let members = [
        "movie-09",
        "series-04",
        "series-08",
        "series-12",
        "series-07",
        "series-11",
        "series-03",
        "movie-02",
    ]
    .iter()
    .enumerate()
    .map(|(index, reference)| {
        let id = collection_continuation::media_id(reference);
        CollectionMember::new(
            id,
            catalog.work(id).unwrap().title.clone(),
            index as u32,
        )
    })
    .collect::<Vec<_>>();
    assert_eq!(
        members.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(),
        story["context"]["source_collection"]["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>()
    );
    detail.items_preview = members.clone();
    detail.summary.item_count = 8;
    detail.summary.materialization.item_count = 8;
    api.upsert_collection(detail.clone(), members.clone());
    if let TabState::Collections(tab) =
        state.tab_manager.get_or_create_tab(TabId::Collections)
    {
        tab.mark_loaded(
            vec![detail.summary.clone()],
            CollectionPageInfo {
                next_cursor: None,
                limit: 50,
                total: 1,
            },
        );
        tab.mark_detail_loaded(detail.clone());
        tab.mark_items_loaded(
            collection_id,
            members,
            CollectionPageInfo {
                next_cursor: None,
                limit: 50,
                total: 8,
            },
            detail.summary.materialization,
            false,
        );
    }
    // Replace only the accepted series' child bundles. Episode identity/part
    // labels are authored here; no supplied episode plot/date/runtime is implied.
    for (series_ref, keys) in [
        ("series-04", vec!["arcane-s01e01", "arcane-s01e02"]),
        ("series-08", vec!["blood-zeus-s01e01"]),
        ("series-03", vec!["apbio-s01e01"]),
    ] {
        let MediaID::Series(series_id) =
            collection_continuation::media_id(series_ref)
        else {
            unreachable!()
        };
        let Media::Series(series) = state
            .domains
            .library
            .state
            .repo_accessor
            .get(&series_id)
            .unwrap()
        else {
            unreachable!()
        };
        let season_id = SeasonID(identity(
            200 + series_ref
                .split_once('-')
                .unwrap()
                .1
                .parse::<u128>()
                .unwrap(),
        ));
        let mut season = seeded_season(
            300,
            series.library_id,
            series_id,
            series.tmdb_id,
            1,
            keys.len() as u16,
            "Authored fixture season; no episode metadata was supplied.",
            "",
            "#7E7855",
        );
        season.id = season_id;
        season.details.name = "Authored fixture season".into();
        season.details.runtime = None;
        season.details.air_date = None;
        season.details.primary_poster_iid = series.details.primary_poster_iid;
        season.details.poster_path = None;
        let episodes = keys.iter().enumerate().map(|(index, key)| {
            let mut episode = seeded_episode(300 + index, series.library_id, series_id, season_id, series.tmdb_id, 1, (index + 1) as u16);
            let MediaID::Episode(id) = acceptance_media_id(key) else { unreachable!() };
            episode.id = id;
            episode.file.id = identity(500 + if *key == "arcane-s01e01" { 1 } else if *key == "arcane-s01e02" { 2 } else if *key == "blood-zeus-s01e01" { 3 } else { 4 });
            episode.file.media_id = MediaID::Episode(id);
            episode.file.path = PathBuf::from(format!("/isolated-channel-acceptance/{key}.mp4"));
            episode.details.name = format!("{} · authored fixture", story["media"][key]["part"].as_str().unwrap());
            episode.details.overview = Some("Authored episode identity for this isolated study. No episode plot is asserted.".into());
            episode.details.runtime = None;
            episode.details.air_date = None;
            episode.details.production_code = None;
            episode.details.vote_average = None;
            episode.details.vote_count = None;
            episode.details.primary_still_iid = None;
            episode.details.still_path = None;
            episode.endpoint = EpisodeURL::from(format!("/isolated-channel-acceptance/episodes/{id}"));
            episode
        }).collect();
        let bundle = SeriesBundleResponse {
            library_id: series.library_id,
            series_id,
            series: *series,
            seasons: vec![season],
            episodes,
        };
        state
            .domains
            .library
            .state
            .repo_accessor
            .install_series_bundle(
                bundle.library_id,
                series_id,
                to_bytes::<RkyvError>(&bundle).unwrap(),
            )
            .unwrap();
    }
    let entries = story["context"]["working_order"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(index, key)| {
            let key = key.as_str().unwrap();
            let media = &story["media"][key];
            let id = acceptance_media_id(key);
            ChannelEntry {
                occurrence_id: identity(300 + index as u128),
                media_id: id,
                title: if index == 0 {
                    media["title"].as_str().unwrap().into()
                } else {
                    format!(
                        "{} · {}",
                        media["title"].as_str().unwrap(),
                        media["part"].as_str().unwrap()
                    )
                },
                duration_ms: media["runtime_minutes"]
                    .as_u64()
                    .map(|n| n * 60_000),
                resume_position_ms: 0,
                source_media_id: id,
                locked: false,
            }
        })
        .collect::<Vec<_>>();
    let mut preview = ChannelPreview {
        collection_source: None,
        preview_id: identity(1),
        schema_version: CHANNEL_SCHEMA_VERSION,
        expires_at: Utc::now().timestamp() + 1800,
        content_hash: String::new(),
        request: ChannelPreviewRequest {
            title: "Strange company".into(),
            library_id: seed_library_id(0),
            additional_library_ids: vec![seed_library_id(1)],
            source: ChannelSource::Manual {
                media_ids: entries.iter().map(|e| e.media_id).collect(),
            },
            policy: ChannelPolicy::default(),
        },
        entries,
        warnings: vec![],
        authoring_provenance: None,
    };
    hash(&mut preview);
    // Real playback can request a reference after startup prunes the initial
    // cache. Give that read the same authorized files as the review.
    api.set_media_reference_fixture(
        preview
            .entries
            .iter()
            .map(|entry| {
                state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&entry.media_id)
                    .expect("accepted programme is in the fixture library")
            })
            .collect(),
    );
    let mut guide_preview = preview.clone();
    guide_preview.preview_id = identity(2);
    guide_preview.request.title = "Everyday detours".into();
    let contractor = collection_continuation::media_id("movie-02");
    let work = catalog.work(contractor).unwrap();
    guide_preview.entries = vec![ChannelEntry {
        occurrence_id: identity(400),
        media_id: contractor,
        title: work.title.clone(),
        duration_ms: work.runtime_minutes.map(|n| n as u64 * 60_000),
        resume_position_ms: 0,
        source_media_id: contractor,
        locked: false,
    }];
    guide_preview.request.source = ChannelSource::Manual {
        media_ids: guide_preview.entries.iter().map(|e| e.media_id).collect(),
    };
    hash(&mut guide_preview);
    let guide = ChannelDefinition {
        collection_source_state: None,
        id: identity(3),
        schema_version: CHANNEL_SCHEMA_VERSION,
        revision: 1,
        preview: guide_preview,
        archived: false,
    };
    let mut guide_session = new_channel_session(&guide);
    guide_session.has_started = true;
    guide_session.position_ms = 190_000;
    let mode = ChannelModeResponse {
        mode: ChannelMode::default(),
        sessions: vec![guide_session],
    };
    api.set_channel_acceptance_fixture(ChannelAcceptanceConfig {
        owner_id: owner,
        device_id,
        accepted_preview: preview.clone(),
        definitions: vec![guide.clone()],
        mode: mode.clone(),
    })
    .unwrap();
    state.domains.ui.state.view = ViewState::Channels;
    let s = &mut state.domains.ui.state.channels;
    s.open_lineup();
    s.epoch = identity(10);
    s.device_id = device_id;
    s.server_url = Some(state.server_url.clone());
    s.available = true;
    s.mode = mode;
    s.definitions = vec![guide];
    s.selected = None;
    s.draft = Some(ChannelDraft {
        item_libraries: Default::default(),
        editing: None,
        title: preview.request.title.clone(),
        library_id: preview.request.library_id,
        additional_library_ids: preview.request.additional_library_ids.clone(),
        manual: true,
        items: preview
            .entries
            .iter()
            .map(|e| (e.media_id, e.title.clone()))
            .collect(),
        genre: String::new(),
        max_runtime: String::new(),
        filter_title: String::new(),
        policy: preview.request.policy.clone(),
        original_source: None,
    });
    s.preview = Some(preview);
    s.save_command_id = Some(identity(20));
    s.text_probe_fixture = true;
    // Fixture provenance belongs in the capture/evidence record. Product copy
    // must match the production review, not narrate the test harness.
    s.preview_notice = None;
    (state, api)
}
