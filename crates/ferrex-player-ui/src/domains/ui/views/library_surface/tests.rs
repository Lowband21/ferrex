use super::*;

#[test]
fn jumping_between_sections_keeps_only_nearby_rows_in_demand() {
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        let g = SurfaceGeometry::new(mode, 1300., 1., 205., 335.);
        let count = g.columns * 600;
        let movies = SurfaceGeometry::SECTION_HEIGHT;
        let series = movies * 2. + 600. * g.row_height;
        let mut surface = SurfaceState {
            viewport_height: 2. * g.row_height,
            ..Default::default()
        };
        for shift in [None, Some(-1.5), Some(10.), Some(-1.5), None] {
            surface.scroll_y = shift.map_or(0., |n| series + n * g.row_height);
            let before = g.section_rows(count, movies, &surface);
            let after = g.section_rows(count, series, &surface);
            match shift {
                None => {
                    assert!(before.contains(&0));
                    assert!(after.is_empty());
                }
                Some(n) if n > 0. => {
                    assert!(before.is_empty());
                    assert!(after.contains(&10));
                }
                _ => {
                    assert!(before.contains(&599));
                    assert!(after.contains(&0));
                }
            }
            assert!(before.len() + after.len() <= 7);
        }
    }
}
#[test]
fn occurrence_anchors_survive_presentation_change_without_collapsing_duplicate_media()
 {
    let cards: Vec<_> = ["first-copy", "second-copy", "third"]
        .into_iter()
        .map(|id| LibraryCard {
            technical: None,
            key: ItemKey(id.into()),
            media: None,
            title: "Unavailable title".into(),
            metadata: String::new(),
            synopsis: None,
            backdrop: None,
        })
        .collect();
    let posters =
        SurfaceGeometry::new(ViewMode::Posters, 700.0, 1.0, 200.0, 330.0);
    let wide = SurfaceGeometry::new(ViewMode::Wide, 700.0, 1.0, 200.0, 330.0);
    let second = &cards[1].key;
    assert_eq!(posters.offset_for(Some(second), &cards), 0.0);
    assert_eq!(wide.offset_for(Some(second), &cards), wide.row_height);
    assert_ne!(cards[0].key, cards[1].key);
}

async fn signed_in() -> crate::state::State {
    use ferrex_core::domain::users::rbac::UserPermissions;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
    let api = std::sync::Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = crate::state::State::new("http://127.0.0.1:9".into());
    state.api_service = api;
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: user.id,
        ..Default::default()
    });
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state.domains.ui.state.library_surfaces.preference_load =
        PreferenceLoadState::Ready;
    state
}

#[tokio::test]
async fn desktop_wide_browse_has_only_inline_actions() {
    use crate::domains::ui::{
        collection_save::CollectionSaveMessage,
        library_ui::{
            LibraryUiMessage,
            browse_actions::{Action, Message},
        },
        messages::UiMessage,
        views::library,
    };
    use ferrex_core::player_prelude::{LibraryId, MediaID, MovieID, SeriesID};
    use iced::{
        Event, Point,
        keyboard::key::Named,
        mouse::{Button, Event as Mouse},
    };
    use uuid::Uuid;

    let state = signed_in().await;
    let scale = state.domains.ui.state.size_provider.scale;
    let geometry =
        SurfaceGeometry::new(ViewMode::Wide, 420. * scale, scale, 0., 0.);
    for (media_id, play) in [
        (MediaID::Movie(MovieID(Uuid::from_u128(1))), "Play"),
        (MediaID::Series(SeriesID(Uuid::from_u128(2))), "Play next"),
    ] {
        let media = MediaKey {
            library_id: LibraryId(Uuid::from_u128(3)),
            media_id,
        };
        let card = LibraryCard {
            technical: None,
            key: ItemKey("example".into()),
            media: Some(media),
            title: "Example".into(),
            metadata: String::new(),
            synopsis: None,
            backdrop: None,
        };
        let mut ui = iced_test::Simulator::new(library::card(
            &state,
            card,
            geometry,
            ViewMode::Wide,
        ));
        ui.point_at(Point::new(geometry.card_width - 30. * scale, 30. * scale));
        for button in [Button::Left, Button::Right] {
            ui.simulate([
                Event::Mouse(Mouse::ButtonPressed(button)),
                Event::Mouse(Mouse::ButtonReleased(button)),
            ]);
        }
        for label in [play, "Details", "Save"] {
            ui.click(label).unwrap();
            ui.tap_key(Named::ContextMenu);
            ui.tap_key(Named::Enter);
        }
        let actions = ui
            .into_messages()
            .filter_map(|message| match message {
                UiMessage::PosterMenu(_) => {
                    panic!("wide artwork opened a poster menu")
                }
                UiMessage::Library(LibraryUiMessage::BrowseAction(
                    Message::Start(target, action),
                )) => {
                    assert_eq!(target, media);
                    Some(match action {
                        Action::Play => "play",
                        Action::Details => "details",
                        Action::Save => panic!("unexpected hydration"),
                    })
                }
                UiMessage::CollectionSave(CollectionSaveMessage::Open(
                    target,
                )) => {
                    assert_eq!(target, media_id);
                    Some("save")
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            actions,
            ["play", "play", "details", "details", "save", "save"]
        );
    }
}

#[tokio::test]
async fn desktop_wide_local_library_rejects_the_previous_grids_right_click() {
    use crate::{
        domains::ui::{
            menu::{PosterMenuMessage, poster_menu_update},
            shell_ui::{Destination, UiShellMessage, update_shell_ui},
        },
        infra::shader_widgets::poster::PosterInstanceKey,
    };
    use ferrex_core::player_prelude::LibraryId;
    use uuid::Uuid;

    let mut state = signed_in().await;
    let library = LibraryId(Uuid::new_v4());
    let surface = SurfaceId::Library(library);
    state
        .tab_manager
        .register_library(library, ferrex_model::LibraryType::Movies);
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)),
    ));
    retained_mut(&mut state)
        .preferences
        .set(surface, ViewMode::Posters);
    let poster = PosterInstanceKey::library_grid(Uuid::new_v4());
    let click = PosterMenuMessage::Start(poster.clone());
    drop(poster_menu_update(&mut state, click.clone()));
    assert_eq!(
        state.domains.ui.state.poster_menu_open.as_ref(),
        Some(&poster)
    );
    drop(change_browse_mode(&mut state, surface, ViewMode::Wide));
    assert_eq!(retained(&state).preferences.mode(surface), ViewMode::Wide);
    drop(poster_menu_update(&mut state, click));
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    assert!(state.domains.ui.state.poster_menu_states.is_empty());

    // The same title in a detached search window has its own live poster.
    drop(change_browse_mode(&mut state, surface, ViewMode::Posters));
    let search = PosterInstanceKey::standalone(poster.media_id)
        .with_item_identity(Some("search-result".into()));
    state.domains.ui.state.hovered_media_id = Some(search.clone());
    drop(poster_menu_update(
        &mut state,
        PosterMenuMessage::Open(search.clone()),
    ));
    drop(change_browse_mode(&mut state, surface, ViewMode::Wide));
    drop(poster_menu_update(
        &mut state,
        PosterMenuMessage::Start(poster),
    ));
    let ui = &state.domains.ui.state;
    assert_eq!(ui.poster_menu_open.as_ref(), Some(&search));
    assert_eq!(ui.hovered_media_id.as_ref(), Some(&search));
    assert!(ui.poster_menu_states.contains_key(&search));
}

#[tokio::test]
async fn collection_child_keeps_browse_scope_query_and_occurrence_anchor() {
    use crate::domains::ui::{
        shell_ui::{Destination, Scope, UiShellMessage, update_shell_ui},
        tabs::{TabId, TabState},
        types::ViewState,
    };
    use ferrex_core::{
        api::types::collections::CollectionId,
        player_prelude::{LibraryId, UiGenre},
    };
    let mut state = signed_in().await;
    let library = LibraryId(uuid::Uuid::new_v4());
    state
        .tab_manager
        .register_library(library, ferrex_model::LibraryType::Movies);
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)),
    ));
    state.domains.ui.state.selected_genres = vec![UiGenre::Drama];
    let key = ItemKey("second occurrence".into());
    let surface = state
        .domains
        .ui
        .state
        .library_surfaces
        .surface_mut(SurfaceId::Library(library));
    surface.anchor = Some(key.clone());
    surface.scroll_y = 530.0;
    let collection = CollectionId(uuid::Uuid::new_v4());
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::ViewCollection(collection),
    ));
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    assert!(
        matches!(state.domains.ui.state.view,ViewState::CollectionDetail {collection_id} if collection_id==collection)
    );
    drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
    assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(library));
    assert_eq!(
        state.domains.ui.state.library_surfaces.surfaces
            [&SurfaceId::Library(library)]
            .anchor,
        Some(key)
    );
    assert_eq!(state.domains.ui.state.selected_genres.len(), 1);
    assert!(matches!(
        state.tab_manager.active_tab(),
        TabState::Library(_)
    ));
}

/// A new session of the same account keeps the frames (identity-only
/// return validity): Back from the collection child returns to its caller.
#[tokio::test]
async fn replacing_api_while_collection_is_open_keeps_its_caller_frame() {
    use crate::domains::ui::shell_ui::{
        Destination, Scope, UiShellMessage, update_shell_ui,
    };
    use ferrex_core::api::types::collections::CollectionId;
    let mut state = signed_in().await;
    drop(crate::domains::ui::shell_ui::navigation::synchronize(
        &mut state,
    ));
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll),
    ));
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::ViewCollection(CollectionId(uuid::Uuid::new_v4())),
    ));
    state.api_service = std::sync::Arc::new(
        ferrex_player_api::testing::TestApiService::new("http://127.0.0.1:9"),
    );
    drop(crate::domains::ui::shell_ui::navigation::synchronize(
        &mut state,
    ));
    let caller = state.domains.ui.state.navigation.view().below.clone();
    drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
    assert_eq!(state.domains.ui.state.navigation.depth(), 1);
    assert_eq!(
        caller.map(|frame| frame.id),
        Some(state.domains.ui.state.navigation.view().top.id)
    );
    assert_ne!(state.domains.ui.state.scope, Scope::Collections);
}

#[tokio::test]
async fn late_preference_load_does_not_override_new_view_choice() {
    use crate::domains::ui::library_ui::{LibraryUiMessage, update_library_ui};
    let mut state = signed_in().await;
    state
        .domains
        .ui
        .state
        .library_surfaces
        .preference_generation = 1;
    let preferences = &mut state.domains.ui.state.library_surfaces.preferences;
    assert_eq!(preferences.collections, ViewMode::Posters);
    preferences.browse = ViewMode::Wide;
    preferences.set(SurfaceId::Collections, ViewMode::Wide);
    let request = uuid::Uuid::new_v4();
    state.domains.ui.state.library_surfaces.preference_load =
        PreferenceLoadState::Pending {
            request,
            generation: 0,
        };
    drop(update_library_ui(
        &mut state,
        LibraryUiMessage::ViewPreferencesLoaded(
            request,
            0,
            Ok(ViewPreferences::default()),
        ),
    ));
    assert_eq!(
        state.domains.ui.state.library_surfaces.preferences.browse,
        ViewMode::Wide
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .library_surfaces
            .preferences
            .collections,
        ViewMode::Wide
    );
}
