//! The desktop label grows inward from the grip. Work in logical units
//! relative to the selected row so the two sides can share a contour.
use super::Panel;
use crate::infra::shader_widgets::wallpaper::{Ripple, Swatch};
use ferrex_player_kit::{color::mix, paint, tone};
use iced::{
    Color, Point, Rectangle, Renderer, Size, Vector,
    advanced::{Renderer as _, graphics::geometry::Renderer as _},
    widget::canvas::{Frame, Path, Stroke, gradient},
};

impl Panel {
    pub(super) fn unfold(
        &self,
        renderer: &mut Renderer,
        accent: Color,
        alpha: f32,
        focused: bool,
        paper: Option<Swatch<'_>>,
        phase: f32,
    ) {
        let Some([near, far]) = self.wings else {
            return;
        };
        let s = self.scale;
        let width = self.body.width / s;
        let center = self.row(self.active).center_y();
        let dy = (self.thumb - center) / s;
        let sx = 0.04 + 0.96 * alpha;
        let sy = 0.24 + 0.76 * alpha;
        let origin = Vector::new(self.body.x - 4. * s, self.body.y);
        let point = |x: f32, y: f32| {
            Point::new(
                (width + 4. + x * sx) * s,
                self.thumb - origin.y + (y - dy) * sy * s,
            )
        };
        let size = Size::new(self.body.width + 12. * s, self.body.height);
        // Composite each contour immediately after its fill. The selected
        // tab hides the joins where the two side curves tuck underneath it.
        let draw = |renderer: &mut Renderer,
                    frame: Frame,
                    path: &Path,
                    color: Color,
                    width: f32| {
            renderer.with_translation(origin, |renderer| {
                renderer.draw_geometry(frame.into_geometry());
                paint::stroke_path(
                    renderer,
                    Rectangle::new(Point::ORIGIN, size),
                    path,
                    width * s,
                    color.scale_alpha(alpha),
                );
            });
        };
        let surface = tone::panel();
        // Let the outer edge give slightly after the wave reaches it. The
        // type and the hit regions stay at their final coordinates.
        let crest = |delay: f32| {
            let t = ((phase - delay) / 0.55).clamp(0., 1.);
            (4. * t * (1. - t)).powi(2)
        };
        let near = near + 3. * crest(0.12);
        let far = far + 4.5 * crest(0.31);
        for (sign, count) in [
            (-1., self.active - self.first),
            (1., self.end - self.active - 1),
        ] {
            if count == 0 {
                continue;
            }
            let p = |x: f32, y: f32| point(-x, sign * (35. + y));
            let edge = 44. * count as f32;
            let last = if count == 1 { near } else { far };
            let wing = Path::new(|path| {
                path.move_to(p(0., edge + 4.));
                path.bezier_curve_to(
                    p(0., edge - 9.),
                    p(last, edge + 10.),
                    p(last, edge - 18.),
                );
                if count == 2 {
                    path.bezier_curve_to(
                        p(far, edge - 49.),
                        p(near, 51.),
                        p(near, 19.),
                    );
                }
                path.bezier_curve_to(
                    p(near, 3.),
                    p(near + 7., -2.),
                    p(near + 22., -2.),
                );
                path.line_to(p(near + 12., -33.));
                path.line_to(p(0., -33.));
                path.close();
            });
            let wash = |amount| mix(surface, accent, amount).scale_alpha(alpha);
            let side = gradient::Linear::new(p(0., 0.), p(0., edge))
                .add_stop(0., wash(0.074 + 0.065 * crest(0.1)))
                .add_stop(0.48, wash(0.044 + 0.041 * crest(0.23)))
                .add_stop(1., wash(0.028 + 0.027 * crest(0.37)));
            let mut frame = Frame::new(renderer, size);
            frame.fill(&wing, side);
            for i in 0..count {
                let y = 22. + 44. * i as f32;
                frame.stroke(
                    &Path::line(p(7., y), p(0., y)),
                    Stroke::default()
                        .with_color(accent.scale_alpha(alpha))
                        .with_width(1.25 * s),
                );
            }
            draw(
                renderer,
                frame,
                &wing,
                mix(tone::seam_strong(), accent, 0.31 + 0.23 * crest(0.24))
                    .scale_alpha(((alpha - 0.55) / 0.45).clamp(0., 1.)),
                1.,
            );
        }

        // The grip may reach the end before the text can. Curve the neck
        // toward the grip, keeping the text and its border inside the window.
        let t = dy.clamp(-17., 17.);
        let tab = Path::new(|path| {
            path.move_to(point(2., t - 9.));
            path.bezier_curve_to(
                point(2., t - 17.),
                point(-8., -35.),
                point(-31., -35.),
            );
            path.line_to(point(17. - width, -35.));
            path.quadratic_curve_to(point(-width, -35.), point(-width, -18.));
            path.line_to(point(-width, 18.));
            path.quadratic_curve_to(
                point(-width, 35.),
                point(17. - width, 35.),
            );
            path.line_to(point(-31., 35.));
            path.bezier_curve_to(
                point(-8., 35.),
                point(2., t + 17.),
                point(2., t + 9.),
            );
            path.close();
        });
        let shade = |amount| mix(surface, accent, amount).scale_alpha(alpha);
        let gradient = gradient::Linear::new(point(-width, 0.), point(0., 0.))
            .add_stop(0., shade(0.17))
            .add_stop(0.74, shade(0.26))
            .add_stop(1., shade(0.54));
        let mut frame = Frame::new(renderer, size);
        frame.fill(&tab, gradient);
        draw(
            renderer,
            frame,
            &tab,
            accent,
            if focused { 2. } else { 1.2 },
        );

        if let Some(paper) = paper {
            let corner = point(-width, -35.) + origin;
            let bounds =
                Rectangle::new(corner, Size::new(width * sx * s, 70. * sy * s));
            if bounds.width >= 1. && bounds.height >= 1. {
                renderer.with_layer(bounds, |renderer| {
                    paper.draw(
                        renderer,
                        bounds,
                        Ripple {
                            accent: accent.scale_alpha(alpha),
                            width,
                            neck: t,
                            position: (self.thumb - self.track.y)
                                / self.track.height.max(1.),
                            phase,
                        },
                    )
                });
            }
        }
    }
}
