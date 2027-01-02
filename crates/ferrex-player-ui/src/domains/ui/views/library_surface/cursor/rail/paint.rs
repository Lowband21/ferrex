//! Paint the short visible span of the scrollbar, including counts and
//! section captions. Positions and hit targets share the same panel layout.
use super::{DURATION, Input, Panel, SortBy, Track};
use ferrex_player_kit::{Icon, color::mix, tone, word};
use iced::{
    Border, Color, Font, Point, Rectangle, Renderer, Size,
    advanced::{
        Renderer as _, mouse, renderer,
        text::{self, Renderer as _},
    },
    alignment,
};

impl Input {
    fn label_width(
        &self,
        slot: usize,
        index: usize,
        label: &str,
        size: f32,
        font: Font,
    ) -> f32 {
        use iced::advanced::text::Paragraph as _;
        if let Some((old, pixels, width)) = self.measured[slot].get()
            && old == index
            && pixels == size
        {
            return width;
        }
        let width =
            iced::advanced::graphics::text::Paragraph::with_text(text::Text {
                content: label,
                bounds: Size::INFINITE,
                size: size.into(),
                font,
                line_height: text::LineHeight::Relative(1.2),
                align_x: Default::default(),
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
            })
            .min_bounds()
            .width;
        self.measured[slot].set(Some((index, size, width)));
        width
    }
}

impl Track<'_> {
    pub(super) fn paint(
        &self,
        renderer: &mut Renderer,
        input: &Input,
        panel: &Panel,
        cursor: mouse::Cursor,
        clip: Rectangle,
    ) {
        let view = self.0;
        let scale = panel.scale;
        let x = panel.grip();
        let y = panel.start;
        let length = panel.travel;
        let ticks =
            (view.last() + 1).min(((length / (7. * scale)) as usize).max(2));
        let now = input.frame.unwrap_or_else(std::time::Instant::now);
        let alpha = self.expansion(input, now);
        let tint = |color: Color| Color {
            a: color.a * alpha,
            ..color
        };
        let quad = |renderer: &mut Renderer, rect, radius: f32, color| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: rect,
                    border: iced::border::rounded(radius * scale),
                    ..Default::default()
                },
                color,
            )
        };
        quad(
            renderer,
            Rectangle {
                x,
                y,
                width: scale,
                height: length,
            },
            0.,
            tone::seam_strong(),
        );
        for n in 0..ticks {
            let y =
                y + length * n as f32 / ticks.saturating_sub(1).max(1) as f32;
            let major = n % 5 == 0 || n == ticks - 1;
            let tick = if major { 6. } else { 3. } * scale;
            // The unfolded rows have their own marks. Fade the underlying
            // ticks as the contour reaches them, including at the two tips.
            let mut opacity = if major { 0.84 } else { 0.56 };
            if panel.wings.is_some() {
                let dy = (y - panel.body.center_y()).abs();
                let gap = dy - panel.body.height / 2.;
                let overlap = (1. - gap / (6. * scale)).clamp(0., 1.);
                opacity *= 1. - alpha * overlap;
            }
            quad(
                renderer,
                Rectangle {
                    x: x - tick,
                    y,
                    width: tick,
                    height: scale,
                },
                0.,
                Color {
                    a: opacity,
                    ..word::soft()
                },
            );
        }
        let focused = view.remote() || input.keyboard;
        let desktop = panel.wings.is_some();
        if desktop {
            quad(
                renderer,
                Rectangle {
                    x,
                    y,
                    width: 1.5 * scale,
                    height: (panel.thumb - y).max(0.),
                },
                0.,
                view.accent.scale_alpha(0.7),
            );
            if alpha > 0. {
                renderer.with_layer(clip, |renderer| {
                    // A fresh group sends one wave across the tab, on the
                    // same clock as its matching covers. A plain hover can
                    // open the grip without moving the grid at all.
                    let start =
                        input.opened.max(view.selection.map(|s| s.entered));
                    let phase = start
                        .filter(|_| !view.reduced && view.paper.is_some())
                        .map_or(1., |start| {
                            (now.saturating_duration_since(start).as_secs_f32()
                                / DURATION.as_secs_f32())
                            .min(1.)
                        });
                    panel.unfold(
                        renderer,
                        view.accent,
                        alpha,
                        focused,
                        view.paper,
                        phase,
                    );
                });
            }
        }
        // Iced batches the canvas separately. Keep the grip, hover targets
        // and text together on a layer above both the contour and wallpaper.
        let foreground = |renderer: &mut Renderer| {
            let (width, height) = if desktop {
                (8. + 4. * alpha, 36. + 8. * alpha)
            } else {
                (4. + 2. * alpha, 20. + 6. * alpha)
            };
            let width = width * scale;
            let height = height * scale;
            let radius = width / (2. * scale);
            let thumb = Rectangle {
                x: x - width / 2.,
                y: panel.thumb - height / 2.,
                width,
                height,
            };
            if alpha > 0. {
                quad(
                    renderer,
                    Rectangle {
                        x: thumb.x - 3. * scale,
                        y: thumb.y - 3. * scale,
                        width: width + 6. * scale,
                        height: height + 6. * scale,
                    },
                    radius + 3.,
                    tint(Color {
                        a: 0.18,
                        ..view.accent
                    }),
                );
            }
            if view.remote() {
                // The two caps show which directions can still step. Keep
                // them within the thumb's footprint at both ends.
                quad(
                    renderer,
                    Rectangle {
                        x: x - 2.5 * scale,
                        y: panel.thumb - 4.5 * scale,
                        width: 5. * scale,
                        height: 9. * scale,
                    },
                    2.5,
                    word::text(),
                );
                for (enabled, icon, dy) in [
                    (view.nudge(false) != view.stop, Icon::ChevronUp, -10.),
                    (view.nudge(true) != view.stop, Icon::ChevronDown, 10.),
                ] {
                    if enabled {
                        renderer.fill_text(
                            text::Text {
                                content: icon.unicode().to_string(),
                                bounds: Size::new(18. * scale, 18. * scale),
                                size: (18. * scale).into(),
                                font: Font::with_name("lucide"),
                                line_height: text::LineHeight::Absolute(
                                    (18. * scale).into(),
                                ),
                                align_x: text::Alignment::Center,
                                align_y: alignment::Vertical::Center,
                                shaping: text::Shaping::Basic,
                                wrapping: text::Wrapping::None,
                            },
                            Point::new(x, panel.thumb + dy * scale),
                            word::text(),
                            clip,
                        );
                    }
                }
            } else {
                let color = if focused {
                    word::text()
                } else {
                    mix(
                        view.accent,
                        word::text(),
                        if desktop { 0.43 * alpha } else { 0. },
                    )
                };
                quad(renderer, thumb, radius, color);
            }
            if alpha <= 0. {
                return;
            }
            let slide = iced::Vector::new(16. * (1. - alpha) * scale, 0.);
            if !desktop {
                let seam = if focused {
                    view.accent
                } else {
                    tone::seam_strong()
                };
                let background = iced::gradient::Linear::new(iced::Radians::PI)
                    .add_stop(
                        0.,
                        tint(Color {
                            a: 0.995,
                            ..tone::raised()
                        }),
                    )
                    .add_stop(
                        1.,
                        tint(Color {
                            a: 0.985,
                            ..tone::panel()
                        }),
                    );
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: panel.body + slide,
                        border: Border {
                            color: tint(seam),
                            width: if focused { 2. * scale } else { scale },
                            radius: (17. * scale).into(),
                        },
                        shadow: iced::Shadow {
                            color: tint(Color {
                                a: 0.34,
                                ..Color::BLACK
                            }),
                            offset: iced::Vector::new(0., 3. * scale),
                            blur_radius: 14. * scale,
                        },
                        ..Default::default()
                    },
                    background,
                );
            }
            // Give the lettering enough time to clear the grip. Keep it
            // unscaled for crisp text at fractional display sizes.
            let opacity = if desktop {
                ((alpha - super::LABEL_START) / (1. - super::LABEL_START))
                    .clamp(0., 1.)
            } else {
                alpha
            };
            if opacity <= 0. {
                return;
            }
            let tint = |c: Color| c.scale_alpha(opacity);
            for i in panel.first..panel.end {
                let mut row = panel.row(i);
                let visible = if desktop {
                    panel.revealed(i, alpha)
                } else {
                    row = panel.row(i) + slide;
                    row
                };
                let Some(clip) = clip.intersection(&visible) else {
                    continue;
                };
                let selected = i == view.active;
                let hovered = input.hover && cursor.is_over(visible);
                if selected && !desktop {
                    let highlight =
                        iced::gradient::Linear::new(iced::Radians::PI / 2.)
                            .add_stop(
                                0.,
                                tint(Color {
                                    a: 0.11,
                                    ..view.accent
                                }),
                            )
                            .add_stop(
                                1.,
                                tint(Color {
                                    a: 0.24,
                                    ..view.accent
                                }),
                            );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: row,
                            border: Border {
                                color: tint(Color {
                                    a: 0.42,
                                    ..view.accent
                                }),
                                width: scale,
                                radius: (12. * scale).into(),
                            },
                            ..Default::default()
                        },
                        highlight,
                    );
                } else if hovered && !selected {
                    if desktop {
                        let pad = 4. * scale;
                        let hover = Rectangle {
                            x: visible.x + pad,
                            y: row.y + pad,
                            height: row.height - 2. * pad,
                            width: visible.width - pad,
                        };
                        quad(
                            renderer,
                            hover,
                            9.,
                            tint(mix(tone::hover(), view.accent, 0.1)),
                        );
                    } else {
                        quad(renderer, row, 12., tint(tone::hover()));
                    }
                }
                self.label(
                    renderer,
                    input,
                    i,
                    Label {
                        row,
                        clip,
                        hovered,
                        opacity,
                        scale,
                    },
                );
            }
        };
        if desktop && alpha > 0. {
            renderer.with_layer(clip, foreground);
        } else {
            foreground(renderer);
        }
    }

    fn label(
        &self,
        renderer: &mut Renderer,
        input: &Input,
        i: usize,
        label: Label,
    ) {
        let Label {
            row,
            clip,
            hovered,
            opacity,
            scale,
        } = label;
        let tint = |c: Color| c.scale_alpha(opacity);
        let view = self.0;
        let selected = i == view.active;
        let group = &view.groups[i];
        let center = row.center();
        let distance = i.abs_diff(view.active);
        let color = tint(if selected {
            word::text()
        } else if hovered {
            view.accent
        } else if distance == 1 {
            word::text()
        } else {
            word::soft()
        });
        let icon = selected.then(|| marker(view.field)).flatten();
        let icon_space = if icon.is_some() { 24. * scale } else { 0. };
        let initial =
            view.field == SortBy::Title && group.label.chars().count() <= 3;
        let units = match (initial, distance) {
            (true, 0) => 32.,
            (true, 1) => 21.,
            (true, _) => 16.,
            (false, 0) if group.label.chars().count() <= 5 => 23.,
            (false, 0) => 19.,
            (false, 1) => 16.,
            (false, _) => 14.,
        };
        let room = (row.width - icon_space - 10. * scale).max(1.);
        let font = Font {
            weight: if selected {
                iced::font::Weight::Bold
            } else {
                iced::font::Weight::Medium
            },
            ..Font::with_name("Inter")
        };
        let mut size = units * scale;
        let line = |renderer: &mut Renderer,
                    content: String,
                    center: Point,
                    size: f32,
                    font,
                    color| {
            renderer.fill_text(
                text::Text {
                    content,
                    bounds: Size::new(row.width, size * 1.3),
                    size: size.into(),
                    font,
                    line_height: text::LineHeight::Relative(1.2),
                    align_x: text::Alignment::Center,
                    align_y: alignment::Vertical::Center,
                    shaping: text::Shaping::Advanced,
                    wrapping: text::Wrapping::None,
                },
                center,
                color,
                clip,
            );
        };
        let cross_section = view.target.layout.sections
            && group.series != view.groups[view.active].series;
        let cy = center.y
            - if selected {
                10. * scale
            } else if cross_section {
                7. * scale
            } else {
                0.
            };
        let width =
            input.label_width(i + 2 - view.active, i, &group.label, size, font);
        size *= (room / width.max(1.)).min(1.);
        if let Some(marker) = icon {
            line(
                renderer,
                marker.unicode().to_string(),
                Point::new(center.x - width.min(room) / 2. - 4. * scale, cy),
                16. * scale,
                Font::with_name("lucide"),
                tint(view.accent),
            );
        }
        line(
            renderer,
            group.label.clone(),
            Point::new(center.x + icon_space / 2., cy),
            size,
            font,
            color,
        );
        if selected {
            let count = group.count;
            let kind = if view.target.layout.sections {
                match (group.series, count == 1) {
                    (true, _) => "series",
                    (false, true) => "movie",
                    (false, false) => "movies",
                }
            } else if count == 1 {
                "title"
            } else {
                "titles"
            };
            line(
                renderer,
                format!("{count} {kind}"),
                Point::new(center.x, center.y + 16. * scale),
                12.5 * scale,
                Font::with_name("Inter"),
                tint(if view.target.order.tenfoot {
                    view.accent
                } else {
                    // The smallest line crosses both the dark wallpaper and
                    // the moving crest. Keep a lighter tint for that line.
                    mix(view.accent, word::text(), 0.44)
                }),
            );
        } else if cross_section {
            let label = if group.series { "Series" } else { "Movies" };
            line(
                renderer,
                label.into(),
                Point::new(center.x, center.y + 10. * scale),
                11. * scale,
                Font::with_name("Inter"),
                tint(word::soft()),
            );
        }
    }
}

struct Label {
    row: Rectangle,
    clip: Rectangle,
    hovered: bool,
    opacity: f32,
    scale: f32,
}

fn marker(field: SortBy) -> Option<Icon> {
    Some(match field {
        SortBy::Title => return None,
        SortBy::DateAdded => Icon::CalendarPlus,
        SortBy::CreatedAt => Icon::File,
        SortBy::ReleaseDate => Icon::Calendar,
        SortBy::LastWatched | SortBy::WatchProgress => Icon::History,
        SortBy::Rating => Icon::Star,
        SortBy::Runtime => Icon::Clock,
        SortBy::Popularity => Icon::TrendingUp,
        SortBy::Bitrate => Icon::Activity,
        SortBy::FileSize => Icon::HardDrive,
        SortBy::ContentRating => Icon::Shield,
        SortBy::Resolution => Icon::Monitor,
    })
}
