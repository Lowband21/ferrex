//! Synthetic state for the real desktop channel view. Legacy presets do not
//! exercise server preview/save routes, persist sessions, or start playback.
//! The Upcoming preset alone enables in-memory ApplyUpcoming via the core
//! transition function; it rejects playback commands and makes no network calls.
//! The separate acceptance fixture opts into memory-only authoring/runtime API
//! authority with real work metadata and explicitly synthetic episode/file IDs.
mod acceptance;
mod guide;
use super::*;
pub(crate) use acceptance::acceptance_fixture;
#[cfg(test)]
pub(crate) use acceptance::{
    acceptance_fixture_with_posters, acceptance_media_id,
};
use ferrex_core::api::types::channels::{
    CHANNEL_SCHEMA_VERSION, ChannelDefinition, ChannelEntry, ChannelLineup,
    ChannelPolicy, ChannelPreview, ChannelPreviewRequest, ChannelSession,
    ChannelSessionStatus, ChannelSource,
};
use ferrex_player_ui::domains::ui::channels::ChannelDraft;

/// Supply the same catalog as the desktop guide preset after returning
/// from settings. The offline API has no personal channel read endpoint.
#[cfg(test)]
pub(crate) fn refresh_builder_guide(state: &mut State) {
    state.domains.ui.state.channels.personal.channels.clear();
    guide::seed(state, PlayerScenario::DesktopChannelsBrowse);
    state.domains.ui.state.channels.personal.builder_available = true;
}

fn id(index: u128) -> Uuid {
    Uuid::from_u128(0x64910000000000000000000000000000 + index)
}

pub(super) fn state(config: &AppConfig, scenario: PlayerScenario) -> State {
    let creating = scenario == PlayerScenario::TenFootChannelsCreate;
    let (mut state, scenario) = match scenario {
        PlayerScenario::TenFootChannelsCreate
        | PlayerScenario::TenFootChannelsBrowse => (
            tenfoot_home_state(config),
            PlayerScenario::DesktopChannelsBrowse,
        ),
        PlayerScenario::TenFootChannelsTurn => (
            tenfoot_home_state(config),
            PlayerScenario::DesktopChannelsTurn,
        ),
        PlayerScenario::TenFootChannelsLineup => (
            tenfoot_home_state(config),
            PlayerScenario::DesktopChannelsManage,
        ),
        other => (desktop_library_home_state(config), other),
    };
    state.domains.ui.state.view = ViewState::Channels;

    // Reuse the generated media catalogue: all IDs refer to synthetic records.
    let mut entries = vec![
        entry(0, MediaID::Movie(seed_movie_id(0)), "Aurora Transit", 121),
        entry(
            1,
            MediaID::Episode(seed_episode_id(0)),
            "Signal Grove · S01E01 · The Broadcast Cipher, Part 1",
            47,
        ),
        entry(2, MediaID::Movie(seed_movie_id(1)), "Copper Harbor", 104),
    ];
    if scenario == PlayerScenario::DesktopChannelsUpcoming {
        entries.push(entry(
            3,
            MediaID::Episode(seed_episode_id(1)),
            "Signal Grove · S01E02 · The Broadcast Cipher, Part 2",
            48,
        ));
        entries.push(entry(
            4,
            MediaID::Episode(seed_episode_id(2)),
            "Signal Grove · S01E03 · The Broadcast Cipher, Part 3",
            49,
        ));
        // Membership is protected; order is still the viewer's decision.
        entries[3].locked = true;
    }
    let request = ChannelPreviewRequest {
        title: "A little escape".into(),
        library_id: seed_library_id(0),
        additional_library_ids: vec![seed_library_id(1)],
        source: ChannelSource::Manual {
            media_ids: entries.iter().map(|entry| entry.media_id).collect(),
        },
        policy: ChannelPolicy::default(),
    };
    let preview = ChannelPreview {
        collection_source: None,
        preview_id: id(10),
        schema_version: CHANNEL_SCHEMA_VERSION,
        expires_at: 1_900_000_000,
        content_hash: "synthetic-channel-preview-not-a-server-hash".into(),
        request,
        entries,
        warnings: vec![],
        authoring_provenance: None,
    };
    let mut paused_preview = preview.clone();
    paused_preview.preview_id = id(11);
    paused_preview.request.title = "After hours".into();
    let s = &mut state.domains.ui.state.channels;
    s.epoch = id(20);
    s.device_id = id(21);
    s.server_url = Some(state.server_url.clone());
    s.available = true;
    s.collection_supported = true;
    s.definitions = vec![
        ChannelDefinition {
            collection_source_state: None,
            id: id(1),
            schema_version: CHANNEL_SCHEMA_VERSION,
            revision: 1,
            preview: preview.clone(),
            archived: false,
        },
        ChannelDefinition {
            collection_source_state: None,
            id: id(2),
            schema_version: CHANNEL_SCHEMA_VERSION,
            revision: 1,
            preview: paused_preview.clone(),
            archived: false,
        },
    ];
    s.mode.sessions.push(ChannelSession {
        id: id(30),
        channel_id: id(2),
        revision: 2,
        lineup: ChannelLineup {
            id: id(31),
            definition_revision: 1,
            content_hash: paused_preview.content_hash.clone(),
            entries: paused_preview.entries,
        },
        cursor: 0,
        has_started: true,
        position_ms: 420_000,
        duration_ms: Some(121 * 60_000),
        status: ChannelSessionStatus::Paused,
        ticket: None,
        last_engine_generation: None,
        last_event_sequence: None,
    });
    // No active mode or playback ticket: even Manage only displays saved state.
    s.selected = Some(
        if matches!(
            scenario,
            PlayerScenario::DesktopChannelsManage
                | PlayerScenario::DesktopChannelsUpcoming
        ) {
            id(2)
        } else {
            id(1)
        },
    );
    if scenario == PlayerScenario::DesktopChannelsUpcoming {
        s.text_probe_fixture = true;
        let api = ferrex_player_ui::infra::preset_stubs::TestApiService::new(
            "http://127.0.0.1:9",
        );
        api.set_content_access_snapshot(
            state.content_access.as_deref().cloned(),
        );
        api.set_all_library_indices_fixture(catalog_indices::response(
            state.content_access.as_ref().unwrap(),
        ));
        api.set_channel_fixture(s.definitions.clone(), s.mode.clone())
            .expect("valid isolated channel fixture");
        state.api_service = Arc::new(api);
        s.preview_notice = None;
    }
    if matches!(
        scenario,
        PlayerScenario::DesktopChannelsCreate
            | PlayerScenario::DesktopChannelsPreview
    ) {
        s.draft = Some(ChannelDraft {
            item_libraries: Default::default(),
            editing: None,
            title: preview.request.title.clone(),
            library_id: preview.request.library_id,
            additional_library_ids: preview
                .request
                .additional_library_ids
                .clone(),
            manual: true,
            items: preview
                .entries
                .iter()
                .map(|entry| (entry.media_id, entry.title.clone()))
                .collect(),
            genre: String::new(),
            max_runtime: String::new(),
            filter_title: String::new(),
            policy: preview.request.policy.clone(),
            original_source: None,
        });
        if scenario == PlayerScenario::DesktopChannelsCreate {
            s.picker_query = "Signal".into();
            s.picker_results.push(CollectionPickerItem {
                media_id: MediaID::Episode(seed_episode_id(1)),
                title: "Signal Grove · S01E02 · The Broadcast Cipher, Part 2"
                    .into(),
                subtitle: Some("Episode · 48 min".into()),
                media_kind: CollectionMediaKind::Episode,
                library_id: Some(seed_library_id(1)),
            });
        } else {
            s.preview = Some(preview);
            s.save_command_id = Some(id(40));
        }
    }
    if matches!(
        scenario,
        PlayerScenario::DesktopChannelsBrowse
            | PlayerScenario::DesktopChannelsTurn
            | PlayerScenario::DesktopChannelsSchedule
    ) {
        guide::seed(&mut state, scenario);
        state.domains.ui.state.channels.personal.guide.creating = creating;
    } else {
        s.open_lineup();
    }
    state
}

fn entry(
    index: u128,
    media_id: MediaID,
    title: &str,
    minutes: u64,
) -> ChannelEntry {
    ChannelEntry {
        occurrence_id: id(100 + index),
        media_id,
        title: title.into(),
        duration_ms: Some(minutes * 60_000),
        resume_position_ms: 0,
        source_media_id: media_id,
        locked: false,
    }
}
