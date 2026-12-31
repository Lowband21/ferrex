//! Local programme covers. A listing has no trusted artwork URL. The pictures
//! use a title-stable palette and common shapes across TV and mobile, without
//! ever fetching pixels from a provider.
use super::*;
use iced::{
    Color, Point, Size,
    widget::{canvas, column},
};

#[derive(Clone, Copy)]
struct Print {
    kind: Genre,
    seed: u32,
}

fn rgb(value: u32) -> Color {
    Color::from_rgb8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

impl Print {
    fn new(p: &Programme) -> Self {
        let seed = p
            .title
            .encode_utf16()
            .fold(0_u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
        Self {
            kind: p.genre,
            seed,
        }
    }
    fn colors(self) -> [Color; 4] {
        let offset = match self.kind {
            Genre::Film => 0,
            Genre::Series => 1,
            Genre::News => 2,
            Genre::Sport => 3,
            Genre::Other => 4,
        };
        [
            [0x261d48, 0xd05c7c, 0xffcc89, 0x171833],
            [0x114454, 0x63bfaf, 0xffe8a0, 0x0d2836],
            [0x172758, 0x578cd6, 0xffad75, 0x121e38],
            [0x513042, 0xec7759, 0xffdd85, 0x311e37],
            [0x29205a, 0x888be0, 0xf4cccc, 0x19183c],
            [0x244854, 0x91bfd5, 0xffe1b2, 0x172733],
        ][(offset + (self.seed as usize % 3) * 2) % 6]
            .map(rgb)
    }
}

impl<M> canvas::Program<M> for Print {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        if bounds.width <= 0. || bounds.height <= 0. {
            return vec![];
        }
        let mut f = canvas::Frame::new(renderer, bounds.size());
        let scale = bounds.height / 180.;
        f.scale(scale);
        let w = bounds.width / scale;
        let [sky, mist, light, night] = self.colors();
        let at = Point::new;
        let x = w * (0.55 + (self.seed % 23) as f32 / 100.);
        let stroke = |color, width| {
            canvas::Stroke::default()
                .with_color(color)
                .with_width(width)
        };
        let disc = |f: &mut canvas::Frame, x, y, r, c| {
            f.fill(&canvas::Path::circle(at(x, y), r), c)
        };
        let shape = |frame: &mut canvas::Frame, ps: &[(f32, f32)], ink| {
            let path = canvas::Path::new(|b| {
                b.move_to(at(ps[0].0, ps[0].1));
                for &(x, y) in ps.iter().skip(1) {
                    b.line_to(at(x, y))
                }
                b.close();
            });
            frame.fill(&path, ink);
        };
        match self.kind {
            Genre::Series => {
                // Mountain silhouettes and the broken reflection on the water.
                disc(&mut f, x, 76., 58., light.scale_alpha(0.09));
                disc(&mut f, x, 76., 37., light);
                for (peak, h, ink) in [
                    (0.26, 35., sky.scale_alpha(0.45)),
                    (0.9, 56., sky.scale_alpha(0.78)),
                    (0.12, 67., night),
                ] {
                    let a = w * peak;
                    shape(
                        &mut f,
                        &[
                            (0., 120.),
                            (0., h + 33.),
                            (a - 68., h + 34.),
                            (a - 31., h + 19.),
                            (a - 21., h + 24.),
                            (a, h),
                            (a + 36., h + 33.),
                            (a + 44., h + 30.),
                            (a + 92., h + 51.),
                            (w, h + 23.),
                            (w, 120.),
                        ],
                        ink,
                    );
                }
                f.fill_rectangle(at(0., 112.), Size::new(w, 68.), mist);
                for i in 0..15 {
                    let y = 113. + i as f32 * 4.6;
                    let length = 6. + ((i * 33 + 31) % 55) as f32;
                    let base = x - 0.6 * length + ((i * 87) % 21) as f32 - 9.;
                    f.fill_rectangle(
                        at(base, y),
                        Size::new(length, 1.7),
                        light.scale_alpha(0.84),
                    );
                    f.fill_rectangle(
                        at(0., y + 1.8),
                        Size::new(w, 1.5),
                        sky.scale_alpha(i as f32 / 19.),
                    );
                }
                shape(&mut f, &[(0., 104.), (w * 0.32, 119.), (0., 124.)], sky);
                shape(
                    &mut f,
                    &[(w, 85.), (w * 0.84, 113.), (w * 0.62, 129.), (w, 138.)],
                    night,
                );
                shape(
                    &mut f,
                    &[
                        (0., 131.),
                        (w * 0.22, 158.),
                        (w * 0.74, 180.),
                        (0., 180.),
                    ],
                    night,
                );
            }
            Genre::News => {
                disc(&mut f, x, 66., 38., light);
                for (j, ink) in [mist, sky, night].into_iter().enumerate() {
                    let mut left = -4.;
                    for i in 0..24 {
                        let n = (self.seed as usize % 97
                            + i * 71
                            + j * 49
                            + i * i * 7)
                            % 97;
                        let width = 10. + (n % 18) as f32;
                        let y = 43. + j as f32 * 28. + (n % 59) as f32;
                        f.fill_rectangle(
                            at(left, y),
                            Size::new(width, 180. - y),
                            ink,
                        );
                        if n % 4 == 1 {
                            f.fill_rectangle(
                                at(left + width / 2., y - 17.),
                                Size::new(1.4, 18.),
                                ink,
                            );
                        }
                        for k in 1..10 {
                            if (k + i * 3 + j) % 4 != 0 {
                                f.fill_rectangle(
                                    at(left + 4., y + k as f32 * 7.),
                                    Size::new((width - 8.).min(8.), 1.75),
                                    light.scale_alpha(if j == 2 {
                                        0.7
                                    } else {
                                        0.28
                                    }),
                                );
                            }
                        }
                        left += width - 0.25;
                        if left > w {
                            break;
                        }
                    }
                }
            }
            Genre::Film => {
                // A beam through the dark, edged by the film gate.
                for i in 0..28 {
                    disc(
                        &mut f,
                        ((i * 107 + 43) % 317) as f32,
                        ((i * 31 + i * i * 7 + 9) % 113) as f32,
                        0.6 + (i % 3) as f32 * 0.34,
                        light.scale_alpha(0.53),
                    );
                }
                disc(&mut f, x, 72., 43., light);
                for i in 0..9 {
                    let y = 76. + i as f32 * 4.75;
                    f.fill_rectangle(
                        at(x - 47., y),
                        Size::new(94., 1. + i as f32 * 0.29),
                        mist,
                    );
                }
                shape(
                    &mut f,
                    &[(0., 134.), (w, 101.), (w, 180.), (0., 180.)],
                    sky,
                );
                shape(
                    &mut f,
                    &[(0., 112.), (w, 149.), (w, 180.), (0., 180.)],
                    night,
                );
                for n in 0..2 {
                    let start = if n == 0 { 23. } else { w - 47. };
                    let rise = if n == 0 { -0.29 } else { 0.21 };
                    shape(
                        &mut f,
                        &[
                            (start, 0.),
                            (start + 26., 0.),
                            (start + 26. + rise * 180., 180.),
                            (start + rise * 180., 180.),
                        ],
                        night,
                    );
                    for i in 0..13 {
                        let y = i as f32 * 15.;
                        f.fill_rectangle(
                            at(start + 6. + rise * y, y),
                            Size::new(12., 8.),
                            mist,
                        );
                    }
                }
            }
            Genre::Sport => {
                let origin = at(w * 0.7, -23.);
                for i in 0..8 {
                    let ring =
                        canvas::Path::circle(origin, 74. + i as f32 * 21.);
                    f.stroke(
                        &ring,
                        stroke(if i % 2 == 0 { sky } else { night }, 22.),
                    );
                    f.stroke(&ring, stroke(light.scale_alpha(0.8), 1.9));
                }
                let sweep =
                    canvas::Path::line(at(x - 57., 0.), at(x + 31., 180.));
                f.stroke(&sweep, stroke(light.scale_alpha(0.68), 7.));
                for i in 0..4 {
                    let p = x + [17., -12., 71., -44.][i];
                    let y = 62. + i as f32 * 20.;
                    f.stroke(
                        &canvas::Path::line(at(p - 44., y), at(p, y)),
                        stroke(mist, 3.),
                    );
                    disc(&mut f, p, y, 6., light);
                }
            }
            Genre::Other => {
                disc(&mut f, x, 89., 35., light);
                for i in 0..13 {
                    let ring =
                        canvas::Path::circle(at(x, 89.), 45. + i as f32 * 13.);
                    f.stroke(
                        &ring,
                        stroke(
                            if i % 3 == 1 {
                                light.scale_alpha(0.65)
                            } else {
                                sky
                            },
                            4.,
                        ),
                    );
                }
                shape(
                    &mut f,
                    &[(0., 34.), (x, 89.), (0., 156.)],
                    night.scale_alpha(0.68),
                );
            }
        }
        vec![f.into_geometry()]
    }
}

pub(super) fn image<'a>(p: &Programme, h: f32) -> Face<'a> {
    let print = Print::new(p);
    let [sky, mist, _, _] = print.colors();
    let width = h * 16. / 9.;
    container(canvas(print).width(width).height(h))
        .width(width)
        .height(h)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(
                iced::gradient::Linear::new(iced::Radians::PI)
                    .add_stop(0., sky)
                    .add_stop(0.78, mist)
                    .into(),
            ),
            ..Default::default()
        })
        .into()
}

pub(super) fn heading<'a>(
    c: Context<'a>,
    p: &Programme,
    summary: Face<'a>,
) -> Face<'a> {
    let room = c.bounds.width - c.inset() * 2.;
    if room < c.scale(size(c, 636.)) {
        column![
            image(p, (room * 9. / 16.).min(c.scale(size(c, 186.)))),
            summary
        ]
        .spacing(gap(c) * 1.5)
        .into()
    } else {
        row![image(p, (room * 0.19).min(c.scale(size(c, 188.)))), summary]
            .spacing(gap(c) * 2.5)
            .align_y(Alignment::Center)
            .into()
    }
}
