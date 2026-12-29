//! Isolated production screens for visual regression checks. Use the same
//! locally drawn images as the cinema fixture, including real category IDs.
use super::*;
use ferrex_player_ui::{
    domains::ui::{
        artwork::Entity,
        channels::{self as channel_ui, ChannelsMessage},
        collections::ensure_collection_detail_loaded,
        views::library_surface::{self, SurfaceId, ViewMode},
    },
    infra::{
        design_preview::atmosphere::{Session, artwork_id},
        preset_stubs::TestApiService,
    },
};

fn prepare(state: &mut State) {
    use ferrex_player_repository::{CatalogueOrigin, CatalogueReceipt};
    // An authenticated preset has no daemon to attach the main window. Keep
    // the populated screen visible during startup. A hide/show cycle would
    // ask the offline API to replace the guide before the first frame.
    state.windows.set(
        ferrex_player_ui::domains::ui::windows::WindowKind::Main,
        iced::window::Id::unique(),
    );
    let grant = state.content_access.as_ref().expect("fixture authority");
    let libraries = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| {
            (
                l.id,
                CatalogueReceipt {
                    origin: CatalogueOrigin::Online,
                    authority: Some(grant.snapshot().clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    state
        .media_repo
        .write()
        .as_mut()
        .unwrap()
        .set_catalogue_receipts(libraries);
}

pub(super) fn collections(
    state: &mut State,
    catalog: &Session,
    template: CollectionSummary,
    api: &TestApiService,
    scenario: PlayerScenario,
) {
    prepare(state);
    // The screen starts after the isolated profile has read its layout.
    library_surface::retained_mut(state).preference_load =
        library_surface::PreferenceLoadState::Ready;
    let all = [
        ("Worlds apart", "Stories from faraway places.", 1, 10),
        (
            "After midnight",
            "A little harder to sleep after these.",
            0,
            4,
        ),
        ("Handmade worlds", "Animation for a rainy Sunday.", 7, 2),
        ("Off the map", "Journeys with unexpected detours.", 4, 5),
        ("In full colour", "Watch for the sets and costumes.", 6, 3),
        ("City lights", "Late nights in the near future.", 8, 2),
        ("Second chances", "Old favourites worth revisiting.", 9, 6),
        ("Watch together", "Our next movie night.", 2, 0),
    ];
    let mut list = Vec::new();
    for (index, (title, description, lead, n)) in all.into_iter().enumerate() {
        let mut summary = template.clone();
        let id = CollectionId(Uuid::from_u128(
            template.identity.id.0.as_u128() + index as u128 + 1,
        ));
        summary.identity = CollectionIdentity::for_id(id);
        summary.title = title.into();
        summary.description = Some(description.into());
        summary.item_count = n;
        summary.materialization.item_count = n;
        summary.artwork.poster_iid = (n > 0).then(|| artwork_id(lead, false));
        summary.artwork.backdrop_iid =
            (n > 0 && index != 6).then(|| artwork_id(lead, true));
        let members = (0..n)
            .map(|i| {
                let work =
                    &catalog.works[(lead + i as usize) % catalog.works.len()];
                CollectionMember::new(work.id, work.title.clone(), i)
            })
            .collect::<Vec<_>>();
        let detail = CollectionDetail {
            summary: summary.clone(),
            rule: None,
            items_preview: members.clone(),
            shelf_placements: vec![],
        };
        api.upsert_collection(detail.clone(), members.clone());
        if index == 0
            && let TabState::Collections(tab) =
                state.tab_manager.get_or_create_tab(TabId::Collections)
        {
            tab.mark_detail_loaded(detail);
            tab.mark_items_loaded(
                id,
                members,
                CollectionPageInfo {
                    total: n.into(),
                    ..Default::default()
                },
                summary.materialization.clone(),
                false,
            );
        }
        list.push(summary);
    }
    let collection_id = list[0].identity.id;
    let page = CollectionPageInfo {
        total: list.len() as u64,
        ..Default::default()
    };
    if let TabState::Collections(tab) =
        state.tab_manager.get_or_create_tab(TabId::Collections)
    {
        tab.mark_loaded(list, page);
    }
    state.tab_manager.set_active_tab(TabId::Collections);
    state.domains.ui.state.scope = Scope::Collections;
    if scenario != PlayerScenario::DesktopCollectionGallery {
        state.domains.ui.state.view =
            ViewState::CollectionDetail { collection_id };
        if scenario == PlayerScenario::DesktopCollectionWide {
            library_surface::retained_mut(state)
                .preferences
                .set(SurfaceId::Collection(collection_id), ViewMode::Wide);
        }
        drop(ensure_collection_detail_loaded(state, collection_id));
    }
    state.loading = false;
}

pub(super) fn channel(config: &AppConfig, scenario: PlayerScenario) -> State {
    use ferrex_core::api::types::artwork::{
        ArtworkImageSource, ArtworkOrigin, ArtworkPresentation, ArtworkVariant,
    };
    let source = match scenario {
        PlayerScenario::DesktopChannelProgramme => {
            PlayerScenario::DesktopChannelsTurn
        }
        PlayerScenario::DesktopChannelLineup => {
            PlayerScenario::DesktopChannelsManage
        }
        _ => PlayerScenario::DesktopChannelsBrowse,
    };
    let mut state = channels::state(config, source);
    prepare(&mut state);
    if source == PlayerScenario::DesktopChannelsManage {
        // Install the same signed-in fixture context as the personal guide.
        drop(channel_ui::update(
            &mut state,
            ChannelsMessage::PersonalDirectory,
        ));
        state.domains.ui.state.channels.open_lineup();
    }
    // Enter the route before injecting its cover. Normal navigation discards
    // stale guide art and asks for the open channel's current presentation.
    drop(ferrex_player_ui::domains::ui::artwork::synchronize(
        &mut state,
    ));
    let catalog = atmosphere::session();
    let image = |i: usize| catalog.works[i].backdrop.clone().unwrap();
    let install = |id, size, i| {
        state.image_service.mark_loaded(
            &ImageRequest::new(id, size),
            image(i),
            0,
        )
    };
    for (i, work) in [4, 2, 5, 0, 7, 9, 6, 8].into_iter().enumerate() {
        install(seed_still_iid(i), ImageSize::thumbnail(), work);
    }
    for (n, i) in [(0, 8), (1, 1), (10, 2)] {
        for size in [BackdropSize::W780, BackdropSize::W1280] {
            install(seed_backdrop_iid(n), ImageSize::Backdrop(size), i);
        }
    }
    let ui = &mut state.domains.ui.state;
    let channels = if source == PlayerScenario::DesktopChannelsManage {
        ui.channels
            .definitions
            .iter()
            .map(|channel| channel.id)
            .collect::<Vec<_>>()
    } else {
        ui.channels
            .personal
            .channels
            .iter()
            .map(|channel| channel.id)
            .collect::<Vec<_>>()
    };
    for (index, channel) in channels.into_iter().take(4).enumerate() {
        let iid = artwork_id(index, true);
        install(
            iid,
            ImageSize::Backdrop(BackdropSize::W780),
            [2, 8, 3, 6][index],
        );
        ui.artwork.presentations.insert(
            Entity::Channel(channel),
            ArtworkPresentation {
                backdrop: Some(ArtworkVariant {
                    iid,
                    origin: ArtworkOrigin::Uploaded,
                    crop: Default::default(),
                    image_source: Some(ArtworkImageSource::AttachedBlob),
                }),
                ..Default::default()
            },
        );
    }
    state
}
