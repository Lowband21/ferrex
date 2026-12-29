//! Lightweight, non-interactive stand-ins for the first screenful.
//! No subscriptions, network work, synthetic progress or extra focus targets.
use super::{
    collections::Cards,
    library_surface::{self, SurfaceGeometry, ViewMode},
};
use crate::{infra::design_tokens::surfaces::SurfaceTokens, state::State};
use ferrex_player_kit::{Kit, picture, space, tone, word};
use iced::{
    Color, Element, Length, Point, Size,
    widget::{canvas, column, container, text},
};

#[derive(Clone, Copy)]
pub(crate) enum Page {
    Home,
    Browse(ViewMode),
    Collections,
    Channels,
}

pub(crate) fn library<'a, M: 'a>(state: &State) -> Element<'a, M> {
    use crate::domains::ui::shell_ui::Scope;
    let page = match state.domains.ui.state.scope {
        Scope::Home => Page::Home,
        _ => {
            let mode = library_surface::current_surface(state)
                .map(|id| library_surface::retained(state).preferences.mode(id))
                .unwrap_or(ViewMode::Posters);
            Page::Browse(mode)
        }
    };
    page_view(state, page)
}

pub(crate) fn page_view<'a, M: 'a>(
    state: &State,
    page: Page,
) -> Element<'a, M> {
    let sizes = &state.domains.ui.state.size_provider;
    let drawing = canvas(Preview::new(state, page, None))
        .width(Length::Fill)
        .height(Length::Fill);
    let label = match page {
        Page::Home => "Loading Home…",
        Page::Browse(_) => "Loading library…",
        Page::Channels => "Loading channels…",
        // The line with its name says it already.
        Page::Collections => {
            let edge = sizes.kit().px(space::EDGE);
            return container(drawing).padding([0., edge]).into();
        }
    };
    let tokens = SurfaceTokens::from_sizes(sizes);
    let status = text(label)
        .size(sizes.font.body)
        .color(tokens.secondary(word::soft()));
    // The channels live inside a scrollable column. Give them a finite
    // screenful even when their parent offers infinite vertical space.
    let drawing = if matches!(page, Page::Channels) {
        let rest = state.window_size.height - sizes.scale(200.);
        drawing.height(rest.max(sizes.scale(104.)))
    } else {
        drawing
    };
    let body = column![status, drawing]
        .spacing(sizes.scale(16.))
        .width(Length::Fill);
    if matches!(page, Page::Channels) {
        return body.into();
    }
    let inset = library_surface::view::content_inset(
        state.window_size.width,
        sizes.scale,
    );
    // Home draws from the first visible cover to the window edge.
    // Browse centers its grid inside both page margins.
    let home = matches!(page, Page::Home);
    let mut padding = iced::Padding::from([sizes.scale(20.), inset]);
    if home {
        padding.right = 0.;
    }
    container(body).padding(padding).clip(home).into()
}

pub(crate) fn card<'a, M: 'a>(
    state: &State,
    mode: ViewMode,
    geometry: SurfaceGeometry,
) -> Element<'a, M> {
    canvas(Preview::new(state, Page::Browse(mode), Some(geometry)))
        .width(geometry.card_width)
        .height(geometry.card_height)
        .into()
}

struct Preview {
    page: Page,
    tile: Option<SurfaceGeometry>,
    kit: Kit,
    scale: f32,
    poster_slot: Size,
    poster: Size,
    poster_top: f32,
    fill: Color,
    ink: Color,
    rails: Option<(SurfaceGeometry, SurfaceGeometry)>,
    /// How round the posters and the wide cards are.
    corner: f32,
}

impl Preview {
    fn new(state: &State, page: Page, tile: Option<SurfaceGeometry>) -> Self {
        let ui = &state.domains.ui.state;
        let sizes = &ui.size_provider;
        let layout = &ui.scaled_layout;
        let tokens = SurfaceTokens::from_sizes(sizes);
        let caption =
            (library_surface::card_text::CAPTION_HEIGHT + 8.) * layout.scale;
        Self {
            page,
            tile,
            kit: sizes.kit(),
            scale: sizes.scale,
            poster_slot: Size::new(
                layout.container_width,
                layout.poster_total_height + 2. * layout.v_animation_padding,
            ),
            poster: Size::new(layout.poster_width, layout.poster_height),
            poster_top: layout.v_animation_padding.min(
                (layout.row_height - layout.poster_height - caption).max(0.),
            ),
            fill: tokens.surface_hover(tone::hover()),
            ink: tokens.border(tone::seam_strong()),
            rails: matches!(page, Page::Home).then(|| {
                use crate::domains::ui::home_rows::view::layout_card_geometry;
                (
                    layout_card_geometry(state, ViewMode::Wide),
                    layout_card_geometry(state, ViewMode::Posters),
                )
            }),
            corner: tokens.card_radius(layout.corner_radius),
        }
    }
}

impl<M> canvas::Program<M> for Preview {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        if !bounds.width.is_finite() || bounds.width < 1. || bounds.height < 1.
        {
            return vec![];
        }
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let home = matches!(self.page, Page::Home);
        let scale = self.scale;
        let gap = 16. * scale;
        // Only what stands for a cover is round.
        let corner = |width, height| picture::corner(Size::new(width, height));
        let mut block = |x: f32, y: f32, w: f32, h: f32, corner: f32, color| {
            // The Home viewport cuts through the next cover. Rounding the
            // shortened shape would give a partial cover a false right edge.
            let w = if home { w } else { w.min(bounds.width - x) };
            let h = h.min(bounds.height - y);
            if w > 0. && h > 0. {
                frame.fill(
                    &canvas::Path::rounded_rectangle(
                        Point::new(x, y),
                        Size::new(w, h),
                        corner.min(w * 0.5).min(h * 0.5).into(),
                    ),
                    color,
                );
            }
        };
        match self.page {
            Page::Channels => {
                let compact = bounds.width < 540. * scale;
                let pad = 12. * scale;
                let cover = if compact { 0. } else { 112. * scale };
                let cover = cover.min(bounds.width * 0.32);
                let height = 76. * scale;
                let x = if compact { pad } else { pad + cover + gap };
                let w = (bounds.width - x - pad).min(560. * scale);
                for i in 0..10 {
                    let y = pad + i as f32 * (height + 2. * pad + gap);
                    if y >= bounds.height
                        || (i > 0 && y + height > bounds.height)
                    {
                        break;
                    }
                    let round = corner(cover, height);
                    block(pad, y, cover, height, round, self.fill);
                    let start = y + ((height - 36. * scale) * 0.5).max(0.);
                    block(
                        x,
                        start,
                        w * [0.5, 0.66, 0.41][i % 3],
                        13. * scale,
                        0.,
                        self.ink,
                    );
                    block(
                        x,
                        start + 25. * scale,
                        w * 0.36,
                        9. * scale,
                        0.,
                        self.fill,
                    );
                }
            }
            Page::Collections => {
                let cards = Cards::new(&self.kit, bounds.width);
                let (size, cover) = (cards.size, cards.cover);
                let inset = cards.inset;
                let words = size.width - 2. * inset;
                let across = size.width + cards.gap;
                let down = size.height + cards.gap;
                let rows = (bounds.height / down).ceil().min(12.) as usize;
                for i in 0..rows * cards.columns {
                    let x = (i % cards.columns) as f32 * across;
                    let y = (i / cards.columns) as f32 * down;
                    block(x, y, size.width, size.height, 0., tone::panel());
                    let round = picture::corner(cover);
                    block(x, y, cover.width, cover.height, round, self.fill);
                    let (x, y) = (x + inset, y + cover.height + inset);
                    // The name, and below it how many titles there are.
                    let name = words * [0.62, 0.48, 0.7][i % 3];
                    let (top, line) = (y + 5. * scale, 13. * scale);
                    block(x, top, name, line, 0., self.ink);
                    let (top, line) = (top + 26. * scale, 9. * scale);
                    block(x, top, words * 0.36, line, 0., self.fill);
                }
            }
            Page::Home | Page::Browse(_) => {
                let mode = if let Page::Browse(mode) = self.page {
                    mode
                } else {
                    ViewMode::Posters
                };
                let grid = self.tile.unwrap_or_else(|| {
                    SurfaceGeometry::new(
                        mode,
                        bounds.width,
                        scale,
                        self.poster_slot.width,
                        self.poster_slot.height,
                    )
                });
                let mut top = 0.;
                let heading = if home { 40. * scale } else { 0. };
                let rows = if self.tile.is_some() { 1 } else { 6 };
                for r in 0..rows {
                    let first = home && r == 0;
                    let grid = self.rails.map_or(grid, |(resume, posters)| {
                        if first { resume } else { posters }
                    });
                    let width = grid.card_width;
                    let wide = first || mode == ViewMode::Wide;
                    let art = if wide {
                        (width * 0.41).clamp(130. * scale, 220. * scale)
                    } else {
                        self.poster.height
                    };
                    let columns = if self.tile.is_some() {
                        1
                    } else if home {
                        // Even a wide window at a small scale must show the
                        // next partial cover, just like the loaded row.
                        (bounds.width / (width + grid.gap).max(1.)).ceil()
                            as usize
                    } else {
                        grid.columns.min(24)
                    };
                    if top >= bounds.height {
                        break;
                    }
                    if home {
                        let (width, line) = (165. * scale, 14. * scale);
                        block(0., top, width, line, 0., self.ink);
                    }
                    // Browse centers the full row, including the poster effect
                    // margins. The first Home poster aligns with the heading.
                    let row_width =
                        columns as f32 * (width + grid.gap) - grid.gap;
                    let left = if home {
                        0.
                    } else {
                        ((bounds.width - row_width) * 0.5).max(0.)
                    };
                    for c in 0..columns {
                        let x = left + c as f32 * (width + grid.gap);
                        let y = top + heading;
                        let title_width = [0.75, 0.52, 0.68][c % 3];
                        if wide {
                            let pad = 16. * scale;
                            let poster = (76. * scale).min(width * 0.25);
                            let label = x + pad + poster + 14. * scale;
                            let available = (x + width - pad - label).max(0.);
                            block(x, y, width, art, self.corner, self.fill);
                            block(
                                x + pad,
                                y + art - 30. * scale,
                                poster,
                                poster * 1.5,
                                corner(poster, poster * 1.5),
                                self.ink,
                            );
                            block(
                                label,
                                y + art + 20. * scale,
                                available * title_width,
                                15. * scale,
                                0.,
                                self.ink,
                            );
                            block(
                                label,
                                y + art + 50. * scale,
                                available * 0.56,
                                10. * scale,
                                0.,
                                self.fill,
                            );
                            if !first {
                                for line in 0..3 {
                                    let fraction =
                                        if line == 2 { 0.65 } else { 1. };
                                    block(
                                        x + pad,
                                        y + art
                                            + (116. + 20. * line as f32)
                                                * scale,
                                        (width - 2. * pad) * fraction,
                                        10. * scale,
                                        0.,
                                        self.fill,
                                    );
                                }
                            }
                        } else {
                            let w = self.poster.width.min(width);
                            let x =
                                if home { x } else { x + (width - w) * 0.5 };
                            let y = y + if home {
                                4. * scale
                            } else {
                                self.poster_top
                            };
                            block(x, y, w, art, self.corner, self.fill);
                            block(
                                x,
                                y + art + 12. * scale,
                                w * title_width,
                                12. * scale,
                                0.,
                                self.ink,
                            );
                            block(
                                x,
                                y + art + 35. * scale,
                                w * 0.42,
                                9. * scale,
                                0.,
                                self.fill,
                            );
                        }
                    }
                    top += grid.row_height + heading;
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::theme::MediaServerTheme;
    use iced::{
        advanced::{Renderer as _, renderer},
        mouse,
    };
    use iced_runtime::{UserInterface, user_interface};

    /// Exercise production drawing both in a short window and with room for
    /// multiple rows. Capture only the synthetic loading UI when requested.
    #[tokio::test]
    #[ignore = "explicit desktop loading preview, needs a headless renderer"]
    async fn desktop_loading_previews() {
        {
            let mut fonts =
                iced_wgpu::graphics::text::font_system().write().unwrap();
            fonts.load_font(
                include_bytes!(
                    "../../../../../../design/assets/fonts/Inter.ttf"
                )
                .as_slice()
                .into(),
            );
            fonts.load_font(lucide_icons::lucide_font_bytes().into());
        }
        let mut renderer=crate::domains::ui::home_rows::runtime::layout::tests::headless_renderer();
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.domains.settings.display.reduce_poster_motion = true;
        state.connection.connecting_step =
            Some(crate::connection::ConnectingStep::Access);
        let theme = MediaServerTheme::theme_for_state(&state, None);
        let output =
            std::env::var_os("FERREX_RENDER_DIR").map(std::path::PathBuf::from);
        for (w, h, scale) in [(3744, 480, 0.5), (320, 240, 1.), (960, 600, 1.)]
        {
            let size = Size::new(w as f32, h as f32);
            state.window_size = size;
            state.domains.ui.state.scaling_context.set_user_scale(scale);
            crate::domains::settings::update::refresh_scaled_runtime(
                &mut state,
            );
            for (name, view) in [
                ("access", super::super::auth::connecting(&state)),
                ("profiles", super::super::auth::loading_people(&state)),
                ("home", page_view(&state, Page::Home)),
                ("wide", page_view(&state, Page::Browse(ViewMode::Wide))),
                (
                    "posters",
                    page_view(&state, Page::Browse(ViewMode::Posters)),
                ),
                ("collections", page_view(&state, Page::Collections)),
                ("channels", page_view(&state, Page::Channels)),
            ] {
                if scale < 1. && name != "home" {
                    continue;
                }
                renderer.reset(iced::Rectangle::with_size(size));
                let mut ui = UserInterface::build(
                    view,
                    size,
                    user_interface::Cache::default(),
                    &mut renderer,
                );
                let mut messages = vec![];
                let _ = ui.update(
                    &[iced::Event::Window(
                        iced::window::Event::RedrawRequested(
                            std::time::Instant::now(),
                        ),
                    )],
                    mouse::Cursor::Unavailable,
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut messages,
                );
                assert!(messages.is_empty());
                ui.draw(
                    &mut renderer,
                    &theme,
                    &renderer::Style {
                        text_color: Color::WHITE,
                    },
                    mouse::Cursor::Unavailable,
                );
                let pixels = renderer.screenshot(
                    &iced_wgpu::graphics::Viewport::with_physical_size(
                        Size::new(w, h),
                        1.,
                    ),
                    tone::canvas(),
                );
                assert_eq!(pixels.len(), (w * h * 4) as usize);
                assert!(
                    pixels
                        .chunks_exact(4)
                        .filter(|rgba| *rgba != &pixels[0..4])
                        .count()
                        > 100,
                    "empty preview {name} at {w}x{h}"
                );
                if name == "home" {
                    // These widths cut through artwork. The half-scale
                    // poster is beyond the first 24 columns.
                    let at_edge = |y: f32| {
                        let i = ((y * scale) as u32 * w + w - 1) as usize * 4;
                        assert_ne!(
                            &pixels[i..i + 3],
                            &pixels[..3],
                            "{w} at {y}"
                        );
                    };
                    at_edge(160.);
                    if h > 240 {
                        at_edge(550.);
                    }
                }
                if let Some(dir) = &output {
                    image::save_buffer_with_format(
                        dir.join(format!("{name}-{w}.png")),
                        &pixels,
                        w,
                        h,
                        image::ColorType::Rgba8,
                        image::ImageFormat::Png,
                    )
                    .unwrap();
                }
            }
        }
        assert!(state.image_service.get_next_request().is_none());
    }
}
