use super::{
    CardStatus, Message, Prepared, Status, action, card, card_status, data,
    demand, entries, reconcile, retry, status, update,
};
use crate::domains::ui::{
    channels::{self as channel_owner, authoring::personal},
    home_rows::{ChannelAction, ChannelKey, ChannelKind},
    library_ui::LibraryUiMessage,
    messages::UiMessage,
    shell_ui::Scope,
    tabs::{TabId, TabState},
    types::ViewState,
    windows::WindowKind,
};
use ferrex_core::api::types::channels::{
    ChannelCommand, ChannelDefinition, ChannelDocument, ChannelEntry,
    ChannelLineup, ChannelMode, ChannelPolicy, ChannelPreview,
    ChannelPreviewRequest, ChannelSession, ChannelSessionDocument,
    ChannelSessionStatus, ChannelSource, NegotiatedChannelModeResponse,
    PersonalSessionStatus,
};
use ferrex_core::api::types::{
    ApiResponse,
    home::{
        HomeChannelsCapabilityV1, HomeResponse, HomeRow, HomeRowKind,
        HomeRowSource, HomeRowSourceSupport, HomeRowState,
    },
};
use ferrex_model::{LibraryId, MediaID, MovieID};
use ferrex_player_api::channels::{
    ChannelSummaryItemV1, ChannelSummaryKindV1, ChannelSummaryServerStateV1,
    HomeChannelSummariesV1, HomeChannelSummaryV1,
};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

// Extend the existing real Home fixture, without manufacturing its opaque
// admission fence. Each reentry below performs the negotiated production GET2.
async fn read_source_home(state: &mut crate::state::State) {
    super::super::layout::restart(state);
    let (read, request) =
        super::super::layout::begin(state).expect("fresh Home request");
    let result = state
        .api_service
        .read_home_layout(request)
        .await
        .map_err(|e| e.to_string());
    assert!(result.is_ok(), "actual Home sources response: {result:?}");
    super::super::layout::install(state, read, result);
    drop(reconcile(state));
}
fn visible_receipt(
    state: &crate::state::State,
    keys: &[ChannelKey],
    full: bool,
) -> Message {
    let context =
        super::visibility_context(state).expect("real selected source/scene");
    let present = super::slots(state);
    let visible = present
        .iter()
        .filter(|s| s.key().is_some_and(|k| keys.contains(&k)))
        .cloned()
        .collect::<Vec<_>>();
    Message::Visible(super::Visibility {
        geometry: super::VisibilityGeometry {
            fully_visible: if full { visible.clone() } else { vec![] },
            visible,
            present,
            viewports: context
                .row_ids()
                .iter()
                .enumerate()
                .filter_map(|(index, id)| {
                    context.viewport_for_row(
                        id,
                        37.0 + index as f32 * 100.0,
                        0.0,
                    )
                })
                .collect(),
            outer: Some((
                if state.interface_mode.is_tenfoot() {
                    state.domains.ui.state.tenfoot_home.scroll_y
                } else {
                    match state.tab_manager.get_tab(TabId::Home) {
                        Some(TabState::Home(home)) => home.focus.scroll_y,
                        _ => 0.0,
                    }
                },
                state.window_size.height,
            )),
        },
        context,
    })
}

pub(crate) fn captured_action(
    message: &crate::common::messages::DomainMessage,
) -> Option<(Uuid, ChannelAction)> {
    use crate::common::messages::DomainMessage;
    use personal::home::HomeChannelIntent;
    let action = match message {
        DomainMessage::ContentScoped { message, .. } => {
            return captured_action(message);
        }
        DomainMessage::Ui(UiMessage::Library(LibraryUiMessage::HomeRows(
            super::super::Message::Channels(Message::Action(action)),
        ))) => action,
        _ => return None,
    };
    Some(match action.intent {
        HomeChannelIntent::Open { channel_id, .. } => {
            (channel_id, ChannelAction::Open)
        }
        HomeChannelIntent::PlayOrResume { channel_id, .. } => {
            (channel_id, ChannelAction::PlayOrResume)
        }
    })
}

fn bound(message: UiMessage) -> Message {
    let UiMessage::Library(LibraryUiMessage::HomeRows(
        super::super::Message::Channels(message),
    )) = message
    else {
        panic!("expected the production Home channel binding")
    };
    message
}

#[tokio::test]
async fn continue_channel_slots_keep_row_identity_and_survive_removing_the_optional_shelf()
 {
    for mode in [
        crate::state::InterfaceMode::Desktop,
        crate::state::InterfaceMode::TenFoot,
    ] {
        let key = ChannelKey {
            channel_id: Uuid::from_u128(1000),
            kind: ChannelKind::Personal,
        };
        let wire = Arc::new(Mutex::new(None::<HomeResponse>));
        let captured = wire.clone();
        let routes = (0..2).flat_map(|visit| {
        let wire = wire.clone();
        let capability = Box::new(move |request: Vec<u8>| {
            assert!(request.starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n"));
            let wire = wire.lock().unwrap(); let wire = wire.as_ref().unwrap();
            serde_json::to_vec(&serde_json::json!({"status":"success","data":{
                "schema_version":1,"server_id":wire.server_id,"home":{"version":1,"channel_resume_version":1,"row_sources":wire.row_sources}
            }})).unwrap()
        }) as super::super::layout::tests::ResponseRoute;
        let wire = captured.clone();
        let home = Box::new(move |request: Vec<u8>| {
            assert!(request.starts_with(b"GET /api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1 HTTP/1.1\r\n"));
            serde_json::to_vec(&ApiResponse::success(wire.lock().unwrap().as_ref().unwrap().clone())).unwrap()
        }) as super::super::layout::tests::ResponseRoute;
        (visit == 0).then_some(capability).into_iter().chain(std::iter::once(home))
    }).collect();
        let configured = wire.clone();
        let (mut state, server) =
            super::super::layout::tests::fixture_transport(
                move |initial| {
                    initial.row_sources = Some(HomeRowSourceSupport {
                        version: 1,
                        max_rows: 25,
                        max_attached_collections: 24,
                        channels: Some(HomeChannelsCapabilityV1 {
                            version: 1,
                            read_version: 2,
                            layout_version: 2,
                            summary_window_limit: 20,
                        }),
                    });
                    let mut source = initial.clone();
                    source.schema_version = 2;
                    source.continue_channel_ids = vec![key.channel_id];
                    source.channel_slots = vec![ferrex_core::api::types::home::HomeChannelSlot {
                        channel_id: key.channel_id,
                        title: "Evening queue".into(),
                        poster:None,
                        backdrop:Some(ferrex_core::api::types::artwork::ArtworkVariant{
                            iid:Uuid::from_u128(8_861),
                            origin:ferrex_core::api::types::artwork::ArtworkOrigin::Uploaded,
                            image_source:Some(ferrex_core::api::types::artwork::ArtworkImageSource::AttachedBlob),
                            crop:Default::default(),
                        }),
                        kind: ferrex_core::api::types::channels::HomeChannelKindV1::Personal,
                        session_id: Uuid::from_u128(1001),
                        session_revision: 2,
                        position_ms: 30_000,
                        duration_ms: Some(120_000),
                        continue_index: Some(1),
                    }];
                    let row = &mut source.rows[0];
                    row.row_key = "continue_watching".into();
                    row.kind = HomeRowKind::ContinueWatching;
                    row.collection_id = None;
                    row.definition_revision = None;
                    row.source = None;
                    source.rows.push(HomeRow {
                        row_key: "channels".into(),
                        kind: HomeRowKind::Channels,
                        title: "Channels".into(),
                        reason: None,
                        collection_id: None,
                        definition_revision: None,
                        position: 3,
                        pinned: false,
                        hidden: false,
                        state: HomeRowState::Ready,
                        items: vec![],
                        evaluated_at: None,
                        can_copy: false,
                        unavailable_reason: None,
                        source: Some(HomeRowSource::Channels {
                            version: 1,
                            channel_ids: vec![key.channel_id],
                        }),
                    });
                    *configured.lock().unwrap() = Some(source);
                },
                routes,
            )
            .await;
        state.interface_mode = mode;
        let window = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        state.windows.focused = Some(window);
        crate::common::input_focus::synchronize(&mut state);
        let summary = HomeChannelSummaryV1 {
            channel_id: key.channel_id,
            kind: ChannelSummaryKindV1::Personal,
            title: "My channel".into(),
            definition_revision: 1,
            session_id: Uuid::from_u128(1001),
            session_revision: 2,
            server_state: ChannelSummaryServerStateV1::Personal(
                PersonalSessionStatus::Paused,
            ),
            follow_role: None,
            source_count: 1,
            future_empty: false,
            current: Some(ChannelSummaryItemV1 {
                media_id: MediaID::Movie(MovieID(Uuid::from_u128(707))),
                canonical_media_key: None,
                title: "Playing now".into(),
                occurrence_id: Some(Uuid::from_u128(708)),
                turn_id: Some(Uuid::from_u128(709)),
                source_id: Some(Uuid::from_u128(710)),
            }),
            next_preview: None,
            preview_revision: None,
            preview_stale: false,
        };
        async fn admit(
            state: &mut crate::state::State,
            key: ChannelKey,
            summary: HomeChannelSummaryV1,
        ) {
            read_source_home(state).await;
            assert!(
                data(state).directory.is_none(),
                "typed Home slots skip the directory"
            );
            assert_eq!(entries(state), &[key]);
            assert!(
                data(state).summaries.is_none(),
                "summary demand needs visibility"
            );
            let slot =
                super::slots_for_row(state, "continue_watching").remove(0);
            assert_eq!(
                super::loading_title(state, &slot),
                Some("Evening queue")
            );
            assert!(super::slot_card(state, &slot).is_none());
            let measured = visible_receipt(state, &[key], true);
            drop(update(state, measured));
            let read = data(state).summaries.clone().unwrap();
            assert_eq!(
                read.keys,
                vec![key],
                "two row placements share one typed summary request"
            );
            drop(update(
                state,
                Message::Summaries(
                    read,
                    Ok(Some(HomeChannelSummariesV1 {
                        version: 1,
                        mode: ChannelMode::default(),
                        cards: vec![summary],
                        unavailable_channel_ids: vec![],
                    })),
                ),
            ));
        }
        admit(&mut state, key, summary.clone()).await;
        super::super::initialize(&mut state);
        let shelf = super::configured_slots(&state).pop().unwrap();
        let resume = super::slots_for_row(&state, "continue_watching")
            .pop()
            .unwrap();
        assert_eq!(shelf.key(), resume.key());
        assert_eq!((shelf.display_index(), resume.display_index()), (0, 1));
        let chosen = super::card_images(&state, &resume)[0]
            .unwrap()
            .request(&state);
        assert_eq!(chosen.iid, Uuid::from_u128(8_861));
        assert!(matches!(chosen.size, ferrex_model::ImageSize::Backdrop(_)));
        assert_ne!(
            super::card_images(&state, &shelf),
            super::card_images(&state, &resume)
        );
        assert_eq!(
            super::slot_card(&state, &resume).unwrap().progress,
            Some(0.25)
        );
        assert_eq!(
            super::slot_card(&state, &shelf).unwrap().progress,
            Some(0.25)
        );
        assert_ne!(shelf.widget_id(), resume.widget_id());
        assert_ne!(
            shelf.action_id(ChannelAction::PlayOrResume),
            resume.action_id(ChannelAction::PlayOrResume)
        );
        let Message::Action(old_action) = bound(
            super::slot_action(&state, &resume, ChannelAction::PlayOrResume)
                .unwrap(),
        ) else {
            panic!()
        };
        assert!(
            matches!(old_action.intent, personal::home::HomeChannelIntent::PlayOrResume { channel_id, .. } if channel_id == key.channel_id)
        );
        if mode.is_tenfoot() {
            use crate::domains::ui::views::tenfoot::home as leaf;
            use leaf::{LayoutFocusId, TenFootFocusId, TenFootHomeMessage};
            let channel = LayoutFocusId::Channel {
                visit: super::super::layout::visit(&state),
                row_key: resume.row_key().to_owned(),
                channel_id: resume.channel_id(),
                key: resume.key(),
                action: ChannelAction::Open,
            };
            drop(leaf::update_tenfoot_home(
                &mut state,
                TenFootHomeMessage::Focus(TenFootFocusId::Layout(
                    channel.clone(),
                )),
            ));
            drop(leaf::update_tenfoot_home(
                &mut state,
                TenFootHomeMessage::Move(
                    crate::common::focus::SpatialDirection::Left,
                ),
            ));
            let Some(TenFootFocusId::Layout(LayoutFocusId::Item {
                occurrence,
                ..
            })) = &state.domains.ui.state.tenfoot_home.focus_id
            else {
                panic!(
                    "Left from the channel must reach the direct ordinary card"
                )
            };
            assert_eq!(
                occurrence.ordinal, 0,
                "mixed row positions never relabel the ordinary occurrence"
            );
            assert_eq!(occurrence.row_key, "continue_watching");
            drop(leaf::update_tenfoot_home(
                &mut state,
                TenFootHomeMessage::Move(
                    crate::common::focus::SpatialDirection::Right,
                ),
            ));
            assert_eq!(
                state.domains.ui.state.tenfoot_home.focus_id,
                Some(TenFootFocusId::Layout(channel.clone())),
                "Right returns to the CW placement, not the same channel in its optional shelf"
            );
            let last = {
                let snapshot = super::super::layout::snapshot(&state).unwrap();
                let row = snapshot
                    .wire()
                    .rows
                    .iter()
                    .find(|row| row.row_key == "continue_watching")
                    .unwrap();
                snapshot.occurrences(row).last().unwrap().0
            };
            let visit = super::super::layout::visit(&state);
            drop(leaf::update_tenfoot_home(
                &mut state,
                TenFootHomeMessage::Focus(TenFootFocusId::Layout(
                    LayoutFocusId::Item {
                        visit,
                        occurrence: last.clone(),
                        menu: false,
                    },
                )),
            ));
            assert!(
                leaf::layout_demands(&state)
                    .iter()
                    .any(|demand| demand.occurrence == last),
                "offscreen direct ordinary demand follows the mixed window"
            );
            let before_preparation =
                state.domains.ui.state.tenfoot_home.focus_id.clone();
            assert!(leaf::prepare_channel_construction(&mut state, &resume));
            assert_eq!(
                state.domains.ui.state.tenfoot_home.focus_id,
                before_preparation,
                "constructing a requalified channel return target never moves semantic focus"
            );
            drop(leaf::update_tenfoot_home(
                &mut state,
                TenFootHomeMessage::Focus(TenFootFocusId::Layout(channel)),
            ));
        }
        assert!(super::remember_caller(
            &mut state,
            &resume,
            ChannelAction::PlayOrResume
        ));
        let caller = super::capture_return(&state).unwrap();
        assert_eq!(caller.focus.slot.row_key(), "continue_watching");
        let viewport = caller.viewport.unwrap();
        assert_eq!(
            (viewport.row_key.as_str(), viewport.x),
            ("continue_watching", 137.0)
        );
        let specs = super::super::specs(&state);
        assert_eq!(
            specs
                .iter()
                .find(|row| row.key.query == "continue_watching")
                .unwrap()
                .total,
            4,
            "one channel appears alongside the three ordinary occurrences"
        );

        // The old position survives a slow refresh, but a captured action
        // cannot play from that inert presentation.
        super::super::layout::invalidate(&mut state);
        drop(reconcile(&mut state));
        let held = super::slots_for_row(&state, "continue_watching").remove(0);
        assert_eq!(held.display_index(), 1);
        assert_eq!(super::loading_title(&state, &held), Some("Evening queue"));
        assert!(
            super::slot_action(&state, &held, ChannelAction::PlayOrResume)
                .is_none()
        );
        assert!(!old_action.current(&state));
        {
            let mut stored = wire.lock().unwrap();
            let stored = stored.as_mut().unwrap();
            stored.layout_revision += 1;
            stored.channel_slots[0].continue_index = Some(0);
            stored.channel_slots[0].session_revision += 1;
            stored.rows.retain(|row| row.kind != HomeRowKind::Channels);
            let row = &mut stored.rows[0];
            row.items.clear();
            row.state = HomeRowState::Empty;
        }
        admit(&mut state, key, summary).await;
        assert!(!old_action.current(&state));
        assert!(!super::slot_current(&state, &shelf));
        assert!(!super::slot_current(&state, &resume));
        assert!(super::configured(&state).is_none());
        if mode.is_tenfoot() {
            let (slot, _) = crate::domains::ui::views::tenfoot::home::focused_channel_action(&state)
                .expect("the remaining channel-only Continue row is reachable after refresh");
            assert_eq!(slot.row_key(), "continue_watching");
            assert_eq!(slot.key(), Some(key));
        }
        let current = super::slots_for_row(&state, "continue_watching")
            .pop()
            .unwrap();
        assert!(
            super::slot_action(&state, &current, ChannelAction::PlayOrResume)
                .is_some()
        );
        assert_eq!(current.display_index(), 0);
        assert_eq!(
            super::slot_card(&state, &current).unwrap().progress,
            None,
            "an old summary must not borrow a newer session's position"
        );
        let spec = super::super::specs(&state)
            .into_iter()
            .find(|row| row.key.query == "continue_watching")
            .unwrap();
        assert_eq!(
            (spec.total, spec.state),
            (1, HomeRowState::Ready),
            "a channel-only Continue row stays visible without a shelf"
        );
        server.join().unwrap();
    }
}

#[tokio::test]
async fn home_channel_adapter_fences_visible_projection_reentry_kind_and_exact_return()
 {
    for mode in [
        crate::state::InterfaceMode::Desktop,
        crate::state::InterfaceMode::TenFoot,
    ] {
        let keys = (0..25)
            .map(|index| ChannelKey {
                channel_id: Uuid::from_u128(1000 + index),
                kind: if index == 0 {
                    ChannelKind::Personal
                } else {
                    ChannelKind::Finite
                },
            })
            .collect::<Vec<_>>();
        let wire = Arc::new(Mutex::new(None::<HomeResponse>));
        let configured = wire.clone();
        let selected_ids =
            keys.iter().map(|k| k.channel_id).collect::<Vec<_>>();
        let routes = (0..5).flat_map(|visit| {
            let caps = wire.clone();
            let capability = Box::new(move |request: Vec<u8>| {
                assert!(request.starts_with(b"GET /api/v1/native-capabilities HTTP/1.1\r\n"));
                let current = caps.lock().unwrap();
                let current = current.as_ref().unwrap();
                serde_json::to_vec(&serde_json::json!({"status":"success","data":{
                    "schema_version":1,"server_id":current.server_id,"home":{"version":1,"row_sources":current.row_sources}
                }})).unwrap()
            }) as super::super::layout::tests::ResponseRoute;
            let wire = wire.clone();
            let home = Box::new(move |request: Vec<u8>| {
                assert!(request.starts_with(b"GET /api/v1/home?include_hidden=true&limit=20&sources_version=2 HTTP/1.1\r\n"));
                serde_json::to_vec(&ApiResponse::success(wire.lock().unwrap().as_ref().unwrap().clone())).unwrap()
            }) as super::super::layout::tests::ResponseRoute;
            (visit == 0).then_some(capability).into_iter().chain(std::iter::once(home))
        }).collect();
        let (mut state, server) =
            super::super::layout::tests::fixture_transport(
                move |initial| {
                    initial.row_sources = Some(HomeRowSourceSupport {
                        version: 1,
                        max_rows: 25,
                        max_attached_collections: 24,
                        channels: Some(HomeChannelsCapabilityV1 {
                            version: 1,
                            read_version: 2,
                            layout_version: 2,
                            summary_window_limit: 20,
                        }),
                    });
                    let mut source = initial.clone();
                    source.schema_version = 2;
                    for row in &mut source.rows {
                        if row.position >= 1 {
                            row.position += 1;
                        }
                    }
                    source.rows.insert(
                        1,
                        HomeRow {
                            row_key: "channels".into(),
                            kind: HomeRowKind::Channels,
                            title: "My selected channels".into(),
                            reason: None,
                            collection_id: None,
                            definition_revision: None,
                            position: 1,
                            pinned: false,
                            hidden: false,
                            state: HomeRowState::Ready,
                            items: vec![],
                            evaluated_at: None,
                            can_copy: false,
                            unavailable_reason: None,
                            source: Some(HomeRowSource::Channels {
                                version: 1,
                                channel_ids: selected_ids,
                            }),
                        },
                    );
                    *configured.lock().unwrap() = Some(source);
                },
                routes,
            )
            .await;
        state.interface_mode = mode;
        let window = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        state.windows.focused = Some(window);
        crate::common::input_focus::synchronize(&mut state);
        read_source_home(&mut state).await;
        assert_eq!(super::configured(&state).unwrap().position(), 1);
        assert_eq!(super::slots(&state).len(), 25);
        if !mode.is_tenfoot() {
            super::super::initialize(&mut state);
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .carousel_registry
                    .get(&super::super::row_key("channels"))
                    .unwrap()
                    .scrollable_id,
                super::visibility_context(&state).unwrap().row_id(),
                "the rendered carousel must be observable and restorable by the channel owner"
            );
        }
        let directory = data(&state).directory.clone().unwrap();
        drop(update(
            &mut state,
            Message::Directory(directory, Ok(Some(keys.clone()))),
        ));
        assert_eq!(
            entries(&state).len(),
            25,
            "20 limits a read, never the candidate/selected universe"
        );
        assert!(
            data(&state).summaries.is_none(),
            "directory order does not enroll a Home row or demand summaries"
        );
        let Message::Demand(unmeasured) =
            bound(demand(&state, keys.clone()).unwrap())
        else {
            panic!()
        };
        assert!(
            unmeasured.keys.is_empty(),
            "directory/construction alone never counts as measured demand"
        );
        let measured = visible_receipt(&state, &keys, true);
        drop(update(&mut state, measured));
        for count in [20, 5] {
            let part = data(&state).summaries.clone().unwrap();
            assert_eq!(part.keys.len(), count);
            let unavailable_channel_ids =
                part.keys.iter().map(|k| k.channel_id).collect();
            drop(update(
                &mut state,
                Message::Summaries(
                    part,
                    Ok(Some(HomeChannelSummariesV1 {
                        version: 1,
                        mode: ChannelMode::default(),
                        cards: vec![],
                        unavailable_channel_ids,
                    })),
                ),
            ));
        }
        assert!(data(&state).summaries.is_none());
        assert_eq!(data(&state).completed.len(), 25);
        let visible = vec![keys[0], keys[17], keys[24]];
        let request = visible_receipt(
            &state,
            &[keys[17], keys[0], keys[17], keys[24]],
            true,
        );
        drop(update(&mut state, request));
        let first = data(&state).summaries.clone().unwrap();
        assert_eq!(
            first.keys, visible,
            "native slots deduplicate and retain canonical selected order"
        );
        let current = ChannelSummaryItemV1 {
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(7))),
            canonical_media_key: None,
            title: "Retained current after removing every source".into(),
            occurrence_id: Some(Uuid::from_u128(201)),
            turn_id: Some(Uuid::from_u128(202)),
            source_id: Some(Uuid::from_u128(203)),
        };
        let personal = HomeChannelSummaryV1 {
            channel_id: keys[0].channel_id,
            kind: ChannelSummaryKindV1::Personal,
            title: "Renamed empty programme".into(),
            definition_revision: 9,
            session_id: Uuid::from_u128(204),
            session_revision: 8,
            server_state: ChannelSummaryServerStateV1::Personal(
                PersonalSessionStatus::Paused,
            ),
            follow_role: None,
            source_count: 0,
            future_empty: true,
            current: Some(current.clone()),
            next_preview: Some(current),
            preview_revision: None,
            preview_stale: true,
        };
        let finite = HomeChannelSummaryV1 {
            channel_id: keys[17].channel_id,
            kind: ChannelSummaryKindV1::Finite,
            title: "A finite programme".into(),
            definition_revision: 9,
            session_id: Uuid::from_u128(205),
            session_revision: 8,
            server_state: ChannelSummaryServerStateV1::Finite(
                ChannelSessionStatus::Paused,
            ),
            follow_role: None,
            source_count: 1,
            future_empty: false,
            current: None,
            next_preview: None,
            preview_revision: None,
            preview_stale: false,
        };
        let response = HomeChannelSummariesV1 {
            version: 1,
            mode: ChannelMode::default(),
            cards: vec![finite, personal],
            unavailable_channel_ids: vec![keys[24].channel_id],
        };
        drop(update(
            &mut state,
            Message::Summaries(first.clone(), Ok(Some(response.clone()))),
        ));
        let empty = card(&state, keys[0]).unwrap();
        assert_eq!((empty.source_count, empty.future_empty), (0, true));
        assert!(
            empty.current.is_some()
                && empty.next.is_none()
                && empty.preview_stale
        );
        assert!(card(&state, keys[24]).is_none());
        assert_eq!(
            card_status(&state, keys[24]),
            Some(CardStatus::Unavailable)
        );
        assert_eq!(card_status(&state, keys[1]), Some(CardStatus::Idle));
        // Shrinking and expanding the measured viewport should preserve the
        // committed cards and only read the entering ID. Prior actions expire.
        let Message::Action(old_press) =
            bound(action(&state, keys[0], ChannelAction::Open).unwrap())
        else {
            panic!()
        };
        let pending_art = data(&state)
            .artwork_read
            .as_ref()
            .unwrap()
            .request
            .request_id;
        let narrower = visible_receipt(&state, &visible[..2], true);
        drop(update(&mut state, narrower));
        assert!(data(&state).summaries.is_none());
        assert!(!old_press.current(&state));
        assert!(
            card(&state, keys[0]).is_some() && card(&state, keys[17]).is_some()
        );
        let wider = visible_receipt(&state, &visible, true);
        drop(update(&mut state, wider));
        let pending = data(&state).summaries.clone().unwrap();
        assert_eq!(pending.keys, [keys[24]]);
        assert_eq!(
            data(&state)
                .artwork_read
                .as_ref()
                .unwrap()
                .request
                .request_id,
            pending_art,
            "revealing and hiding an unavailable channel cannot restart a retained programme read"
        );
        drop(update(
            &mut state,
            Message::Summaries(
                pending,
                Ok(Some(HomeChannelSummariesV1 {
                    version: 1,
                    mode: ChannelMode::default(),
                    cards: vec![],
                    unavailable_channel_ids: vec![keys[24].channel_id],
                })),
            ),
        ));
        // A poster menu fences channel actions, never the published cards.
        let Message::Action(pressed) =
            bound(action(&state, keys[0], ChannelAction::Open).unwrap())
        else {
            panic!()
        };
        assert!(pressed.current(&state));
        state.domains.ui.state.poster_menu_open = Some(
            crate::infra::shader_widgets::poster::PosterInstanceKey::standalone(
                Uuid::from_u128(7),
            ),
        );
        drop(reconcile(&mut state));
        assert!(
            !pressed.current(&state),
            "an open poster menu admits no channel action"
        );
        assert_eq!(status(&state), Some(Status::Ready));
        assert_eq!(
            super::slots(&state).len(),
            25,
            "the rows keep their channel cards, so no poster index shifts"
        );
        assert!(card(&state, keys[0]).is_some());
        state.domains.ui.state.poster_menu_open = None;
        drop(reconcile(&mut state));
        assert!(
            data(&state).directory.is_none(),
            "closing the menu reads no channel directory again"
        );
        assert!(card(&state, keys[0]).is_some());
        let body = bound(action(&state, keys[0], ChannelAction::Open).unwrap());
        let Message::Action(body_capture) = body.clone() else {
            panic!()
        };
        state.windows.focused = None;
        drop(update(&mut state, body.clone()));
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        state.windows.focused = Some(window);
        state.domains.ui.state.tenfoot_home.scroll_y = 321.0;
        let Some(TabState::Home(home)) =
            state.tab_manager.get_tab_mut(TabId::Home)
        else {
            panic!("real Home tab")
        };
        home.focus.scroll_y = 456.0;
        let desktop_scroll = home.focus.scrollable_id.clone();
        let tenfoot_scroll =
            state.domains.ui.state.tenfoot_home.scrollable_id.clone();
        let actual_press_viewport = visible_receipt(&state, &visible, true);
        drop(update(&mut state, actual_press_viewport));
        drop(update(&mut state, body));
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert_eq!(
            state.domains.ui.state.channels.personal.presentation.route,
            personal::model::Route::Board(keys[0].channel_id)
        );
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .playback_pending
                .is_none(),
            "body Open never plays"
        );
        // A legitimate new schema2 ordering moves the same typed identity
        // outside the retained ten-foot construction window.
        {
            let mut stored = wire.lock().unwrap();
            let wire = stored.as_mut().unwrap();
            wire.layout_revision += 1;
            let Some(HomeRowSource::Channels { channel_ids, .. }) = &mut wire
                .rows
                .iter_mut()
                .find(|r| r.row_key == "channels")
                .unwrap()
                .source
            else {
                panic!()
            };
            channel_ids.rotate_left(1);
        }
        drop(super::super::reconcile(&mut state));
        drop(channel_owner::update(
            &mut state,
            channel_owner::ChannelsMessage::Personal(personal::Message::Back),
        ));
        drop(super::super::reconcile(&mut state));
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert_eq!(state.domains.ui.state.scope, Scope::Home);
        // The channel was a frame over Home; Back returned to Home's root.
        assert_eq!(state.domains.ui.state.navigation.depth(), 1);
        assert_eq!(
            state.domains.ui.state.tenfoot_home.scrollable_id,
            tenfoot_scroll
        );
        assert_eq!(state.domains.ui.state.tenfoot_home.scroll_y, 321.0);
        let Some(TabState::Home(home)) = state.tab_manager.get_tab(TabId::Home)
        else {
            panic!()
        };
        assert_eq!(
            (&home.focus.scrollable_id, home.focus.scroll_y),
            (&desktop_scroll, 456.0)
        );
        assert!(
            !body_capture.current(&state),
            "A-B-A does not revive the old callback"
        );
        assert!(
            entries(&state).is_empty(),
            "reentry cannot publish old channel actions before source admission"
        );
        assert_ne!(status(&state), Some(Status::Ready));
        read_source_home(&mut state).await;
        let reentry = data(&state)
            .directory
            .clone()
            .expect("re-entry starts a fresh directory read");
        assert_ne!(reentry.request_id, first.request_id);
        crate::common::input_focus::synchronize(&mut state);
        let semantic_before_preparation =
            state.domains.ui.state.tenfoot_home.focus_id.clone();
        let scroll_before_preparation =
            state.domains.ui.state.tenfoot_home.scroll_y;
        drop(update(
            &mut state,
            Message::Directory(reentry.clone(), Ok(Some(keys.clone()))),
        ));
        assert_eq!(
            super::slots(&state)
                .iter()
                .find(|s| s.key() == Some(keys[0]))
                .unwrap()
                .ordinal(),
            24,
            "original identity actually moved beyond the old window"
        );
        if mode.is_tenfoot() {
            assert!(
                data(&state)
                    .pending_focus
                    .as_ref()
                    .unwrap()
                    .prepared_slot
                    .is_some(),
                "same-identity leaf construction is primed before waiting for native presence"
            );
            assert_eq!(
                state.domains.ui.state.tenfoot_home.focus_id,
                semantic_before_preparation,
                "construction preparation must not commit semantic focus"
            );
            assert_eq!(
                state.domains.ui.state.tenfoot_home.scroll_y,
                scroll_before_preparation,
                "construction preparation does not predict a viewport"
            );
            assert!(data(&state).present.is_empty());
            assert!(
                !data(&state).pending_focus.as_ref().unwrap().scheduled,
                "preparation precedes actual native presence and measurement"
            );
        }
        let Message::Visible(report) = visible_receipt(&state, &visible, false)
        else {
            panic!()
        };
        let reveal_context = report.context.clone();
        drop(update(&mut state, Message::Visible(report)));
        let pending = data(&state)
            .pending_focus
            .as_ref()
            .expect("deferred exact caller");
        assert!(pending.scheduled && pending.applied == 0);
        let return_request = pending.request;
        let return_round = pending.round;
        let return_read = data(&state).summaries.clone().unwrap();
        drop(update(
            &mut state,
            Message::Summaries(return_read, Ok(Some(response.clone()))),
        ));
        assert!(
            data(&state).pending_focus.is_some(),
            "summary readiness cannot complete scheduled reveals"
        );
        assert_eq!(
            state.domains.ui.state.tenfoot_home.focus_id,
            semantic_before_preparation,
            "summary/measurement readiness still cannot commit semantic focus"
        );
        drop(update(
            &mut state,
            Message::RevealApplied(super::RevealApplication {
                request: return_request,
                round: return_round,
                context: reveal_context.clone(),
                horizontal: false,
            }),
        ));
        let full_before_second_axis = visible_receipt(&state, &visible, true);
        drop(update(&mut state, full_before_second_axis));
        assert!(
            data(&state).pending_focus.is_some(),
            "first axis and any Visible receipt cannot discard the second axis"
        );
        drop(update(
            &mut state,
            Message::RevealApplied(super::RevealApplication {
                request: return_request,
                round: return_round,
                context: reveal_context,
                horizontal: true,
            }),
        ));
        let clipped_after_both_axes = visible_receipt(&state, &visible, false);
        drop(update(&mut state, clipped_after_both_axes));
        assert!(
            data(&state).pending_focus.is_some(),
            "intersection alone is not fully revealed geometry"
        );
        let pending = data(&state).pending_focus.as_ref().unwrap();
        assert!(
            !pending.offsets_allowed
                && pending.scheduled
                && pending.round != return_round,
            "a clipped first pass is refined under the same return request"
        );
        let refined_round = pending.round;
        let refined_context = super::visibility_context(&state).unwrap();
        // A delayed application from the first pass cannot complete or alter
        // the second pass, even under the same input/return lifetime.
        drop(update(
            &mut state,
            Message::RevealApplied(super::RevealApplication {
                request: return_request,
                round: return_round,
                context: refined_context.clone(),
                horizontal: true,
            }),
        ));
        assert_eq!(data(&state).pending_focus.as_ref().unwrap().applied, 0);
        for horizontal in [false, true] {
            drop(update(
                &mut state,
                Message::RevealApplied(super::RevealApplication {
                    request: return_request,
                    round: refined_round,
                    context: refined_context.clone(),
                    horizontal,
                }),
            ));
        }
        let revealed = visible_receipt(&state, &visible, true);
        drop(update(&mut state, revealed));
        assert!(data(&state).pending_focus.is_none());
        let returned =
            super::focused(&state).expect("same semantic caller requalified");
        assert_eq!(
            (returned.slot.key(), returned.action),
            (Some(keys[0]), ChannelAction::Open)
        );
        assert!(
            !Arc::ptr_eq(
                &returned.slot.selection,
                &body_capture.slot.selection
            ),
            "return never revives old slot authority"
        );
        if mode.is_tenfoot() {
            let (semantic_slot, semantic_action) = crate::domains::ui::views::tenfoot::home::focused_channel_action(&state)
                .expect("semantic focus commits only after measured completion");
            assert_eq!(
                (semantic_slot.key(), semantic_action),
                (Some(keys[0]), ChannelAction::Open)
            );
            let Some(TabState::Home(home)) =
                state.tab_manager.get_tab(TabId::Home)
            else {
                panic!()
            };
            assert!(home.focus.channel_native_focus.is_some());
            // Rotation placed the returned channel last; Left actually changes the semantic target.
            drop(crate::domains::ui::shell_ui::tenfoot::content_input(
                &mut state,
                crate::common::focus::SpatialAction::Move(
                    crate::common::focus::SpatialDirection::Left,
                ),
            ));
            let Some(TabState::Home(home)) =
                state.tab_manager.get_tab(TabId::Home)
            else {
                panic!()
            };
            assert!(
                home.focus.channel_native_focus.is_none(),
                "moving to another semantic point releases returned native Enter focus"
            );
        }
        state.interface_mode = if mode.is_tenfoot() {
            crate::state::InterfaceMode::Desktop
        } else {
            crate::state::InterfaceMode::TenFoot
        };
        drop(super::super::reconcile(&mut state));
        assert!(!reentry.token.current(&state));
        read_source_home(&mut state).await;
        let other_mode = data(&state).directory.clone().unwrap();
        state.interface_mode = mode;
        drop(super::super::reconcile(&mut state));
        assert!(
            !reentry.token.current(&state) && !other_mode.token.current(&state),
            "Home mode A-B-A revokes both old read scenes"
        );
        read_source_home(&mut state).await;
        let old_window = data(&state).directory.clone().unwrap();
        let replacement = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, replacement);
        state.windows.focused = Some(replacement);
        drop(super::super::reconcile(&mut state));
        assert!(!old_window.token.current(&state));
        crate::common::input_focus::synchronize(&mut state);
        read_source_home(&mut state).await;
        let reentry = data(&state).directory.clone().unwrap();
        drop(update(
            &mut state,
            Message::Summaries(first, Ok(Some(response.clone()))),
        ));
        assert!(
            card(&state, keys[0]).is_none(),
            "late old Home response cannot restore labels"
        );
        drop(update(
            &mut state,
            Message::Directory(reentry, Ok(Some(keys.clone()))),
        ));
        let visible_message = visible_receipt(&state, &visible, true);
        drop(update(&mut state, visible_message));
        let wrong_kind_read = data(&state).summaries.clone().unwrap();
        let mut wrong_kind = response.clone();
        wrong_kind.cards[0].kind = ChannelSummaryKindV1::Personal;
        wrong_kind.cards[0].server_state =
            ChannelSummaryServerStateV1::Personal(
                PersonalSessionStatus::Paused,
            );
        wrong_kind.cards[0].source_count = 0;
        wrong_kind.cards[0].future_empty = true;
        drop(update(
            &mut state,
            Message::Summaries(wrong_kind_read, Ok(Some(wrong_kind))),
        ));
        assert_eq!(status(&state), Some(Status::Unavailable));
        assert!(
            card(&state, keys[17]).is_none(),
            "same UUID cannot change the requested kind"
        );
        let retry = bound(retry(&state).unwrap());
        drop(update(&mut state, retry));
        let directory = data(&state).directory.clone().unwrap();
        drop(update(
            &mut state,
            Message::Directory(directory, Ok(Some(keys.clone()))),
        ));
        let demand = visible_receipt(&state, &visible, true);
        drop(update(&mut state, demand));
        let refreshed = data(&state).summaries.clone().unwrap();
        drop(update(
            &mut state,
            Message::Summaries(refreshed, Ok(Some(response))),
        ));
        let play = bound(
            action(&state, keys[17], ChannelAction::PlayOrResume).unwrap(),
        );
        let Message::Action(mut play_capture) = play.clone() else {
            panic!()
        };
        let original_outer_y = data(&state).native_outer.as_ref().unwrap().1;
        play_capture.caller = crate::domains::ui::playback_ui::origin::capture_home_channel_caller(
            &mut state, &play_capture.slot, ChannelAction::PlayOrResume);
        assert!(
            !state.domains.ui.state.navigation.playing(),
            "initial candidate installs no origin"
        );
        drop(update(&mut state, play.clone()));
        let request_id = data(&state).operation.unwrap();
        let media = MediaID::Movie(MovieID(Uuid::from_u128(7)));
        let entry = ChannelEntry {
            occurrence_id: Uuid::from_u128(305),
            media_id: media,
            source_media_id: media,
            title: "Retained finite item".into(),
            duration_ms: Some(60_000),
            resume_position_ms: 0,
            locked: false,
        };
        let definition = ChannelDefinition {
            id: keys[17].channel_id,
            schema_version: 1,
            revision: 9,
            archived: false,
            collection_source_state: None,
            preview: ChannelPreview {
                preview_id: Uuid::from_u128(301),
                schema_version: 1,
                expires_at: i64::MAX,
                content_hash: "acknowledged".into(),
                warnings: vec![],
                authoring_provenance: None,
                collection_source: None,
                request: ChannelPreviewRequest {
                    title: "A finite programme".into(),
                    library_id: LibraryId(Uuid::from_u128(5)),
                    additional_library_ids: vec![],
                    source: ChannelSource::Manual {
                        media_ids: vec![media],
                    },
                    policy: ChannelPolicy::default(),
                },
                entries: vec![entry.clone()],
            },
        };
        let session = ChannelSession {
            id: Uuid::from_u128(302),
            channel_id: keys[17].channel_id,
            revision: 91,
            lineup: ChannelLineup {
                id: Uuid::from_u128(303),
                definition_revision: 9,
                content_hash: "acknowledged".into(),
                entries: vec![entry],
            },
            cursor: 0,
            has_started: true,
            position_ms: 9000,
            duration_ms: None,
            status: ChannelSessionStatus::Paused,
            ticket: None,
            last_engine_generation: None,
            last_event_sequence: None,
        };
        let device = Uuid::from_u128(304);
        let prepared = Prepared {
            item_navigation: false,
            mode: NegotiatedChannelModeResponse {
                mode: ChannelMode {
                    revision: 81,
                    ..Default::default()
                },
                sessions: vec![ChannelSessionDocument::Finite(session.clone())],
            },
            session: ChannelSessionDocument::Finite(session),
            definition: ChannelDocument::Finite(definition),
            device,
            limits: personal::model::Limits {
                max_sources: 50,
                max_turn_items: 20,
                max_forecast_items: 20,
                processing: vec![personal::model::Processing::AfterEpisode],
                source_orders: vec![personal::model::SourceOrder::Ordered],
                turn_kinds: vec![personal::model::TurnKind::OneItem],
                caught_up: vec![personal::model::CaughtUp::Wait],
                refresh_seconds: 30,
                manual_watch: false,
                undo: false,
                follow: false,
            },
        };
        drop(update(
            &mut state,
            Message::Prepared {
                action: play_capture.clone(),
                request_id,
                result: Ok(prepared),
            },
        ));
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        assert!(data(&state).submitted.is_none());
        crate::remote::party::admit_test_channel(
            &mut state,
            keys[17].channel_id,
        )
        .await;
        let original = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .expect("existing finite Command port owns the request");
        assert!(
            matches!(original.command, ChannelCommand::Resume { channel_id } if channel_id == keys[17].channel_id),
            "fresh session chooses Resume despite the older summary having no current item"
        );
        assert_eq!(
            (
                original.expected_mode_revision,
                original.expected_session_revision,
                original.device_id
            ),
            (81, Some(91), device)
        );
        drop(update(&mut state, play));
        assert_eq!(
            state.domains.ui.state.channels.commands.pending.as_ref(),
            Some(&original)
        );
        assert!(
            data(&state).operation.is_none(),
            "duplicate callback cannot create a second preparation"
        );
        assert!(
            action(&state, keys[17], ChannelAction::PlayOrResume).is_none()
        );
        // The typed preparation completion above carries the initial candidate;
        // later presentation changes cannot replace the admitted return frame.
        assert!(state.domains.ui.state.navigation.playing());
        state.domains.ui.state.tenfoot_home.scroll_y = 999.0;
        if let Some(TabState::Home(home)) =
            state.tab_manager.get_tab_mut(TabId::Home)
        {
            home.focus.scroll_y = 999.0;
        }
        // The player stops; its end names the stopped attempt's layer.
        state.domains.player.state.reset();
        let layer =
            crate::domains::ui::shell_ui::navigation::stopped_layer(&state);
        assert!(layer.is_some(), "the stopped attempt names its layer");
        drop(crate::domains::ui::shell_ui::navigation::playback_ended(
            &mut state, layer,
        ));
        if mode.is_tenfoot() {
            assert_eq!(
                state.domains.ui.state.tenfoot_home.scroll_y,
                original_outer_y
            );
        } else {
            let Some(TabState::Home(home)) =
                state.tab_manager.get_tab(TabId::Home)
            else {
                panic!()
            };
            assert_eq!(home.focus.scroll_y, original_outer_y);
        }
        assert_eq!(
            state.domains.ui.state.channels.commands.pending.as_ref(),
            Some(&original),
            "presentation return leaves the original pending command/CAS intact"
        );
        let original_id = original.command_id;
        ferrex_player_api::testing::stubs::api::edit_receipt(
            state.content_access.as_mut().unwrap(),
            |a| a.policy_revision += 1,
        );
        crate::connection::testing::bind(&mut state);
        assert!(!play_capture.current(&state));
        drop(reconcile(&mut state));
        assert!(entries(&state).is_empty() && card(&state, keys[0]).is_none());
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .commands
                .pending
                .as_ref()
                .unwrap()
                .command_id,
            original_id,
            "the read adapter does not reset an existing operation when its own projection is revoked"
        );
        server.join().unwrap();
    }
}

/// Explicit native visual preconditions. The Home response still enters through
/// the real SDK's capability negotiation and same-login response fence.
pub(crate) async fn native_visual_home()
-> (Box<crate::state::State>, std::thread::JoinHandle<()>) {
    let wire = Arc::new(Mutex::new(None::<HomeResponse>));
    let cap_wire = wire.clone();
    let source_wire = wire.clone();
    let routes: Vec<super::super::layout::tests::ResponseRoute> = vec![
        Box::new(move |request| {
            assert!(
                request.starts_with(
                    b"GET /api/v1/native-capabilities HTTP/1.1\r\n"
                )
            );
            let wire = cap_wire.lock().unwrap();
            let wire = wire.as_ref().unwrap();
            serde_json::to_vec(&serde_json::json!({"status":"success","data":{
                "schema_version":1,"server_id":wire.server_id,
                "home":{"version":1,"channel_resume_version":1,"row_sources":wire.row_sources}
            }}))
            .unwrap()
        }),
        Box::new(move |request| {
            assert!(request.starts_with(b"GET /api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1 HTTP/1.1\r\n"));
            serde_json::to_vec(&ApiResponse::success(
                source_wire.lock().unwrap().clone().unwrap(),
            ))
            .unwrap()
        }),
    ];
    super::super::layout::tests::fixture_transport(
        move |initial| {
            initial.row_sources = Some(HomeRowSourceSupport {
                version: 1,
                max_rows: 25,
                max_attached_collections: 24,
                channels: Some(HomeChannelsCapabilityV1 {
                    version: 1,
                    read_version: 2,
                    layout_version: 2,
                    summary_window_limit: 20,
                }),
            });
            let mut source = initial.clone();
            source.schema_version = 2;
            source.continue_channel_ids =
                (0..4).map(|n| Uuid::from_u128(9000 + n)).collect();
            source.channel_slots=source.continue_channel_ids.iter().enumerate().map(|(i,id)|
                ferrex_core::api::types::home::HomeChannelSlot {
                    poster:None,backdrop:None,
                    channel_id:*id, title:format!("Channel {i}"), kind:ferrex_core::api::types::channels::HomeChannelKindV1::Personal,
                    session_id:Uuid::from_u128(9500+i as u128), session_revision:2,
                    position_ms:(1+i as u64)*15000, duration_ms:Some(90000),
                    continue_index:Some([0,1,2,4][i]),
                }).collect();
            source.rows.truncate(1);
            let row = &mut source.rows[0];
            row.row_key = "continue_watching".into();
            row.title = "Continue Watching".into();
            row.kind = HomeRowKind::ContinueWatching;
            row.reason = Some("Resume your channels, movies and episodes from where you left off.".into());
            row.collection_id = None;
            row.definition_revision = None;
            row.items.truncate(1);
            row.source = None;
            // Keep ordinary media beside the channel placements; all art is local.
            row.items[0].title = "The Lighthouse".into();
            // The visual scenario includes a playable ordinary movie. Disclose
            // its exact action in the real Home response; a cold metadata-only
            // DiscoveryItem intentionally does not advertise a Play control.
            row.items[0].playback = Some(
                ferrex_core::api::types::discovery::DiscoveryPlaybackAction {
                    target_media_id: *row.items[0].media_id.as_uuid(),
                    target_media_type: ferrex_core::api::types::discovery::DiscoveryMediaType::Movie,
                    hint: ferrex_core::api::types::discovery::DiscoveryPlaybackHint::Play,
                },
            );
            let prototype = row.clone();
            for n in 0..4 {
                let mut later = prototype.clone();
                later.row_key = format!("native-later-{n}");
                later.title = format!("Later Home row {}", n + 1);
                later.kind = HomeRowKind::Collection;
                later.reason = Some("An authored collection of films for a quiet evening.".into());
                later.collection_id = Some(ferrex_core::api::types::collections::CollectionId(Uuid::from_u128(9900 + u128::from(n))));
                later.position = n + 1;
                source.rows.push(later);
            }
            *wire.lock().unwrap() = Some(source);
        },
        routes,
    )
    .await
}

/// Summaries and image metadata here are declared visual fixtures,
/// not server mutation receipts. They use the already admitted Home selection.
pub(crate) async fn install_native_visual_cards(
    state: &mut crate::state::State,
) {
    read_source_home(state).await;
    let keys: Vec<_> = (0..4)
        .map(|n| ChannelKey {
            channel_id: Uuid::from_u128(9000 + n),
            kind: ChannelKind::Personal,
        })
        .collect();
    assert!(data(state).directory.is_none());
    assert_eq!(entries(state), keys);
    let visibility = visible_receipt(state, &keys, true);
    drop(update(state, visibility));
    let read = data(state)
        .summaries
        .clone()
        .expect("current selected summary window");
    let item = |index: u128, title: &str| ChannelSummaryItemV1 {
        media_id: MediaID::Movie(MovieID(Uuid::from_u128(9100 + index))),
        canonical_media_key: None,
        title: title.into(),
        occurrence_id: Some(Uuid::from_u128(9200 + index)),
        turn_id: Some(Uuid::from_u128(9300 + index)),
        source_id: Some(Uuid::from_u128(9400 + index)),
    };
    let titles = [
        "Evening cinema",
        "One poster, one programme",
        "Artwork unavailable",
        "An exceptionally long channel name that must remain readable beside its current programme and Resume action",
    ];
    let cards = keys
        .iter()
        .enumerate()
        .map(|(n, key)| HomeChannelSummaryV1 {
            channel_id: key.channel_id,
            kind: ChannelSummaryKindV1::Personal,
            title: titles[n].into(),
            definition_revision: 1,
            session_id: Uuid::from_u128(9500 + n as u128),
            session_revision: 2,
            server_state: ChannelSummaryServerStateV1::Personal(
                PersonalSessionStatus::Paused,
            ),
            follow_role: None,
            source_count: 2,
            future_empty: false,
            current: Some(item(n as u128 * 2, "The Lighthouse")),
            next_preview: Some(item(n as u128 * 2 + 1, "Arrival")),
            preview_revision: Some("native-visual-1".into()),
            preview_stale: false,
        })
        .collect();
    drop(update(
        state,
        Message::Summaries(
            read,
            Ok(Some(HomeChannelSummariesV1 {
                version: 1,
                mode: ChannelMode::default(),
                cards,
                unavailable_channel_ids: vec![],
            })),
        ),
    ));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/assets/curated-cinema-001");
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("manifest.json")).unwrap(),
    )
    .unwrap();
    let handles: Vec<_> = manifest["items"]
        .as_array()
        .unwrap()
        .iter()
        .take(2)
        .map(|work| {
            let image = image::load_from_memory(
                &std::fs::read(
                    root.join(work["poster"]["path"].as_str().unwrap()),
                )
                .unwrap(),
            )
            .unwrap()
            .to_rgba8();
            iced::widget::image::Handle::from_rgba(
                image.width(),
                image.height(),
                image.into_raw(),
            )
        })
        .collect();
    let quality = state.domains.settings.display.library_poster_quality;
    for n in 0..8u128 {
        // First/long-name cards use two disclosed posters; second shares one IID;
        // third has positively known missing art. No undisclosed grid tiles.
        let poster = if n / 2 == 2 {
            None
        } else {
            Some(Uuid::from_u128(9600 + if n / 2 == 1 { 0 } else { n % 2 }))
        };
        let media = MediaID::Movie(MovieID(Uuid::from_u128(9100 + n)));
        let d = super::data_mut(state);
        d.artwork.insert(
            media,
            super::ArtworkMetadata::Movie {
                poster,
                backdrop: None,
            },
        );
        d.artwork_seen.insert(media);
        if let Some(iid) = poster {
            state.image_service.mark_loaded(
                &ferrex_core::player_prelude::ImageRequest::new(
                    iid,
                    ferrex_core::player_prelude::ImageSize::Poster(quality),
                ),
                handles[(iid.as_u128() - 9600) as usize].clone(),
                0,
            );
        }
    }
    // Ordinary neighbouring movie uses the first curated poster too.
    for size in [quality, ferrex_core::player_prelude::PosterSize::W342] {
        state.image_service.mark_loaded(
            &ferrex_core::player_prelude::ImageRequest::new(
                Uuid::from_u128(8),
                ferrex_core::player_prelude::ImageSize::Poster(size),
            ),
            handles[0].clone(),
            0,
        );
    }
    super::data_mut(state).artwork_read = None;
    super::super::initialize(state);
    assert_eq!(super::slots_for_row(state, "continue_watching").len(), 4);
    assert!(state.is_authenticated);
    assert_eq!(state.domains.ui.state.scope, Scope::Home);
    assert!(super::super::layout::snapshot(state).is_some());
    // The catalog is explicitly initialized empty above, and Home has now
    // completed its real SDK admission. Desktop's ordinary library shell must
    // receive that settled startup state too; TenFoot alone ignores this gate.
    state.loading = false;
}
