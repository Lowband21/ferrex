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
async fn a_double_click_on_the_sign_of_a_wide_card_leaves_it_open() {
    use crate::{
        domains::ui::{
            menu::{PosterMenuMessage, poster_menu_update},
            messages::UiMessage,
        },
        infra::{
            constants::menu::DOUBLE_CLICK,
            shader_widgets::poster::PosterInstanceKey,
        },
    };
    let mut state = signed_in().await;
    let key = PosterInstanceKey::standalone(uuid::Uuid::from_u128(1));
    let closes = |state: &crate::state::State| {
        let front = iced::widget::Space::new().width(420.0).height(260.0);
        let card = view::turnable_wide(
            state,
            front.into(),
            key.clone(),
            None,
            SurfaceGeometry::new(ViewMode::Wide, 420.0, 1.0, 0.0, 0.0),
        );
        let mut ui = iced_test::Simulator::new(card);
        ui.click(iced_test::selector::id(format!("wide-turn:{key:?}")))
            .unwrap();
        ui.into_messages().any(|message| {
            matches!(
                message,
                UiMessage::PosterMenu(PosterMenuMessage::Close(_))
            )
        })
    };
    drop(poster_menu_update(
        &mut state,
        PosterMenuMessage::ShowConnections(key.clone()),
    ));
    assert!(!closes(&state));
    let menu = state.domains.ui.state.poster_menu_states.get_mut(&key);
    menu.unwrap().opened_at =
        std::time::Instant::now().checked_sub(DOUBLE_CLICK);
    assert!(closes(&state));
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
    state.domains.ui.state.library_surfaces.preferences.browse = ViewMode::Wide;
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
