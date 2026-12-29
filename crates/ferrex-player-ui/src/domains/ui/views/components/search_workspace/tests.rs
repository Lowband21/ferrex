//! The page with the results, used like a person would.
use super::*;
use crate::{domains::search::SearchResponse, testing::stage::Stage};
use ferrex_core::{player_prelude::MovieID, query::types::SearchField};
use iced::widget::Id;

/// A search that found so many titles, of which only the names are known.
fn found(count: usize) -> State {
    let mut state = State::new("http://127.0.0.1:9".into());
    state.is_authenticated = true;
    let search = &mut state.domains.search.state;
    search.query = "tide".into();
    let title = |at| SearchResponse {
        title: format!("Tide {at}"),
        group_id: format!("tide-{at}"),
        media_ref: None,
        subtitle: None,
        year: None,
        poster_url: None,
        match_label: String::new(),
        search_match: None,
        is_episode_match: false,
        discovery_facts: vec![],
        discovery_interpretation: None,
        discovery_selection_rationale: None,
        match_field: SearchField::Title,
        library_id: None,
    };
    search.results = (0..count).map(title).collect();
    search.total_results = count;
    search.loaded_groups = count;
    state
}

fn set_scale(state: &mut State, scale: f32) {
    let sizes = &mut state.domains.ui.state.scaling_context;
    sizes.set_user_scale(scale);
    crate::domains::settings::update::refresh_scaled_runtime(state);
}

#[test]
fn the_cards_and_their_margins_fill_the_page() {
    let widths = [(400.0, 1), (1280.0, 2), (1920.0, 3), (3440.0, 6)];
    for scale in [1.0, 1.5] {
        let kit = Kit::new(scale);
        for (width, columns) in widths {
            let room = Size::new(width * scale, 900.0 * scale);
            let grid = Grid::new(&kit, room, false);
            assert_eq!(grid.columns, columns, "{width} at {scale}");
            let count = columns as f32;
            let cards = grid.card.width * count + grid.gap * (count - 1.0);
            let left =
                room.width - kit.px(space::EDGE) - cards - kit.px(BESIDE);
            assert!((0.0..count).contains(&left), "{width} at {scale}");
            assert_eq!(grid.card.width.fract(), 0.0, "{width} at {scale}");
        }
    }
}

#[tokio::test]
async fn everything_beside_the_input_is_in_reach_in_every_window() {
    let mut state = found(3);
    let strip = [
        SEARCH_WINDOW_INPUT_ID,
        "search-history-action",
        "search-pop-out-action",
        "search-lookup-action",
        "search-close-action",
    ];
    let mut stage = Stage::new(400.0, 700.0);
    for scale in [1.0, 1.5] {
        set_scale(&mut state, scale);
        for width in [400.0, 640.0, 1000.0, 1920.0] {
            for detached in [false, true] {
                stage.reset(Size::new(width, 700.0));
                let mut end = 0.0;
                for name in strip {
                    let here = format!("{name} in {width} at {scale}");
                    let page = view(&state, detached);
                    let place = stage.find(page, Id::new(name));
                    if detached && name == "search-pop-out-action" {
                        assert_eq!(place, None, "{here}");
                        continue;
                    }
                    let place = place.expect(&here);
                    assert!(place.x > end - 0.5, "{here}: {place:?}, {end}");
                    assert!(place.width >= 28.0 * scale, "{here}: {place:?}");
                    end = place.x + place.width;
                }
                assert!(end < width + 0.5, "it ends at {end} of {width}");
            }
        }
    }
}

fn window(state: &State, detached: bool) -> Element<'_, Message> {
    use crate::domains::ui::{feedback_ui::alerts, windows::WindowKind};
    alerts::compose(state, WindowKind::Search, view(state, detached))
}

#[tokio::test]
async fn a_search_that_failed_says_why_and_can_be_tried_again() {
    let mut state = found(0);
    let search = &mut state.domains.search.state;
    search.error = Some("The server did not answer.".into());
    let mut stage = Stage::new(900.0, 700.0);
    let why = "The server did not answer.";
    assert!(stage.find(window(&state, false), why).is_some());
    let nothing = Id::new("search-empty-results");
    assert!(stage.find(window(&state, false), nothing).is_none());

    let again = Id::new("search-retry-action");
    let again = stage.find(window(&state, false), again).unwrap().center();
    stage.point(window(&state, false), again.x, again.y);
    stage.press(window(&state, false));
    let said = stage.release(window(&state, false));
    assert!(
        matches!(said[..], [Message::Search(SearchMessage::ExecuteSearch)]),
        "{said:?}"
    );

    // With titles there, it depends on what failed, and not on whether there
    // are more of them.
    let mut state = found(3);
    state.domains.search.state.next_cursor = Some("more".into());
    let mut tried = |attempt: Attempt| {
        state.domains.search.state.fail(attempt, "No answer.");
        let again = Id::new("search-retry-action");
        let again = stage.find(window(&state, false), again).unwrap().center();
        stage.point(window(&state, false), again.x, again.y);
        stage.press(window(&state, false));
        let mut said = stage.release(window(&state, false));
        assert_eq!(said.len(), 1, "{attempt:?}: {said:?}");
        said.remove(0)
    };
    let said = tried(Attempt::Search);
    assert!(matches!(
        said,
        Message::Search(SearchMessage::ExecuteSearch)
    ));
    let said = tried(Attempt::Page);
    assert!(matches!(said, Message::Search(SearchMessage::LoadMore)));
    let title = MediaID::Movie(MovieID::new());
    let Message::Ui(UiMessage::CollectionSave(said)) =
        tried(Attempt::Save(title))
    else {
        panic!("it is not saved again");
    };
    assert!(
        matches!(said, CollectionSaveMessage::OpenFromSearch(one) if one == title)
    );
}

/// A click leaves the keyboard on a button. The keys that lead through the
/// titles take it from there, or Space would press the button again.
#[tokio::test]
async fn the_keys_for_the_titles_take_the_keyboard_from_a_clicked_button() {
    use super::super::search_dropdown::desktop_scope;
    use iced::keyboard::{Modifiers, key::Named};
    let state = found(3);
    let page = || desktop_scope(&state, view(&state, false));
    let mut stage = Stage::new(1200.0, 800.0);
    let button = Id::new("search-tab:Series");
    let button = stage.find(page(), button).unwrap().center();
    for (key, modifiers) in [
        (Named::ArrowDown, Modifiers::empty()),
        (Named::ArrowUp, Modifiers::empty()),
        (Named::Tab, Modifiers::empty()),
        (Named::Tab, Modifiers::CTRL),
    ] {
        stage.point(page(), button.x, button.y);
        stage.press(page());
        stage.release(page());
        let holds = iced_test::selector::is_focused;
        assert!(stage.find(page(), holds()).is_some(), "it was clicked");
        let said = stage.key(page(), key, modifiers);
        assert!(!said.is_empty(), "{key:?} leads nowhere");
        assert_eq!(stage.find(page(), holds()), None, "{key:?}");
    }
    // An input keeps it. Whoever types there may look at other titles.
    let input = Id::new(SEARCH_WINDOW_INPUT_ID);
    let input = stage.find(page(), input).unwrap().center();
    stage.point(page(), input.x, input.y);
    stage.press(page());
    stage.release(page());
    stage.key(page(), Named::ArrowDown, Modifiers::empty());
    let holds = iced_test::selector::is_focused();
    assert!(stage.find(page(), holds).is_some());
}

/// Without a title there is nothing that the keys could lead through. Tab goes
/// to every control then, and Enter presses the one that it reached.
#[tokio::test]
async fn the_keyboard_reaches_everything_while_there_is_no_title() {
    use super::super::search_dropdown::desktop_scope;
    use crate::common::input_focus::TextInputFocus;
    use ferrex_player_kit::focus;
    use iced::keyboard::{Modifiers, key::Named};
    let mut state = found(0);
    state.domains.search.state.escape_pending = true;
    let mut stage = Stage::new(1200.0, 800.0);
    let input = Id::new(SEARCH_WINDOW_INPUT_ID);
    {
        let way = "search-empty-switch";
        let page = || desktop_scope(&state, view(&state, false));
        let holder = |stage: &mut Stage| {
            stage.with(page(), |page, renderer, _| {
                let mut held = TextInputFocus::default();
                page.operate(renderer, &mut held);
                held.holder
            })
        };
        stage.operate(page(), focus::on::<()>(input.clone()));
        let mut reached = Vec::new();
        for _ in 0..30 {
            stage.key(page(), Named::Tab, Modifiers::empty());
            reached.extend(holder(&mut stage));
            if reached.last() == Some(&input) {
                break;
            }
        }
        for control in [
            "search-history-action",
            "search-pop-out-action",
            "search-lookup-action",
            "search-close-action",
            "search-tab:Series",
            way,
            SEARCH_WINDOW_INPUT_ID,
        ] {
            let control = Id::new(control);
            assert!(reached.contains(&control), "{control:?}: {reached:?}");
        }
        stage.operate(page(), focus::on::<()>(way));
        let said = stage.key(page(), Named::Enter, Modifiers::empty());
        assert!(matches!(
            &said[..],
            [Message::Search(SearchMessage::SetMediaTab(_))]
        ));
    }

    state
        .domains
        .search
        .state
        .fail(Attempt::Search, "No answer.");
    let page = || window(&state, true);
    stage.operate(page(), focus::on::<()>("alert-dismiss"));
    stage.key(page(), Named::Tab, Modifiers::empty());
    let send = stage.key(page(), Named::Enter, Modifiers::empty());
    assert!(matches!(
        send[..],
        [Message::Search(SearchMessage::ExecuteSearch)]
    ));
    stage.key(page(), Named::Tab, Modifiers::empty());
    let dismiss = stage.key(page(), Named::Enter, Modifiers::empty());
    assert!(matches!(
        dismiss[..],
        [Message::Ui(UiMessage::Feedback(
            crate::domains::ui::feedback_ui::FeedbackMessage::DismissAlert(_)
        ))]
    ));
}

#[tokio::test]
async fn a_problem_comes_and_goes_without_moving_the_titles() {
    let mut state = found(30);
    let mut stage = Stage::new(900.0, 700.0);
    // Beside the cards, which scroll on their own.
    stage.point(window(&state, true), 890.0, 600.0);
    stage.wheel(window(&state, true), 40.0);
    // The first title in sight, and where it ends.
    let first = |stage: &mut Stage, state: &State| {
        (0..30).find_map(|at| {
            let name = Id::from(format!("search-result:{at}"));
            let place = stage.find(window(state, true), name)?;
            Some((at, place.y + place.height))
        })
    };
    let (at, end) = first(&mut stage, &state).unwrap();
    assert!(at > 0, "it did not scroll");
    state.domains.search.state.error = Some("No answer.".into());
    // An automatic request leaves input and scrolling available.
    state.domains.search.state.background_request = true;
    let (still, lower) = first(&mut stage, &state).unwrap();
    assert_eq!(still, at);
    assert_eq!(lower, end);
    state.domains.search.state.background_request = false;
    let said = stage.key(
        window(&state, true),
        iced::keyboard::key::Named::Escape,
        iced::keyboard::Modifiers::empty(),
    );
    let [Message::Ui(UiMessage::Feedback(dismiss))] = &said[..] else {
        panic!("{said:?}")
    };
    drop(crate::domains::ui::feedback_ui::update_feedback_ui(
        &mut state,
        dismiss.clone(),
    ));
    assert_eq!(first(&mut stage, &state), Some((at, end)));
    state.domains.search.state.error = None;
    assert_eq!(first(&mut stage, &state), Some((at, end)));
}

#[tokio::test]
async fn an_empty_kind_of_titles_offers_the_other_one() {
    let state = found(0);
    let mut stage = Stage::new(900.0, 700.0);
    let other = Id::new("search-empty-switch");
    let other = stage.find(view(&state, false), other).unwrap().center();
    stage.point(view(&state, false), other.x, other.y);
    stage.press(view(&state, false));
    let said = stage.release(view(&state, false));
    let [Message::Search(SearchMessage::SetMediaTab(tab))] = said[..] else {
        panic!("{said:?}");
    };
    assert_eq!(tab, SearchMediaTab::Series);
}
