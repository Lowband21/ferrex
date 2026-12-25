//! The dialog for saving a title, used like a person would.
use super::{
    tests::{fixture, layer, send},
    *,
};
use crate::{
    domains::ui::views::collection_save::{
        compose, focus_id, view_collection_save,
    },
    testing::stage::Stage,
};
use ferrex_player_api::testing::TestApiService;
use ferrex_player_kit::{Kit, label, scroll};
use iced::{
    Element, Rectangle, Size,
    advanced::widget::{Operation, operation::Focusable},
    keyboard::{Modifiers, key::Named},
    widget::Column,
};

/// Somebody has so many collections and wants to save a film.
async fn choosing(count: usize) -> (State, Arc<TestApiService>) {
    let (mut state, api, first, media) = fixture().await;
    for at in 1..count {
        let mut other = first.clone();
        other.identity.id = CollectionId(Uuid::from_u128(at as u128));
        other.title = format!("Shelf {at}");
        let detail = CollectionDetail {
            summary: other,
            rule: None,
            items_preview: vec![],
            shelf_placements: vec![],
        };
        api.upsert_collection(detail, vec![]);
    }
    send(&mut state, CollectionSaveMessage::Open(media)).await;
    assert_eq!(layer(&state).state, LayerState::Choosing);
    (state, api)
}

fn view(state: &State) -> Element<'_, UiMessage> {
    view_collection_save(state).expect("the dialog is open")
}

fn focus(state: &State) -> CollectionSaveFocus {
    let focus = &state.domains.ui.state.collection_save.focus;
    focus.clone().expect("something has the keyboard")
}

/// Does what the app does when it hears of it.
async fn hear(state: &mut State, said: Vec<UiMessage>) {
    for one in said {
        let UiMessage::CollectionSave(one) = one else {
            panic!("{}", one.name());
        };
        send(state, one).await;
    }
}

async fn press(stage: &mut Stage, state: &mut State, key: Named) {
    let said = stage.key(view(state), key, Modifiers::empty());
    hear(state, said).await;
    // The first frame notices, the second shows it.
    for _ in 0..2 {
        if state.domains.ui.state.collection_save.visible {
            stage.wait(view(state), 16);
        }
    }
}

/// Presses Tab until a control has the keyboard.
async fn walk(
    stage: &mut Stage,
    state: &mut State,
    target: CollectionSaveFocus,
) {
    for _ in 0..12 {
        if focus(state) == target {
            return;
        }
        press(stage, state, Named::Tab).await;
    }
    panic!("Tab never reaches {target:?}");
}

async fn click(stage: &mut Stage, state: &mut State, place: Rectangle) {
    let at = place.center();
    stage.point(view(state), at.x, at.y);
    let said = stage.press(view(state));
    hear(state, said).await;
    let said = stage.release(view(state));
    hear(state, said).await;
    stage.leave();
}

/// The control that holds the keyboard.
fn holder(stage: &mut Stage, state: &State) -> Option<Id> {
    struct Holder(Option<Id>);
    impl Operation for Holder {
        fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
            children(self);
        }
        fn focusable(
            &mut self,
            id: Option<&Id>,
            _: Rectangle,
            control: &mut dyn Focusable,
        ) {
            if control.is_focused() {
                assert_eq!(self.0, None, "only one has it");
                self.0 = id.cloned();
            }
        }
    }
    let mut holder = Holder(None);
    stage.with(view(state), |page, renderer, _| {
        page.operate(renderer, &mut holder);
    });
    holder.0
}

#[tokio::test]
async fn the_keyboard_reaches_every_control_and_shows_where_it_is() {
    let (mut state, _) = choosing(6).await;
    for (size, scale) in [
        (Size::new(1280.0, 800.0), 1.0),
        (Size::new(700.0, 480.0), 1.5),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
        state.window_size = size;
        let mut stage = Stage::new(size.width, size.height);
        let targets = state.domains.ui.state.collection_save.focus_targets();
        stage.wait(view(&state), 16);
        stage.wait(view(&state), 16);
        for target in &targets {
            assert_eq!(&focus(&state), target);
            let id = focus_id(target);
            assert_eq!(holder(&mut stage, &state).as_ref(), Some(&id));
            let place = stage.find(view(&state), id);
            let all = place.is_some_and(|place| place.height >= 33.0 * scale);
            assert!(all, "{target:?} at {size:?}: {place:?}");
            press(&mut stage, &mut state, Named::Tab).await;
        }
        assert_eq!(focus(&state), targets[0], "it goes around");
    }
}

#[tokio::test]
async fn a_title_is_saved_and_taken_back_with_the_keyboard_alone() {
    let (mut state, api) = choosing(2).await;
    let mut stage = Stage::new(1000.0, 700.0);
    let title = layer(&state).title.clone();
    press(&mut stage, &mut state, Named::Enter).await;
    let submit = CollectionSaveFocus::Action(SaveActionKind::Submit);
    walk(&mut stage, &mut state, submit).await;
    press(&mut stage, &mut state, Named::Enter).await;
    assert_eq!(api.collection_add_attempts(), 1);
    assert_eq!(layer(&state).phase, Some(SavePhase::Done));
    // From Close it goes around to what can be done next.
    let undo = stage.find(view(&state), &*format!("Undo saving {title}"));
    let undo = undo.expect("it can be taken back");
    press(&mut stage, &mut state, Named::Tab).await;
    let id = focus_id(&CollectionSaveFocus::Action(SaveActionKind::Undo));
    assert_eq!(holder(&mut stage, &state).as_ref(), Some(&id));
    assert_eq!(stage.find(view(&state), id), Some(undo));
    press(&mut stage, &mut state, Named::Enter).await;
    assert_eq!(layer(&state).phase, Some(SavePhase::Done));
    assert!(
        state
            .domains
            .ui
            .state
            .collection_save
            .offers(SaveActionKind::SaveAgain)
    );
    press(&mut stage, &mut state, Named::Escape).await;
    assert!(!state.domains.ui.state.collection_save.visible);
}

#[tokio::test]
async fn a_new_collection_is_named_before_anything_is_saved() {
    let (mut state, api) = choosing(1).await;
    let mut stage = Stage::new(1000.0, 700.0);
    let new = CollectionSaveFocus::Action(SaveActionKind::NewCollection);
    walk(&mut stage, &mut state, new).await;
    press(&mut stage, &mut state, Named::Enter).await;
    walk(&mut stage, &mut state, CollectionSaveFocus::NameField).await;
    // Only what is typed reaches the name. A space presses nothing.
    let before = layer(&state).name.as_ref().unwrap().value.clone();
    for letter in [" ", "2"] {
        let said = stage.letter(view(&state), letter);
        hear(&mut state, said).await;
    }
    let after = &layer(&state).name.as_ref().unwrap().value;
    assert_eq!(*after, format!("{before} 2"));
    assert_eq!(api.collection_create_attempts(), 0);
    press(&mut stage, &mut state, Named::Enter).await;
    assert_eq!(api.collection_create_attempts(), 1);
    assert_eq!(layer(&state).phase, Some(SavePhase::Done));
}

#[tokio::test]
async fn a_press_of_the_pointer_takes_the_keyboard_along() {
    let (mut state, _) = choosing(3).await;
    let mut stage = Stage::new(1000.0, 700.0);
    stage.wait(view(&state), 16);
    let targets = state.domains.ui.state.collection_save.focus_targets();
    let row = stage.find(view(&state), focus_id(&targets[1])).unwrap();
    click(&mut stage, &mut state, row).await;
    assert_eq!(focus(&state), targets[1]);
    assert!(layer(&state).destinations[1].selected);
    // The title cannot be pressed. Whoever goes on with the keyboard goes on
    // from the row.
    let title = stage.find(view(&state), "Save to collection").unwrap();
    click(&mut stage, &mut state, title).await;
    let id = focus_id(&targets[1]);
    assert_eq!(holder(&mut stage, &state), Some(id));
    press(&mut stage, &mut state, Named::Tab).await;
    assert_eq!(focus(&state), targets[2]);
}

#[tokio::test]
async fn what_turns_the_pages_stays_below_the_pointer() {
    let (mut state, _) = choosing(PAGE_SIZE + 1).await;
    let mut stage = Stage::new(1000.0, 700.0);
    let more = stage.find(view(&state), "More destinations").unwrap();
    click(&mut stage, &mut state, more).await;
    assert_eq!(layer(&state).destinations.len(), 1);
    let there = stage.find(view(&state), "More destinations");
    assert_eq!(there, Some(more));
    // It leads nowhere now. The other one leads back.
    click(&mut stage, &mut state, more).await;
    assert_eq!(layer(&state).destinations.len(), 1);
    let back = stage.find(view(&state), "Previous destinations").unwrap();
    click(&mut stage, &mut state, back).await;
    assert_eq!(layer(&state).destinations.len(), PAGE_SIZE);
}

#[tokio::test]
async fn a_choice_keeps_its_name_in_sight_on_every_page() {
    let (mut state, _) = choosing(PAGE_SIZE + 1).await;
    let mut stage = Stage::new(1000.0, 700.0);
    press(&mut stage, &mut state, Named::Enter).await;
    let chosen = layer(&state).destination.clone().expect("it is chosen");
    assert!(stage.find(view(&state), "Page 1 of 2").is_some());
    let more = stage.find(view(&state), "More destinations").unwrap();
    click(&mut stage, &mut state, more).await;
    let words = format!("Page 2 of 2 · Selected: {chosen}");
    assert!(stage.find(view(&state), words).is_some());
    assert!(
        state
            .domains
            .ui
            .state
            .collection_save
            .offers(SaveActionKind::Submit)
    );
}

/// A long page with the dialog over it, if there is one.
fn page(state: &State) -> Element<'_, DomainMessage> {
    let kit = Kit::new(1.0);
    let rows = (0..90).map(|at| -> Element<'static, DomainMessage> {
        label(&kit, format!("Row {at}")).into()
    });
    compose(state, scroll(&kit, Column::with_children(rows)).into())
}

#[tokio::test]
async fn the_page_keeps_its_place_below_the_dialog() {
    let (mut state, _, _, media) = fixture().await;
    let mut stage = Stage::new(900.0, 600.0);
    stage.point(page(&state), 450.0, 300.0);
    stage.wheel(page(&state), 6.0);
    let place = stage.find(page(&state), "Row 30");
    assert!(place.is_some());
    assert_eq!(stage.find(page(&state), "Row 0"), None);
    send(&mut state, CollectionSaveMessage::Open(media)).await;
    stage.wait(page(&state), 16);
    assert!(stage.find(page(&state), "Save to collection").is_some());
    assert_eq!(stage.find(page(&state), "Row 30"), None);
    send(&mut state, CollectionSaveMessage::Dismiss).await;
    stage.wait(page(&state), 16);
    assert_eq!(stage.find(page(&state), "Row 30"), place);
}
