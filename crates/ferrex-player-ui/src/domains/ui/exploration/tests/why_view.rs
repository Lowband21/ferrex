//! Native component checks using the existing disposable Discovery fixtures.
use super::super::{presentation::why as why_state, view::why};
use super::*;
use iced::advanced::{renderer::Headless, widget::Operation};
use iced::{
    Size,
    widget::{Space, column, container, text},
};
use iced_test::{
    Selector,
    core::{clipboard, mouse},
    runtime::{UserInterface, user_interface},
};

fn bounds(
    ui: &mut UserInterface<'_, DomainMessage, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    id: iced::widget::Id,
) -> iced::Rectangle {
    let mut selector = Selector::find(id);
    ui.operate(
        renderer,
        &mut iced::advanced::widget::operation::black_box(&mut selector),
    );
    let iced::advanced::widget::operation::Outcome::Some(Some(target)) =
        selector.finish()
    else {
        panic!("missing native target");
    };
    target.visible_bounds().expect("visible target")
}
fn key(key: iced::keyboard::key::Named) -> iced::Event {
    let key = iced::keyboard::Key::Named(key);
    iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: iced::keyboard::key::Physical::Unidentified(
            iced::keyboard::key::NativeCode::Unidentified,
        ),
        location: iced::keyboard::Location::Standard,
        modifiers: iced::keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    })
}
fn redraw() -> iced::Event {
    iced::Event::Window(iced::window::Event::RedrawRequested(
        std::time::Instant::now(),
    ))
}
fn traverse(
    ui: &mut UserInterface<'_, DomainMessage, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
) {
    let mut operation: Box<dyn Operation> = Box::new(
        iced::advanced::widget::operation::focusable::focus_next::<()>(),
    );
    loop {
        ui.operate(renderer, operation.as_mut());
        match operation.finish() {
            iced::advanced::widget::operation::Outcome::Chain(next) => {
                operation = next
            }
            _ => break,
        }
    }
}
fn scene(state: &State, scale: f32) -> iced::Element<'_, DomainMessage> {
    // Only the new decorator is under test; the shared production card call site
    // remains foundation-owned. This native fixture is not journey acceptance.
    let content = container(column![
        Space::new().height(76.0 * scale),
        text("Catalog title 0").size(24.0 * scale),
        text("The catalog synopsis remains visible beneath the Why overlay.")
            .size(16.0 * scale)
    ])
    .padding(20.0 * scale)
    .width(680.0 * scale)
    .height(584.0 * scale)
    .style(|_| container::Style {
        background: Some(iced::Color::from_rgb8(19, 33, 40).into()),
        ..Default::default()
    });
    container(column![
        Space::new().height(36.0 * scale),
        why::card(state, ids()[0], content.into(), scale)
    ])
    .padding(16.0 * scale)
    .into()
}
fn apply(
    state: &mut State,
    messages: Vec<DomainMessage>,
) -> Vec<Task<DomainMessage>> {
    messages
        .into_iter()
        .filter_map(|m| match m {
            DomainMessage::Ui(UiMessage::Exploration(
                Message::Presentation(m),
            )) => Some(update(state, Message::Presentation(m)).task),
            other => panic!("unexpected component message {other:?}"),
        })
        .collect()
}

#[tokio::test]
#[ignore = "native renderer; isolated XDG and explicit capture directory required"]
async fn discovery_why_native_focus_crossing_pin_escape_and_viewport() {
    let output = std::path::PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("explicit capture directory"),
    );
    std::fs::create_dir_all(&output).unwrap();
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
    for (name, size, scale, rationale) in [
        ("why-unavailable", Size::new(740.0, 850.0), 1.0, false),
        ("why-matching", Size::new(740.0, 850.0), 1.0, true),
        ("why-compact150", Size::new(400.0, 360.0), 1.5, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, api) =
            fixture(&dir.path().join("why-native.json")).await;
        let mut op = start(&mut state, &api).await;
        if rationale {
            if scale > 1.0 {
                op.record.proposal.as_mut().unwrap().choices[0].title = "A very long catalog title that must wrap without hiding Pin or Close".into();
            }
            op.record.proposal.as_mut().unwrap().choices[0].selection_rationale = Some(DiscoverySelectionRationale {
                version: 1, text: "Disposable exact-title rationale with enough detail to exercise native wrapping.".into(),
                caveat: Some("Disposable matching caveat; this is fixture evidence, not provider output.".into()),
                basis: vec![DiscoveryRationaleBasis::Catalog], evidence_handles: vec![],
            });
            state.domains.ui.state.exploration.current = Some(op);
            show_results(&mut state, true);
        }
        let target = why_state::target(&state, ids()[0]).unwrap();
        let trigger_id = why::trigger_id(&target);
        let mut cache = user_interface::Cache::default();
        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        let trigger = bounds(&mut ui, &renderer, trigger_id.clone());
        assert!(
            (trigger.width - 44.0 * scale).abs() < 0.1
                && (trigger.height - 44.0 * scale).abs() < 0.1
        );
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::focusable::focus::<()>(
                trigger_id.clone(),
            ),
        );
        let mut messages = Vec::new();
        ui.update(
            &[redraw()],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        drop(apply(&mut state, messages));
        assert!(
            why_state::evidence(&state).is_some(),
            "{name}: actual native focus opens Why"
        );

        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        let panel = bounds(&mut ui, &renderer, why::panel_id(&target));
        let close = bounds(&mut ui, &renderer, why::close_id(&target));
        assert!(
            (close.height - 44.0 * scale).abs() < 0.1
                && close.y >= panel.y
                && close.y + close.height <= panel.y + panel.height + 0.1,
            "{name}: complete Close target stays visible: {close:?} / {panel:?}"
        );
        assert!(
            panel.x >= 0.0
                && panel.y >= 0.0
                && panel.x + panel.width <= size.width + 0.1
                && panel.y + panel.height <= size.height + 0.1,
            "{name}: viewport-bound overlay {panel:?}"
        );
        if !rationale {
            assert!(
                panel.height < 250.0 * scale,
                "{name}: missing evidence is content-sized: {panel:?}"
            );
        }
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::focusable::unfocus::<()>(),
        );
        let mut messages = Vec::new();
        ui.update(
            &[redraw()],
            mouse::Cursor::Available(trigger.center()),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        drop(apply(&mut state, messages));
        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        let gap = iced::Point::new(
            trigger.center_x(),
            trigger.y + trigger.height + 3.0 * scale,
        );
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Mouse(mouse::Event::CursorMoved {
                position: gap,
            })],
            mouse::Cursor::Available(gap),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        let delayed = apply(&mut state, messages);
        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        let inside = iced::Point::new(panel.center_x(), panel.y + 8.0 * scale);
        let mut messages = Vec::new();
        ui.update(
            &[iced::Event::Mouse(mouse::Event::CursorMoved {
                position: inside,
            })],
            mouse::Cursor::Available(inside),
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        drop(apply(&mut state, messages));
        for task in delayed {
            for message in outputs(task).await {
                drop(crate::update::update(&mut state, message));
            }
        }
        assert!(
            why_state::evidence(&state).is_some(),
            "{name}: actual overlay crossing survives delayed leave"
        );

        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        // Native tab traversal reaches trigger, then the overlay's Pin control.
        traverse(&mut ui, &renderer);
        traverse(&mut ui, &renderer);
        let mut messages = Vec::new();
        ui.update(
            &[key(iced::keyboard::key::Named::Enter)],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        drop(apply(&mut state, messages));
        assert!(
            state.domains.ui.state.exploration.presentation.why.pinned(),
            "{name}: native keyboard Pin"
        );

        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        let panel = bounds(&mut ui, &renderer, why::panel_id(&target));
        let mut rgba = Vec::new();
        for _ in 0..3 {
            ui.update(
                &[redraw()],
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
        let mut messages = Vec::new();
        ui.update(
            &[key(iced::keyboard::key::Named::Escape)],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        let close_tasks = apply(&mut state, messages);
        assert!(
            why_state::evidence(&state).is_none(),
            "{name}: native Escape closes"
        );
        let mut focus_requests = Vec::new();
        for task in close_tasks {
            focus_requests.extend(outputs(task).await);
        }
        assert!(focus_requests.iter().any(|m| matches!(m,
            DomainMessage::Ui(UiMessage::SearchSession(crate::domains::ui::search_sessions::Message::Forward { id, message }))
            if *id == target.binding.run.session.session_id && matches!(message.as_ref(), DomainMessage::Focus(crate::common::focus::FocusMessage::Request { action: crate::common::input_focus::Action::Focus { target, .. }, .. }) if *target == trigger_id))),
            "{name}: exact session-bound native focus return");
        let mut ui = UserInterface::build(
            scene(&state, scale),
            size,
            cache,
            &mut renderer,
        );
        ui.operate(
            &renderer,
            &mut iced::advanced::widget::operation::focusable::focus::<()>(
                trigger_id,
            ),
        );
        let mut messages = Vec::new();
        ui.update(
            &[redraw()],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        drop(ui);
        drop(apply(&mut state, messages));
        assert!(
            why_state::evidence(&state).is_none(),
            "{name}: focus return cannot reopen dismissed Why"
        );
        observations.push(serde_json::json!({"profile":name,"viewport":[size.width,size.height],"scale":scale,"trigger":[trigger.x,trigger.y,trigger.width,trigger.height],"panel":[panel.x,panel.y,panel.width,panel.height],"focus_crossing_pin_escape_return":"passed","evidence":"disposable fixture"}));
    }
    std::fs::write(
        output.join("observations.json"),
        serde_json::to_vec_pretty(&observations).unwrap(),
    )
    .unwrap();
}
