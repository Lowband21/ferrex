//! The page with all collections and the dialogs over it, used like a person
//! would.
use super::*;
use crate::{
    common::messages::ContentTaskAuthority,
    domains::ui::{
        collection_save::capture_origin,
        collections::{collections_tab, collections_tab_mut, hydration},
        shell_ui::UiShellMessage,
        tabs::{CollectionsLoadState, TabId},
        views::library::view_library,
    },
    testing::{stage::Stage, tour::Tour},
};
use ferrex_core::{
    api::types::collections::{CollectionId, CollectionIdentity},
    domain::users::rbac::UserPermissions,
    query::types::{MediaFilters, SortCriteria},
};
use ferrex_player_api::collection_authoring::{
    BrowseCollectionInput, CollectionBrowseQuery,
};
use ferrex_player_kit::focus;
use iced::{
    Rectangle, Size,
    advanced::widget::{Id, Operation, operation::Focusable},
    keyboard::{Modifiers, key::Named},
};
use uuid::Uuid;

/// Somebody looks at so many collections.
async fn shelves(count: u128) -> State {
    let (mut state, ..) = hydration::tests::fixture(1).await;
    let tab = collections_tab_mut(&mut state);
    let one = tab.summaries.remove(0);
    tab.summaries = (0..count)
        .map(|at| {
            let id = CollectionId(Uuid::from_u128(at + 1));
            let mut shelf = one.clone();
            shelf.identity = CollectionIdentity::for_id(id);
            shelf.title = format!("Shelf {at}");
            shelf
        })
        .collect();
    tab.load_state = CollectionsLoadState::Loaded;
    let ui = &mut state.domains.ui.state;
    ui.view = ViewState::Library;
    ui.scope = Scope::Collections;
    state.tab_manager.set_active_tab(TabId::Collections);
    state
}

/// What Browse showed could not be saved.
fn not_saved(state: &mut State) -> BrowseSaveDraft {
    let authority = ContentTaskAuthority::capture(state).unwrap();
    // Without these nobody can save anything.
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: authority.account_id,
        ..Default::default()
    });
    BrowseSaveDraft {
        visible: true,
        authority,
        origin: capture_origin(state, None).unwrap(),
        generation: Uuid::new_v4(),
        input: BrowseCollectionInput::Expression {
            query: CollectionBrowseQuery {
                filters: MediaFilters::default(),
                search: None,
                expression: None,
                sort: SortCriteria::default(),
            },
        },
        title: "Road films".into(),
        error: None,
        phase: P::Failed("The name is taken.".into()),
        result_checked: false,
        checking_result: false,
    }
}

fn page(state: &State) -> Element<'_, DomainMessage> {
    compose(state, view_library(state).map(DomainMessage::Ui))
}

/// Presses a key. How far the page is scrolled is not worth telling.
fn press(stage: &mut Stage, state: &State, key: Named) -> Vec<DomainMessage> {
    let mut said = stage.key(page(state), key, Modifiers::empty());
    said.retain(|one| {
        !matches!(one, DomainMessage::Ui(UiMessage::Interaction(_)))
    });
    said
}

/// Does what the app does when it hears about collections.
fn hear(state: &mut State, said: Vec<DomainMessage>) {
    for one in said {
        if let DomainMessage::Ui(UiMessage::Collections(one)) = one {
            drop(super::super::update_collections_ui(state, one));
        }
    }
}

#[tokio::test]
async fn the_page_keeps_its_place_and_the_keyboard_below_a_dialog() {
    let mut state = shelves(40).await;
    let mut stage = Stage::new(1000.0, 700.0);
    state.window_size = stage.size;
    stage.operate(page(&state), focus::on::<()>("collection-refresh"));
    stage.point(page(&state), 500.0, 500.0);
    // The rows adapt to the window. Advance until the opening row has
    // actually gone, passing the viewport back to the cover loader.
    assert!(stage.find(page(&state), "Shelf 0").is_some());
    for _ in 0..12 {
        let said = stage.wheel(page(&state), 3.0);
        for one in said {
            if let DomainMessage::Ui(UiMessage::Interaction(one)) = one {
                drop(
                    crate::domains::ui::interaction_ui::update_interaction_ui(
                        &mut state, one,
                    ),
                );
            }
        }
        if stage.find(page(&state), "Shelf 0").is_none() {
            break;
        }
    }
    stage.leave();
    stage.wait(page(&state), 16);
    assert_eq!(stage.find(page(&state), "Shelf 0"), None);
    let (shelf, place) = (1..40)
        .find_map(|n| {
            let name = format!("Shelf {n}");
            stage.find(page(&state), name.as_str()).map(|p| (name, p))
        })
        .expect("a collection title in the new viewport");
    let opens: [fn(&mut State); 2] = [
        |state| {
            let open = DomainMessage::Ui(M::ToggleCreateForm.into());
            hear(state, vec![open]);
        },
        |state| {
            let draft = not_saved(state);
            collections_tab_mut(state).browse_save = Some(draft);
        },
    ];
    for open in opens {
        open(&mut state);
        stage.wait(page(&state), 16);
        // Nothing behind it can be reached.
        let refresh = Id::new("collection-refresh");
        assert_eq!(stage.find(page(&state), refresh), None);
        let said = press(&mut stage, &state, Named::Escape);
        assert_eq!(said.len(), 1, "{said:?}");
        hear(&mut state, said);
        stage.wait(page(&state), 16);
        assert_eq!(stage.find(page(&state), shelf.as_str()), Some(place));
        let said = press(&mut stage, &state, Named::Enter);
        assert!(
            matches!(
                said[..],
                [DomainMessage::Ui(UiMessage::Collections(M::Refresh))]
            ),
            "{said:?}"
        );
    }
}

#[tokio::test]
async fn a_new_collection_is_made_with_the_keyboard_alone() {
    let mut state = shelves(3).await;
    let mut stage = Stage::new(1000.0, 700.0);
    state.window_size = stage.size;
    stage.operate(page(&state), focus::on::<()>("collection-new"));
    let said = press(&mut stage, &state, Named::Enter);
    hear(&mut state, said);
    stage.wait(page(&state), 16);
    for letter in ["R", "o", "a", "d"] {
        let said = stage.letter(page(&state), letter);
        hear(&mut state, said);
    }
    press(&mut stage, &state, Named::Tab);
    let said = stage.letter(page(&state), "x");
    hear(&mut state, said);
    let form = &collections_tab(&state).unwrap().create_form;
    assert_eq!((&*form.title, &*form.description), ("Road", "x"));
    let said = press(&mut stage, &state, Named::Enter);
    assert!(
        matches!(
            said[..],
            [DomainMessage::Ui(UiMessage::Collections(M::SubmitCreate))]
        ),
        "{said:?}"
    );
}

#[tokio::test]
async fn the_collections_can_be_used_with_the_keyboard_alone() {
    let mut state = shelves(9).await;
    let mut tour = Tour::new();
    tour.visit(&mut state, "Shelf 8");
    let open = DomainMessage::Ui(M::ToggleCreateForm.into());
    hear(&mut state, vec![open]);
    tour.visit(&mut state, "Create collection");
    tour.end();
}

/// The places of all controls that take the keyboard.
#[derive(Debug, Default)]
struct Stops(Vec<Rectangle>);

impl Operation for Stops {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        children(self);
    }

    fn focusable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn Focusable,
    ) {
        self.0.push(bounds);
    }
}

#[tokio::test]
async fn every_collection_can_be_opened_however_wide_the_window_is() {
    let mut state = shelves(5).await;
    for (width, scale) in [
        (640.0, 1.0),
        (1000.0, 1.0),
        (1000.0, 1.5),
        (1920.0, 1.0),
        (3440.0, 1.0),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
        state.window_size = Size::new(width, 900.0);
        let mut stage = Stage::new(width, 900.0);
        let mut stops = Stops::default();
        stage.with(page(&state), |page, renderer, _| {
            page.operate(renderer, &mut stops);
        });
        // One for each collection, and the ways to another one on top.
        assert!(stops.0.len() > 5, "{width} at {scale}: {stops:?}");
        for stop in &stops.0 {
            let inside = stop.x >= 0.0 && stop.x + stop.width <= width;
            assert!(inside, "{width} at {scale}: {stop:?}");
        }
        for shelf in &collections_tab(&state).unwrap().summaries {
            let id = shelf.identity.id;
            let card = Id::from(format!("collection-directory:{id}"));
            stage.operate(page(&state), focus::on::<()>(card));
            let said = press(&mut stage, &state, Named::Enter);
            let [DomainMessage::Ui(UiMessage::Shell(said))] = &said[..] else {
                panic!("{width} at {scale}: {said:?}");
            };
            assert!(
                matches!(said, UiShellMessage::ViewCollection(one) if *one == id)
            );
        }
    }
}
