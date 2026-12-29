//! Present the same widget tree through texture upload and poster fade.
use super::*;
use ferrex_player_ui::domains::ui::types::ViewState;

/// The pinned Emulator screenshot consumes its private UI cache. Drawing the
/// retained view with public Iced APIs lets the same renderer present three
/// times: initial atlas transfer, texture arrival/fade, then the settled frame.
/// This changes no application state, artwork, poster angle, or animation speed.
pub(super) fn capture<P>(
    program: &P,
    state: &State,
    window: window::Id,
    size: Size,
    scale: f32,
) -> Result<window::Screenshot, ScreenshotError>
where
    P: Program<State = State, Message = DomainMessage, Theme = Theme>,
{
    use iced_test::{
        core::{clipboard, mouse, renderer::Headless},
        runtime::{UserInterface, user_interface},
    };

    let settings = program.settings();
    let mut renderer = executor::block_on(P::Renderer::new(
        settings.default_font,
        settings.default_text_size,
        None,
    ))
    .ok_or_else(|| ScreenshotError::RendererInit {
        message: "Could not present the artwork for capture".into(),
        suggestions: renderer_suggestions(),
    })?;
    let theme = program.theme(state, window).unwrap_or(Theme::Dark);
    let style = program.style(state, &theme);
    let mut clipboard = clipboard::Null;
    let physical_size = iced_test::core::Size::new(
        (size.width * scale).round() as u32,
        (size.height * scale).round() as u32,
    );
    let mut rgba = Vec::new();
    // Diagnostic captures can request more presentations for byte-backed image
    // decoding/upload. Keep this bounded and retain production animation timing.
    let presentations = std::env::var("FERREX_CAPTURE_PRESENTATIONS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(3)
        .clamp(3, 12);
    let mut ui = UserInterface::build(
        program.view(state, window),
        size,
        user_interface::Cache::default(),
        &mut renderer,
    );
    // This diagnostic renderer starts with a fresh widget cache. Restore the
    // preview's measured scroll offsets, just as production Back does; never
    // manufacture a scroll event or mutate the retained application state.
    if matches!(state.domains.ui.state.view, ViewState::Library) {
        if let Some(session) = state
            .design_preview
            .as_ref()
            .and_then(|p| p.atmosphere.as_ref())
        {
            let regions: Vec<(usize, bool, f32)> =
                if let Some(i) = session.expanded_region {
                    vec![(i, true, session.expanded_offsets[i])]
                } else {
                    (0..3)
                        .map(|i| (i, false, session.overview_offsets[i]))
                        .collect()
                };
            for (i, expanded, y) in regions {
                let mut operation = iced_test::core::widget::operation::scrollable::scroll_to::<()>(
                    iced_test::core::widget::Id::new(ferrex_player_ui::infra::design_preview::atmosphere::region_scroll_id(i, expanded)),
                    iced_test::core::widget::operation::scrollable::AbsoluteOffset { x: Some(0.), y: Some(y) },
                );
                ui.operate(&renderer, &mut operation);
            }
        }
    }
    for frame in 0..presentations {
        let _ = ui.update(
            &[iced_test::core::Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut clipboard,
            &mut Vec::new(),
        );
        ui.draw(
            &mut renderer,
            &theme,
            &iced_test::core::renderer::Style {
                text_color: style.text_color,
            },
            mouse::Cursor::Unavailable,
        );
        rgba =
            renderer.screenshot(physical_size, scale, style.background_color);
        if frame + 1 < presentations {
            thread::sleep(Duration::from_millis(800));
        }
    }
    Ok(window::Screenshot {
        rgba: rgba.into(),
        size: physical_size,
        scale_factor: scale,
    })
}
