//! Regression over the production toolbar and native overlay, using existing
//! disposable collection fixtures and Iced's renderer/input test facilities.
use super::*;
use crate::domains::ui::collections;
use iced::{
    Size,
    advanced::{
        renderer::Headless,
        widget::{Operation, operation::Focusable},
    },
    widget::Space,
};
use iced_test::{
    Selector,
    core::{clipboard, mouse},
    runtime::{UserInterface, user_interface},
};

fn bounds(
    ui: &mut UserInterface<'_, UiMessage, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    id: &str,
) -> iced::Rectangle {
    let mut selector = Selector::find(iced::widget::Id::from(id.to_owned()));
    ui.operate(
        renderer,
        &mut iced::advanced::widget::operation::black_box(&mut selector),
    );
    let iced::advanced::widget::operation::Outcome::Some(Some(target)) =
        selector.finish()
    else {
        panic!("missing {id}")
    };
    target.visible_bounds().expect("visible native target")
}

/// The row as the page of the collection shows it, with its open panel.
fn page(state: &State, id: CollectionId, width: f32) -> Element<'_, UiMessage> {
    let tab = collections::collections_tab(state).unwrap();
    let workspace = &tab.workspaces[&id];
    let detail = &workspace.published().unwrap().detail;
    super::super::view(state, detail, Some(workspace), width, false)
}

/// The page in a window, below something as high as the header.
fn window(
    state: &State,
    id: CollectionId,
    size: Size,
) -> Element<'_, UiMessage> {
    let row = page(state, id, size.width - 32.0);
    container(iced::widget::column![Space::new().height(64.0), row])
        .padding(16)
        .into()
}

/// The places of all controls that take the keyboard.
#[derive(Default)]
struct Stops(Vec<iced::Rectangle>);

impl Operation for Stops {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        children(self);
    }

    fn focusable(
        &mut self,
        _: Option<&iced::widget::Id>,
        bounds: iced::Rectangle,
        _: &mut dyn Focusable,
    ) {
        self.0.push(bounds);
    }
}

#[tokio::test]
async fn picking_one_option_reveals_the_results_and_typing_keeps_the_field_open()
 {
    use collections::{model::CollectionViewOrder, update_collections_ui};
    use ferrex_core::api::types::collections::CollectionMediaKind;

    let (mut state, id, _) = collections::hydration::tests::fixture(2).await;
    let choose = |command| CollectionsMessage::Workspace {
        collection_id: id,
        command,
    };
    let open = |state: &mut State, panel| {
        drop(update_collections_ui(
            state,
            CollectionsMessage::Toolbar {
                collection_id: id,
                action: A::Open(panel),
            },
        ));
    };
    let panel = |state: &State| {
        collections::collections_tab(state).unwrap().workspaces[&id]
            .toolbar_panel
    };
    let cases = [
        (
            P::Filters,
            choose(C::MediaKind(Some(CollectionMediaKind::Episode))),
        ),
        (
            P::Sort,
            choose(C::Order(CollectionViewOrder::TitleAscending)),
        ),
        (
            P::More,
            CollectionsMessage::ChangeViewMode {
                collection_id: id,
                mode: ViewMode::Wide,
            },
        ),
        (P::Filters, choose(C::ResetView)),
    ];
    for (menu, selection) in cases {
        open(&mut state, menu);
        assert_eq!(panel(&state), Some(menu));
        drop(update_collections_ui(&mut state, selection));
        assert_eq!(panel(&state), None);
    }
    open(&mut state, P::Query);
    for query in ["A", "Ar", ""] {
        drop(update_collections_ui(
            &mut state,
            choose(C::Query(query.into())),
        ));
        assert_eq!(panel(&state), Some(P::Query));
    }
}

/// However narrow the row is, its controls stay inside it beside each other,
/// and the name keeps some room.
#[tokio::test]
async fn the_row_has_room_for_every_control_it_shows() {
    ferrex_player_kit::typeface::bring();
    let (mut state, id, _) = collections::hydration::tests::fixture(2).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .expect("a graphics driver");
    let title = {
        let tab = collections::collections_tab(&state).unwrap();
        let published = tab.workspaces[&id].published().unwrap();
        published.detail.summary.title.clone()
    };
    for editing in [false, true] {
        if editing {
            let _ = collections::update_collections_ui(
                &mut state,
                CollectionsMessage::Workspace {
                    collection_id: id,
                    command: C::BeginEdit,
                },
            );
        }
        for scale in [1.0, 1.5] {
            state.domains.ui.state.scaling_context.set_user_scale(scale);
            crate::domains::settings::update::refresh_scaled_runtime(
                &mut state,
            );
            for units in [320, 400, 520, 640, 760, 880, 1000, 1240, 1880] {
                let what = format!("{units} units at {scale}, {editing}");
                let width = units as f32 * scale;
                let mut ui = UserInterface::build(
                    page(&state, id, width),
                    Size::new(width, 200.0),
                    user_interface::Cache::default(),
                    &mut renderer,
                );
                let mut stops = Stops::default();
                ui.operate(&renderer, &mut stops);
                let mut stops = stops.0;
                assert!(stops.len() >= 2, "{what}: {stops:?}");
                stops.sort_by(|one, other| one.x.total_cmp(&other.x));
                for pair in stops.windows(2) {
                    assert!(
                        pair[0].x + pair[0].width <= pair[1].x + 0.5,
                        "{what}: {pair:?}"
                    );
                    let apart = pair[0].center_y() - pair[1].center_y();
                    assert!(apart.abs() <= 2.0, "{what}: {pair:?}");
                }
                let last = stops[stops.len() - 1];
                assert!(last.x + last.width <= width + 0.5, "{what}: {last:?}");
                let mut name = Selector::find(title.as_str());
                ui.operate(
                    &renderer,
                    &mut iced::advanced::widget::operation::black_box(
                        &mut name,
                    ),
                );
                let iced::advanced::widget::operation::Outcome::Some(Some(
                    name,
                )) = name.finish()
                else {
                    panic!("{what}: no name")
                };
                let name = name.bounds();
                assert!(
                    name.width >= 139.0 * scale
                        && name.x + name.width <= stops[0].x + 0.5,
                    "{what}: {name:?} before {:?}",
                    stops[0]
                );
            }
        }
    }
}

#[tokio::test]
#[ignore = "native renderer; isolated XDG and explicit capture directory required"]
async fn native_collection_popup_attaches_to_actual_trigger_and_keeps_add_reachable()
 {
    let output = std::path::PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit capture directory"),
    );
    std::fs::create_dir_all(&output).unwrap();
    let (mut state, id, _) = collections::hydration::tests::fixture(2).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    let _ = collections::update_collections_ui(
        &mut state,
        CollectionsMessage::Workspace {
            collection_id: id,
            command: C::BeginEdit,
        },
    );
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
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(lucide_icons::lucide_font_bytes().into());
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .unwrap();
    let mut observations = Vec::new();
    for (name, size, scale, panel, origin) in [
        (
            "roomy-actions",
            Size::new(1280.0, 900.0),
            1.0,
            P::Actions,
            P::Actions,
        ),
        (
            "roomy-filters",
            Size::new(1280.0, 900.0),
            1.0,
            P::Filters,
            P::Filters,
        ),
        (
            "nested-changes",
            Size::new(1280.0, 900.0),
            1.0,
            P::Changes,
            P::Actions,
        ),
        (
            "compact150-actions",
            Size::new(400.0, 360.0),
            1.5,
            P::Actions,
            P::Actions,
        ),
    ] {
        state.window_size = size;
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
        let _ = collections::update_collections_ui(
            &mut state,
            CollectionsMessage::Toolbar {
                collection_id: id,
                action: A::Close,
            },
        );
        // Below an open panel nothing of the row can be found.
        let trigger = bounds(
            &mut UserInterface::build(
                window(&state, id, size),
                size,
                user_interface::Cache::default(),
                &mut renderer,
            ),
            &renderer,
            origin.trigger(),
        );
        let _ = collections::update_collections_ui(
            &mut state,
            CollectionsMessage::Toolbar {
                collection_id: id,
                action: A::Open(origin),
            },
        );
        if panel != origin {
            let _ = collections::update_collections_ui(
                &mut state,
                CollectionsMessage::Toolbar {
                    collection_id: id,
                    action: A::Open(panel),
                },
            );
        }
        let mut ui = UserInterface::build(
            window(&state, id, size),
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let panel_bounds =
            bounds(&mut ui, &renderer, "collection-toolbar-panel");
        let margin = space::TINY * scale;
        assert!(
            (panel_bounds.x
                - trigger
                    .x
                    .min(size.width - panel_bounds.width - margin)
                    .max(margin))
            .abs()
                < 2.0,
            "{name}: popup must follow trigger and clamp, not toolbar left"
        );
        assert!(
            panel_bounds.x >= 0.0
                && panel_bounds.y >= 0.0
                && panel_bounds.x + panel_bounds.width <= size.width + 0.1
                && panel_bounds.y + panel_bounds.height <= size.height + 0.1,
            "{name}: panel stays inside viewport"
        );
        let mut messages = Vec::new();
        if panel == P::Actions {
            let target = "collection-toolbar-menu-Add titles";
            let add = bounds(&mut ui, &renderer, target);
            let mut focus = iced::advanced::widget::operation::focusable::focus(
                iced::widget::Id::new(target),
            );
            ui.operate(&renderer, &mut focus);
            let key =
                iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter);
            ui.update(
                &[iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: iced::keyboard::key::Physical::Unidentified(
                        iced::keyboard::key::NativeCode::Unidentified,
                    ),
                    location: iced::keyboard::Location::Standard,
                    modifiers: iced::keyboard::Modifiers::empty(),
                    text: None,
                    repeat: false,
                })],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            assert!(
                matches!(messages.as_slice(),[UiMessage::Collections(CollectionsMessage::Candidates { collection_id,action:collections::candidates::CandidateAction::Open })] if *collection_id==id),
                "{name}: keyboard Add must remain reachable: {messages:?}"
            );
            messages.clear();
            ui.update(
                &[
                    iced::Event::Mouse(mouse::Event::ButtonPressed(
                        mouse::Button::Left,
                    )),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(
                        mouse::Button::Left,
                    )),
                ],
                mouse::Cursor::Available(add.center()),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            assert!(
                matches!(messages.as_slice(),[UiMessage::Collections(CollectionsMessage::Candidates { collection_id,action:collections::candidates::CandidateAction::Open })] if *collection_id==id),
                "{name}: pointer Add must remain reachable: {messages:?}"
            );
        }
        let mut rgba = Vec::new();
        for _ in 0..3 {
            ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut Vec::new(),
            );
            ui.draw(
                &mut renderer,
                &crate::domains::ui::theme::MediaServerTheme::theme(),
                &iced::advanced::renderer::Style {
                    text_color: iced::Color::from_rgb8(242, 242, 235),
                },
                mouse::Cursor::Unavailable,
            );
            rgba = <iced::Renderer as Headless>::screenshot(
                &mut renderer,
                Size::new(size.width as u32, size.height as u32),
                1.0,
                iced::Color::from_rgb8(10, 17, 23),
            );
        }
        ::image::save_buffer_with_format(
            output.join(format!("{name}.png")),
            &rgba,
            size.width as u32,
            size.height as u32,
            ::image::ColorType::Rgba8,
            ::image::ImageFormat::Png,
        )
        .unwrap();
        observations.push(serde_json::json!({"case":name,"trigger":{"x":trigger.x,"y":trigger.y,"width":trigger.width,"height":trigger.height},"panel":{"x":panel_bounds.x,"y":panel_bounds.y,"width":panel_bounds.width,"height":panel_bounds.height},"native_add_input":panel==P::Actions}));
    }
    std::fs::write(
        output.join("geometry.json"),
        serde_json::to_vec_pretty(&observations).unwrap(),
    )
    .unwrap();
}
