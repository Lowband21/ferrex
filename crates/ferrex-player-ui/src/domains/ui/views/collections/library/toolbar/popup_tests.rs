//! Regression over the production toolbar and native overlay, using existing
//! disposable collection fixtures and Iced's renderer/input test facilities.
use super::*;
use iced::advanced::{renderer::Headless, widget::Operation};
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

#[tokio::test]
#[ignore = "native renderer; isolated XDG and explicit capture directory required"]
async fn native_collection_popup_attaches_to_actual_trigger_and_keeps_add_reachable()
 {
    use crate::domains::ui::collections::{
        self, state::CollectionToolbarAction as A,
    };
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
        let workspace =
            &collections::collections_tab(&state).unwrap().workspaces[&id];
        let detail = &workspace.published().unwrap().detail;
        let area = Size::new(size.width - 32.0, size.height - 96.0);
        let bar =
            super::super::controls::bar(&state, detail, Some(workspace), area);
        let element: Element<'_, UiMessage> = container(iced::widget::column![
            Space::new().height(64.0),
            with_panel(bar, &state, detail, Some(workspace), area)
        ])
        .padding(16)
        .into();
        let mut ui = UserInterface::build(
            element,
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let trigger = bounds(&mut ui, &renderer, origin.trigger());
        let panel_bounds =
            bounds(&mut ui, &renderer, "collection-toolbar-panel");
        assert!(
            (panel_bounds.y - trigger.y - trigger.height - 8.0 * scale).abs()
                < 0.1,
            "{name}: popup must attach below actual trigger: {trigger:?} / {panel_bounds:?}"
        );
        assert!(
            (panel_bounds.x
                - trigger
                    .x
                    .min(size.width - panel_bounds.width - 8.0 * scale)
                    .max(8.0 * scale))
            .abs()
                < 0.1,
            "{name}: popup must follow trigger and clamp, not toolbar left"
        );
        assert!(
            panel_bounds.x >= 0.0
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
