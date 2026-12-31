use super::*;
use crate::{
    domains::ui::{
        library_ui::{LibraryUiMessage, all_libraries, browse_query_view},
        tabs::TabId,
        types::ViewState,
        views::{
            browse_controls::{Menu, update},
            header::view_header,
        },
    },
    infra::design_tokens::{ScalingContext, SizeProvider},
    testing::stage::{Stage, walk::Walk},
};
use ferrex_core::player_prelude::LibraryId;
use futures::StreamExt;
use iced::{
    Rectangle, Size,
    keyboard::{Modifiers, key::Named},
    widget::Id,
};

fn browse() -> State {
    let mut state = State::new("http://127.0.0.1:9".into());
    state.domains.ui.state.scope = Scope::BrowseAll;
    state.domains.ui.state.view = ViewState::Library;
    state
}

#[tokio::test]
async fn only_apply_changes_the_library_query() {
    let mut state = browse();
    for kind in [None, Some(LibraryType::Movies), Some(LibraryType::Series)] {
        if let Some(kind) = kind {
            let id = LibraryId::new();
            state.tab_manager.register_library(id, kind);
            assert!(state.tab_manager.set_active_tab(TabId::Library(id)));
            state.domains.ui.state.scope = Scope::Library(id);
            crate::domains::ui::library_ui::query_state::project(&mut state);
            assert_eq!(genres(&state), UiGenre::for_library_type(kind));
        } else {
            let all = genres(&state);
            assert!(
                all.contains(&UiGenre::Kids) && all.contains(&UiGenre::Action)
            );
            assert!(
                all.windows(2)
                    .all(|pair| pair[0].api_name() < pair[1].api_name())
            );
        }
        let before = browse_query_view(&state).unwrap().draft;
        drop(update(&mut state, Message::Toggle(Menu::Filters)));
        for edit in [
            Edit::Genre(UiGenre::Drama),
            Edit::Genre(UiGenre::Comedy),
            Edit::Genre(UiGenre::Comedy),
            Edit::ParentalRating("UNRATED"),
            Edit::ParentalRating("PG"),
            Edit::Decade(Some(UiDecade::Y1980s)),
            Edit::Resolution(UiResolution::HD720),
            Edit::WatchStatus(UiWatchStatus::Unwatched),
        ] {
            let result = update(&mut state, Message::EditFilters(edit));
            assert_eq!(result.task.units(), 0);
        }
        let pending = browse_query_view(&state).unwrap().draft;
        assert!(pending.genres.is_empty() && pending.year_range.is_none());
        drop(update(&mut state, Message::ApplyFilters));
        let submitted = browse_query_view(&state).unwrap().draft;
        assert_eq!(submitted.genres, ["Drama"]);
        assert_eq!(submitted.content_ratings, ["PG", "UNRATED"]);
        assert_eq!(submitted.year_range.unwrap().min, 1980);
        assert_eq!(submitted.resolution_range.unwrap().max, 960);
        assert!(submitted.watch_status.is_some());
        assert_eq!(submitted.sort, before.sort);
        assert_eq!(submitted.order, before.order);
        assert_eq!(submitted.media_type, before.media_type);
        for end in [Message::Close, Message::ApplyFilters] {
            drop(update(&mut state, Message::Toggle(Menu::Filters)));
            drop(update(&mut state, Message::EditFilters(Edit::Clear)));
            assert_eq!(
                browse_query_view(&state).unwrap().draft.genres,
                ["Drama"]
            );
            let apply = matches!(end, Message::ApplyFilters);
            drop(update(&mut state, end));
            let after = browse_query_view(&state).unwrap().draft;
            assert_eq!(after.genres.is_empty(), apply);
            assert_eq!(after.content_ratings.is_empty(), apply);
            assert_eq!(after.year_range.is_none(), apply);
            assert_eq!(after.resolution_range.is_none(), apply);
            assert_eq!(after.watch_status.is_none(), apply);
        }
    }
}

#[tokio::test]
async fn switching_libraries_discards_the_open_editor() {
    let mut state = browse();
    drop(update(&mut state, Message::Toggle(Menu::Filters)));
    drop(update(
        &mut state,
        Message::EditFilters(Edit::Genre(UiGenre::Drama)),
    ));
    let id = LibraryId::new();
    state.tab_manager.register_library(id, LibraryType::Series);
    assert!(state.tab_manager.set_active_tab(TabId::Library(id)));
    state.domains.ui.state.scope = Scope::Library(id);
    crate::domains::ui::views::browse_controls::synchronize(&mut state);
    assert!(
        state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_controls
            .menu
            .is_none()
    );
    drop(update(&mut state, Message::ApplyFilters));
    assert!(browse_query_view(&state).unwrap().draft.genres.is_empty());
    assert!(all_libraries::draft_spec(&state).genres.is_empty());
}

async fn dispatch(
    stage: &mut Stage,
    state: &mut State,
    events: Vec<UiMessage>,
) {
    for event in events {
        if let UiMessage::Library(LibraryUiMessage::BrowseControls(action)) =
            event
        {
            let task = update(state, action).task;
            if let Some(mut steps) = iced_runtime::task::into_stream(task) {
                while let Some(step) = steps.next().await {
                    if let iced_runtime::Action::Widget(step) = step {
                        stage.operate(view_header(state), step);
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn popup_keeps_its_actions_and_keyboard_in_view() {
    let mut state = browse();
    // Clear all is enabled, but Enter on opening must expand Genres.
    state.domains.ui.state.selected_genres.push(UiGenre::Drama);
    let mut stage = Stage::new(1280., 800.);
    for (width, height, scale) in [
        (1280., 800., 1.),
        (900., 560., 1.5),
        (400., 390., 1.5),
        (400., 360., 1.5),
        (400., 360., 2.),
        (400., 360., 3.),
    ] {
        let size = Size::new(width, height);
        stage.reset(size);
        state.window_size = size;
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        drop(update(&mut state, Message::Toggle(Menu::Filters)));
        let bounds = |stage: &mut Stage, state: &State, name: &'static str| {
            stage
                .find(view_header(state), Id::new(name))
                .unwrap_or_else(|| panic!("missing {name} at {size:?}"))
        };
        let before = bounds(&mut stage, &state, "browse-filter-panel");
        let window = Rectangle::with_size(size);
        assert!(before.is_within(&window));
        assert!(bounds(&mut stage, &state, FIRST).is_within(&before));
        if width == 1280. {
            assert!(before.y >= 128. && before.width < width / 2.);
        }
        let events =
            stage.key(view_header(&state), Named::Enter, Modifiers::empty());
        dispatch(&mut stage, &mut state, events).await;
        let panel = bounds(&mut stage, &state, "browse-filter-panel");
        assert!(panel.is_within(&window));
        let apply = bounds(&mut stage, &state, "browse-filter-apply");
        assert!(apply.is_within(&panel));
        let events = stage.key(
            view_header(&state),
            Named::ArrowDown,
            Modifiers::empty(),
        );
        dispatch(&mut stage, &mut state, events).await;
        let first = bounds(&mut stage, &state, "browse-genre-Action");
        assert!(first.is_within(&panel) && first.height >= 30. * scale - 1.);
        for modifiers in [Modifiers::empty(), Modifiers::SHIFT] {
            for _ in 0..36 {
                let events =
                    stage.key(view_header(&state), Named::Tab, modifiers);
                dispatch(&mut stage, &mut state, events).await;
                let seen = stage
                    .with(view_header(&state), |page, renderer, _| {
                        Walk::new(page, renderer, size).sees()
                    });
                assert_eq!(
                    seen,
                    Some(true),
                    "a Tab stop is hidden at {size:?}"
                );
            }
        }
        assert_eq!(bounds(&mut stage, &state, "browse-filter-apply"), apply);
        // Open the last row from below a long list of chips. No manual
        // scrolling should be needed to reach the first watch option.
        stage.operate(
            view_header(&state),
            ferrex_player_kit::focus::on::<()>("browse-watched"),
        );
        let events =
            stage.key(view_header(&state), Named::Enter, Modifiers::empty());
        dispatch(&mut stage, &mut state, events).await;
        let header = bounds(&mut stage, &state, "browse-watched");
        assert!(header.height >= 42. * scale - 1.);
        let events = stage.key(
            view_header(&state),
            Named::ArrowDown,
            Modifiers::empty(),
        );
        dispatch(&mut stage, &mut state, events).await;
        let any = bounds(&mut stage, &state, "browse-watched-Any");
        if scale <= 1.5 {
            assert!(header.y + header.height <= any.y + 1.);
        }
        assert!(any.height >= 36. * scale - 1., "{any:?} at {size:?}");
        assert!(
            stage
                .find(view_header(&state), Id::new("browse-genre-Action"))
                .is_none()
        );
        let events =
            stage.key(view_header(&state), Named::Escape, Modifiers::empty());
        dispatch(&mut stage, &mut state, events).await;
        assert!(
            stage
                .find(view_header(&state), Id::new("browse-filter-panel"))
                .is_none()
        );
        assert_eq!(state.domains.ui.state.selected_genres, [UiGenre::Drama]);
    }
}
