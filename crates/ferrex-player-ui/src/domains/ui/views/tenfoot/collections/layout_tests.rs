use super::*;
use crate::{
    common::focus::SpatialDirection,
    domains::ui::{shell_ui, windows::WindowKind},
    infra::{
        constants::layout::{calculations::ScaledLayout, grid},
        design_tokens::{ScalingContext, SizeProvider},
    },
    state::InterfaceMode,
};
use futures::StreamExt;
use iced::{
    advanced::{
        renderer::Headless,
        widget::{Operation, operation},
    },
    widget::Id,
};
use iced_runtime::{Action, UserInterface, user_interface::Cache};
use iced_test::Selector;

#[path = "handoff_tests.rs"]
mod handoff_tests;

fn tab_mut(
    state: &mut State,
) -> &mut crate::domains::ui::tabs::CollectionsTabState {
    use crate::domains::ui::tabs::{TabId, TabState};
    let Some(TabState::Collections(tab)) =
        state.tab_manager.get_tab_mut(TabId::Collections)
    else {
        panic!("collection fixture tab");
    };
    tab
}

fn resize(state: &mut State, width: f32, height: f32, scale: f32) {
    state.window_size = iced::Size::new(width, height);
    state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(scale));
    state.domains.ui.state.scaled_layout =
        ScaledLayout::new(scale, grid::EFFECTIVE_SPACING);
}

async fn fixture(count: usize) -> (State, CollectionId) {
    let (mut state, id, _) =
        collections::hydration::tests::fixture(count).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    state.interface_mode = InterfaceMode::TenFoot;
    state.domains.ui.state.scope = shell_ui::Scope::Collections;
    state
        .tab_manager
        .set_active_tab(crate::domains::ui::tabs::TabId::Collections);
    state.domains.ui.state.tenfoot_shell.header_focus = None;
    let main = iced::window::Id::unique();
    state.windows.set(WindowKind::Main, main);
    state.windows.focused = Some(main);
    let tab = tab_mut(&mut state);
    let source = tab.workspaces[&id].published().unwrap().clone();
    tab.load_state = CollectionsLoadState::Loaded;
    tab.detail_states
        .insert(id, CollectionDetailLoadState::Loaded(source.detail));
    (state, id)
}

fn leaf(state: &State) -> Element<'_, UiMessage> {
    let view = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => {
            super::super::detail(state, collection_id)
        }
        _ => super::super::view(state),
    };
    // The app shell mounts leaves in a Column. Keep that native host here;
    // a bare stateless leaf is not an initialized root widget tree.
    container(iced::widget::column![view])
        .id(input_focus::scope_id(
            state.windows.get(WindowKind::Main).unwrap(),
            state.focus.input_generation(),
        ))
        .height(Length::Fill)
        .width(Length::Fill)
        .into()
}

async fn renderer() -> iced::Renderer {
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../design/assets/fonts/Inter.ttf"
            ))
            .into(),
        );
    <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .expect("headless native renderer")
}

// Execute the production widget operations against the same retained native
// tree. In particular this exercises measured reveal, rather than calculating
// a second expected scroll offset in a test.
async fn task_outputs(
    ui: &mut UserInterface<'_, UiMessage, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    task: Task<DomainMessage>,
) -> Vec<UiMessage> {
    let mut messages = Vec::new();
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(action) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream.next(),
        )
        .await
        .expect("bounded native operation")
        {
            match action {
                Action::Widget(current) => {
                    let mut next = Some(current);
                    while let Some(mut current) = next.take() {
                        ui.operate(renderer, &mut current);
                        if let operation::Outcome::Chain(chain) =
                            current.finish()
                        {
                            next = Some(chain);
                        }
                    }
                }
                Action::Output(DomainMessage::Ui(message)) => {
                    messages.push(message)
                }
                Action::Output(DomainMessage::Focus(
                    crate::common::focus::FocusMessage::Request {
                        action, ..
                    },
                )) => {
                    // This fixture is the current main scope. Execute the same
                    // native focus operation rather than discarding the request.
                    let mut next = Some(action.operation());
                    while let Some(mut current) = next.take() {
                        ui.operate(renderer, &mut current);
                        if let operation::Outcome::Chain(chain) =
                            current.finish()
                        {
                            next = Some(chain);
                        }
                    }
                }
                Action::Output(DomainMessage::NoOp) => {}
                _ => panic!("unexpected side effect in native layout fixture"),
            }
        }
    }
    messages
}

async fn settle(
    state: &mut State,
    renderer: &mut iced::Renderer,
    mut cache: Cache,
    task: Task<DomainMessage>,
) -> Cache {
    let mut task = task;
    for _ in 0..8 {
        let mut ui = UserInterface::build(
            leaf(state),
            iced::Size::new(
                state.window_size.width,
                components::content_height(state),
            ),
            cache,
            renderer,
        );
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                std::time::Instant::now(),
            ))],
            iced::mouse::Cursor::Unavailable,
            renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        messages.extend(task_outputs(&mut ui, renderer, task).await);
        cache = ui.into_cache();
        if messages.is_empty() {
            return cache;
        }
        task = Task::batch(messages.into_iter().map(|message| match message {
            UiMessage::Shell(UiShellMessage::TenFoot(message)) => {
                shell_ui::tenfoot::update(state, message).task
            }
            // Redraw also reports native scroll demand. The selected layout
            // receipt already updates the retained viewport; metadata demand
            // is independently covered by the existing hydration tests.
            UiMessage::NoOp
            | UiMessage::Library(LibraryUiMessage::SurfaceScrolled(..))
            | UiMessage::Collections(M::MemberMediaScrolled(..)) => {
                Task::none()
            }
            message => {
                panic!("layout fixture must not activate {}", message.name())
            }
        }));
    }
    panic!("native layout receipts did not settle");
}

fn find<S: Selector + Send>(
    ui: &mut UserInterface<'_, UiMessage, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    selector: S,
) -> Option<S::Output>
where
    S::Output: Clone + Send,
{
    let mut operation = selector.find();
    ui.operate(renderer, &mut operation::black_box(&mut operation));
    match operation.finish() {
        operation::Outcome::Some(result) => result,
        _ => None,
    }
}

fn fully_visible(bounds: Rectangle, visible: Option<Rectangle>) {
    let visible = visible.expect("focused native target must be visible");
    assert!(
        (visible.width - bounds.width).abs() < 1.1
            && (visible.height - bounds.height).abs() < 1.1,
        "focused target is clipped: native={bounds:?}, visible={visible:?}"
    );
}

fn action_frame_inside_viewport(
    ui: &mut UserInterface<'_, UiMessage, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    key: &SemanticFocusKey,
    title: &str,
) {
    let action = find(ui, renderer, Id::from(nav::widget_id(key))).unwrap();
    fully_visible(action.bounds(), action.visible_bounds());
    let label = find(ui, renderer, title).unwrap();
    fully_visible(label.bounds(), label.visible_bounds());
    let pane = find(ui, renderer, Id::new(ACTIONS))
        .unwrap()
        .visible_bounds()
        .expect("action strip must be visible inside the outer toolbar");
    // Selector bounds are in unscrolled content coordinates; visible_bounds
    // carries the native translation into the actual clipped viewport.
    let bounds = action.visible_bounds().unwrap();
    assert!(
        bounds.x > pane.x
            && bounds.y > pane.y
            && bounds.x + bounds.width < pane.x + pane.width
            && bounds.y + bounds.height < pane.y + pane.height,
        "focused action frame must clear every clip edge: {title}: action={bounds:?}, pane={pane:?}"
    );
}

fn enter_does_not_activate(
    ui: &mut UserInterface<'_, UiMessage, iced::Theme, iced::Renderer>,
    renderer: &mut iced::Renderer,
) {
    let mut messages = Vec::new();
    ui.update(
        &iced_test::simulator::tap_key(
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter),
            None,
        )
        .into_iter()
        .collect::<Vec<_>>(),
        iced::mouse::Cursor::Unavailable,
        renderer,
        &mut iced::advanced::clipboard::Null,
        &mut messages,
    );
    assert!(
        messages
            .iter()
            .all(|message| matches!(message, UiMessage::NoOp)),
        "Enter on a read-only title must not reach the previously focused Edit action"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn d6_collections_native_directory_fits_short_body_and_keeps_virtual_window()
 {
    let (mut state, id) = fixture(0).await;
    state.domains.ui.state.view = ViewState::Library;
    let original =
        collections::collections_tab(&state).unwrap().summaries[0].clone();
    let tab = tab_mut(&mut state);
    tab.summaries = (0..200).map(|index| {
        let mut summary = original.clone();
        if index != 0 { summary.identity = ferrex_core::api::types::collections::CollectionIdentity::for_id(CollectionId(uuid::Uuid::from_u128(index))); }
        summary
    }).collect();
    let mut renderer = renderer().await;
    for (width, height, scale) in [
        (1920.0, 1080.0, 1.0),
        (960.0, 540.0, 3.0),
        (600.0, 1000.0, 1.0),
    ] {
        resize(&mut state, width, height, scale);
        drop(nav::prepare(&mut state));
        assert!(
            state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focus(collection_key(id))
        );
        let cache =
            settle(&mut state, &mut renderer, Cache::default(), Task::none())
                .await;
        let mut ui = UserInterface::build(
            leaf(&state),
            iced::Size::new(width, components::content_height(&state)),
            cache,
            &mut renderer,
        );
        let card = find(
            &mut ui,
            &renderer,
            Id::from(nav::widget_id(&collection_key(id))),
        )
        .unwrap();
        fully_visible(card.bounds(), card.visible_bounds());
        assert!(
            find(
                &mut ui,
                &renderer,
                Id::from(nav::widget_id(&collection_key(CollectionId(
                    uuid::Uuid::from_u128(199)
                ))))
            )
            .is_none(),
            "offscreen collection cards must remain unmounted"
        );
        let text = find(&mut ui, &renderer, original.title.as_str())
            .unwrap()
            .bounds();
        assert!(
            text.width > 0.0
                && text.height > 0.0
                && text.height <= card.bounds().height,
            "the directory identity needs actual native space: {text:?}, {card:?}"
        );
        if !constrained(&state) {
            assert!(find(&mut ui, &renderer, "Open collection").is_some());
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn d6_collections_native_long_title_actions_reflow_and_return_keep_identity()
 {
    let (mut state, id) = fixture(3).await;
    let mut source = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .published()
        .unwrap()
        .clone();
    source.detail.summary.title = "P3 Native Artwork Admin QA 2026-10-18: A collection with a long readable title".into();
    // Repeated media retains different occurrence identities through reflow.
    source.members[1].media_id = source.members[0].media_id;
    let member = source.members[1].clone();
    let tab = tab_mut(&mut state);
    tab.summaries[0] = source.detail.summary.clone();
    tab.detail_states
        .insert(id, CollectionDetailLoadState::Loaded(source.detail.clone()));
    tab.workspaces
        .get_mut(&id)
        .unwrap()
        .observe(source)
        .unwrap();
    library_surface::retained_mut(&mut state)
        .preferences
        .set(SurfaceId::Collection(id), ViewMode::Wide);
    resize(&mut state, 1920.0, 1080.0, 1.0);
    drop(nav::prepare(&mut state));
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(member_key(id, &member, "play"))
    );
    resize(&mut state, 960.0, 540.0, 3.0);
    drop(nav::prepare(&mut state));
    assert_eq!(
        state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&member_key(id, &member, "details"))
    );
    let mut renderer = renderer().await;
    // Reach the menu and then the control pane using the ordinary graph.
    drop(input(&mut state, SpatialAction::Move(SpatialDirection::Up)));
    let edit = nav::key("collection-controls", id.to_string(), "edit");
    assert!(
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(edit.clone()),
        "fixture must expose the real owned Edit handoff"
    );
    let mut cache =
        settle(&mut state, &mut renderer, Cache::default(), Task::none()).await;
    assert!(
        pages(&state, id) > 1,
        "native wrapped title must reproduce multiple readable bands"
    );
    {
        let mut ui = UserInterface::build(
            leaf(&state),
            iced::Size::new(960.0, components::content_height(&state)),
            cache,
            &mut renderer,
        );
        action_frame_inside_viewport(
            &mut ui,
            &renderer,
            &edit,
            "Edit in Desktop mode",
        );
        cache = ui.into_cache();
    }
    // Exercise both reveal edges through actual directional movement, without
    // activating an edit, sort or presentation action. Tight label bounds alone
    // previously passed while the painted focus frame hit the native clip edge.
    let actions = toolbar_actions(&state, id);
    for (direction, indices) in [
        (
            SpatialDirection::Left,
            (0..actions.len() - 1).rev().collect::<Vec<_>>(),
        ),
        (
            SpatialDirection::Right,
            (1..actions.len()).collect::<Vec<_>>(),
        ),
    ] {
        for index in indices {
            let task = input(&mut state, SpatialAction::Move(direction)).task;
            cache = settle(&mut state, &mut renderer, cache, task).await;
            let (key, title, _, _) = &actions[index];
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(key)
            );
            let mut ui = UserInterface::build(
                leaf(&state),
                iced::Size::new(960.0, components::content_height(&state)),
                cache,
                &mut renderer,
            );
            action_frame_inside_viewport(&mut ui, &renderer, key, title);
            cache = ui.into_cache();
        }
    }
    let last = pages(&state, id) - 1;
    for page in (0..=last).rev() {
        let task =
            input(&mut state, SpatialAction::Move(SpatialDirection::Up)).task;
        assert_eq!(
            state.domains.ui.state.tenfoot_library.focus.focused(),
            Some(&read_key(id, page, "edit"))
        );
        // Also cover the interval before layout/focus receipts run, when the
        // prior action is still natively focused in this retained widget tree.
        let mut pending = UserInterface::build(
            leaf(&state),
            iced::Size::new(960.0, components::content_height(&state)),
            cache,
            &mut renderer,
        );
        if page == last {
            let prior = find(&mut pending,&renderer,iced_test::selector::is_focused())
                .expect("the native Edit action must really be focused before the first title stop");
            assert!(
                matches!(prior,iced_test::selector::Target::Focusable {id:Some(id),..} if id==Id::from(nav::widget_id(&edit)))
            );
        }
        enter_does_not_activate(&mut pending, &mut renderer);
        cache = pending.into_cache();
        cache = settle(&mut state, &mut renderer, cache, task).await;
        let mut ui = UserInterface::build(
            leaf(&state),
            iced::Size::new(960.0, components::content_height(&state)),
            cache,
            &mut renderer,
        );
        let band = find(
            &mut ui,
            &renderer,
            input_focus::reveal_id(&read_key(id, page, "edit")),
        )
        .unwrap();
        fully_visible(band.bounds(), band.visible_bounds());
        enter_does_not_activate(&mut ui, &mut renderer);
        assert!(
            band.bounds().height <= components::content_height(&state) + 0.1
        );
        cache = ui.into_cache();
        drop(input(&mut state, SpatialAction::Activate));
        assert!(!shell_ui::tenfoot::editor_active(&state));
    }
    for _ in 0..=last {
        let task =
            input(&mut state, SpatialAction::Move(SpatialDirection::Down)).task;
        cache = settle(&mut state, &mut renderer, cache, task).await;
    }
    assert_eq!(
        state.domains.ui.state.tenfoot_library.focus.focused(),
        Some(&edit),
        "reading returns to its exact originating action"
    );
    let mut ui = UserInterface::build(
        leaf(&state),
        iced::Size::new(960.0, components::content_height(&state)),
        cache,
        &mut renderer,
    );
    let action =
        find(&mut ui, &renderer, Id::from(nav::widget_id(&edit))).unwrap();
    fully_visible(action.bounds(), action.visible_bounds());
    let action_window = action.bounds();
    drop(ui);
    // Desktop mode replaces this widget tree. A fresh native tree must reveal
    // the same selected action window without depending on a cached scrollbar.
    cache =
        settle(&mut state, &mut renderer, Cache::default(), Task::none()).await;
    let mut ui = UserInterface::build(
        leaf(&state),
        iced::Size::new(960.0, components::content_height(&state)),
        cache,
        &mut renderer,
    );
    let returned =
        find(&mut ui, &renderer, Id::from(nav::widget_id(&edit))).unwrap();
    fully_visible(returned.bounds(), returned.visible_bounds());
    assert!(
        (returned.bounds().x - action_window.x).abs() < 1.1
            && (returned.bounds().y - action_window.y).abs() < 1.1,
        "selected control window must be the same after native tree replacement"
    );
    cache = ui.into_cache();
    assert_eq!(
        poster_key(id, &member).item_identity,
        Some(occurrence_key(id, &member).0)
    );
    let task =
        input(&mut state, SpatialAction::Move(SpatialDirection::Down)).task;
    cache = settle(&mut state, &mut renderer, cache, task).await;
    let details = state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .unwrap()
        .clone();
    assert_eq!(details.region, format!("collection:{id}"));
    assert_eq!(details.action, "details");
    for action in ["details", "menu"] {
        let key = state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focused()
            .unwrap()
            .clone();
        assert_eq!(key.action, action);
        assert_eq!(
            key.entity, details.entity,
            "primary and menu retain the same occurrence"
        );
        let mut ui = UserInterface::build(
            leaf(&state),
            iced::Size::new(960.0, components::content_height(&state)),
            cache,
            &mut renderer,
        );
        let native =
            find(&mut ui, &renderer, Id::from(nav::widget_id(&key))).unwrap();
        fully_visible(native.bounds(), native.visible_bounds());
        cache = ui.into_cache();
        if action == "details" {
            let task =
                input(&mut state, SpatialAction::Move(SpatialDirection::Down))
                    .task;
            cache = settle(&mut state, &mut renderer, cache, task).await;
        }
    }
    let task = input(&mut state, SpatialAction::Activate).task;
    drop(task);
    assert!(state.domains.ui.state.poster_menu_open.is_some());
    let mut ui = UserInterface::build(
        leaf(&state),
        iced::Size::new(960.0, components::content_height(&state)),
        cache,
        &mut renderer,
    );
    assert!(
        find(&mut ui, &renderer, Id::from(nav::widget_id(&details))).is_some(),
        "an open title menu must retain its native member instead of replacing it with the heading pane"
    );
    cache = ui.into_cache();
    drop(input(&mut state, SpatialAction::Back));
    tab_mut(&mut state).detail_states.insert(
        id,
        CollectionDetailLoadState::Error(
            "Collection temporarily unavailable; retry its definition.".into(),
        ),
    );
    drop(nav::prepare(&mut state));
    for action in ["retry", "back"] {
        let key = nav::key("collection-controls", id.to_string(), action);
        assert!(
            state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focus(key.clone())
        );
        cache = settle(&mut state, &mut renderer, cache, Task::none()).await;
        let mut ui = UserInterface::build(
            leaf(&state),
            iced::Size::new(960.0, components::content_height(&state)),
            cache,
            &mut renderer,
        );
        let control =
            find(&mut ui, &renderer, Id::from(nav::widget_id(&key))).unwrap();
        fully_visible(control.bounds(), control.visible_bounds());
        cache = ui.into_cache();
    }
}

fn assert_scene_count(state: &State, label: &str) -> usize {
    let built = super::super::scene(state).targets.len();
    assert_eq!(super::super::scene_target_count(state), built, "{label}");
    built
}

fn published_members(
    state: &mut State,
    id: CollectionId,
) -> &mut Vec<CollectionMember> {
    &mut tab_mut(state)
        .workspaces
        .get_mut(&id)
        .unwrap()
        .published
        .as_mut()
        .unwrap()
        .members
}

#[tokio::test]
async fn scene_target_count_matches_every_detail_and_directory_scene() {
    use ferrex_core::{
        api::types::collections::CollectionPageInfo,
        player_prelude::{EpisodeID, MovieID, SeasonID, SeriesID},
    };
    let (mut state, id) = fixture(8).await;
    {
        let members = published_members(&mut state, id);
        members[0].media_id =
            MediaID::Season(SeasonID(uuid::Uuid::from_u128(1)));
        members[1].availability.status = Availability::Unavailable;
        members[2].media_id =
            MediaID::Episode(EpisodeID(uuid::Uuid::from_u128(2)));
        members[3].media_id =
            MediaID::Series(SeriesID(uuid::Uuid::from_u128(3)));
        members[4].media_id = MediaID::Movie(MovieID(uuid::Uuid::from_u128(4)));
    }
    let page = |cursor: Option<&str>| CollectionPageInfo {
        next_cursor: cursor.map(Into::into),
        limit: 50,
        total: 100,
    };
    let item_states = [
        None,
        Some(CollectionItemsState {
            page: Some(page(Some("next"))),
            load_state: CollectionItemsLoadState::Loaded,
            ..Default::default()
        }),
        Some(CollectionItemsState {
            page: Some(page(Some("next"))),
            load_state: CollectionItemsLoadState::LoadingMore,
            ..Default::default()
        }),
        Some(CollectionItemsState {
            page: Some(page(Some("next"))),
            load_state: CollectionItemsLoadState::Error("offline".into()),
            ..Default::default()
        }),
        Some(CollectionItemsState {
            page: Some(page(None)),
            load_state: CollectionItemsLoadState::Error("offline".into()),
            ..Default::default()
        }),
    ];
    state.domains.ui.state.view =
        ViewState::CollectionDetail { collection_id: id };
    let mut layouts = [false; 2];
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        library_surface::retained_mut(&mut state)
            .preferences
            .collections = mode;
        for (width, height, scale) in [
            (1440.0, 900.0, 1.0),
            (960.0, 540.0, 3.0),
            (600.0, 260.0, 1.0),
        ] {
            resize(&mut state, width, height, scale);
            layouts[usize::from(constrained(&state))] = true;
            for items in &item_states {
                match items {
                    Some(items) => tab_mut(&mut state)
                        .item_states
                        .insert(id, items.clone()),
                    None => tab_mut(&mut state).item_states.remove(&id),
                };
                assert_scene_count(
                    &state,
                    &format!("{mode:?} {width}x{height}"),
                );
            }
        }
    }
    assert_eq!(layouts, [true, true], "constrained and roomy detail");
    // Detail definition not loaded yet: Retry and Back only.
    let loaded = tab_mut(&mut state).detail_states.remove(&id).unwrap();
    for detail in [
        None,
        Some(CollectionDetailLoadState::Loading),
        Some(CollectionDetailLoadState::Error("offline".into())),
    ] {
        if let Some(detail) = detail {
            tab_mut(&mut state).detail_states.insert(id, detail);
        }
        assert_eq!(assert_scene_count(&state, "detail loading"), 2);
    }
    tab_mut(&mut state).detail_states.insert(id, loaded);
    // Directory with and without summaries.
    state.domains.ui.state.view = ViewState::Library;
    resize(&mut state, 1440.0, 900.0, 1.0);
    assert_scene_count(&state, "directory");
    let summaries = std::mem::take(&mut tab_mut(&mut state).summaries);
    assert_eq!(assert_scene_count(&state, "empty directory"), 3);
    tab_mut(&mut state).summaries = summaries;

    // A large collection in roomy Wide registers three targets per title.
    let (mut state, id) = fixture(500).await;
    state.domains.ui.state.view =
        ViewState::CollectionDetail { collection_id: id };
    library_surface::retained_mut(&mut state)
        .preferences
        .collections = ViewMode::Wide;
    resize(&mut state, 1440.0, 900.0, 1.0);
    assert!(!constrained(&state));
    assert!(assert_scene_count(&state, "500 members") >= 1500);
}
