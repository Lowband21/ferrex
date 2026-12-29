//! Lines, slopes and signs with soft edges, and soft shadows.
//!
//! The desktop app runs without antialiasing for meshes, so a plain canvas
//! line would show steps there. These shapes carry their own soft edge: one
//! pixel of falling opacity on each side.

use iced::advanced::graphics::color;
use iced::advanced::graphics::mesh::{self, Mesh, Renderer as _};
use iced::{Color, Point, Rectangle, Renderer, Transformation, Vector};
use std::f32::consts::TAU;

/// How far an edge fades, in logical pixels.
const FEATHER: f32 = 1.0;

/// Draw a curved outline with coverage at both edges, including in windows
/// that render the canvas without multisampling. Use the very same path as
/// the fill so the two stay together during scaling and animation.
pub fn stroke_path(
    renderer: &mut Renderer,
    clip: Rectangle,
    path: &iced::widget::canvas::Path,
    width: f32,
    color: Color,
) {
    use lyon_path::{PathEvent, iterator::PathIterator};
    let mut outline = Shape::default();
    let mut points = Vec::new();
    for event in path.raw().iter().flattened(0.04) {
        match event {
            PathEvent::Begin { at } => points.push(Point::new(at.x, at.y)),
            PathEvent::Line { to, .. } => points.push(Point::new(to.x, to.y)),
            PathEvent::End { first, close, .. } => {
                if close && points.first() != points.last() {
                    points.push(Point::new(first.x, first.y));
                }
                outline.line(&points, width, color);
                points.clear();
            }
            _ => unreachable!("flattened paths have no curves"),
        }
    }
    outline.draw(renderer, clip);
}

/// Triangles of one drawing.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    vertices: Vec<mesh::SolidVertex2D>,
    indices: Vec<u32>,
}

impl Shape {
    pub(crate) fn vertex(&mut self, at: Point, color: Color) -> u32 {
        let index = self.vertices.len() as u32;
        self.vertices.push(mesh::SolidVertex2D {
            position: [at.x, at.y],
            color: color::pack(color),
        });
        index
    }

    /// Two triangles between two pairs of points that run side by side.
    pub(crate) fn span(&mut self, [a, b]: [u32; 2], [c, d]: [u32; 2]) {
        self.indices.extend([a, b, c, b, d, c]);
    }

    /// A line through the points.
    pub(crate) fn line(&mut self, points: &[Point], width: f32, color: Color) {
        if points.len() < 2 {
            return;
        }
        let half = width.max(FEATHER) / 2.0;
        let (inner, outer) = (half - FEATHER / 2.0, half + FEATHER / 2.0);
        let clear = Color { a: 0.0, ..color };
        let mut before: Option<[u32; 4]> = None;
        // The duplicated endpoint of a loop needs the same join on both
        // sides. Two independent caps leave a notch at the seam.
        let last = points.len() - 1;
        let closed = last > 2 && points[0] == points[last];
        for (index, point) in points.iter().enumerate() {
            let from = if closed && index == 0 {
                points[last - 1]
            } else {
                points[index.saturating_sub(1)]
            };
            let to = if closed && index == last {
                points[1]
            } else {
                points[(index + 1).min(last)]
            };
            let across = across(from, *point, to);
            let row = [
                self.vertex(*point - across * outer, clear),
                self.vertex(*point - across * inner, color),
                self.vertex(*point + across * inner, color),
                self.vertex(*point + across * outer, clear),
            ];
            if let Some(last) = before {
                for step in 0..3 {
                    self.span(
                        [last[step], last[step + 1]],
                        [row[step], row[step + 1]],
                    );
                }
            }
            before = Some(row);
        }
    }

    /// The surface between a line and the ground below it.
    pub(crate) fn area(&mut self, points: &[Point], ground: f32, color: Color) {
        let mut before: Option<[u32; 2]> = None;
        for point in points {
            let row = [
                self.vertex(*point, color),
                self.vertex(Point::new(point.x, ground), color),
            ];
            if let Some(last) = before {
                self.span(last, row);
            }
            before = Some(row);
        }
    }

    /// A bar that is `before` wide on top and `after` wide at the bottom,
    /// going from one color to the other.
    pub(crate) fn taper(
        &mut self,
        bounds: Rectangle,
        (before, after): (f32, f32),
        (top, bottom): (Color, Color),
    ) {
        let (left, upper) = (bounds.x, bounds.y);
        let lower = upper + bounds.height;
        let slope = Vector::new(after - before, bounds.height);
        let length = slope.x.hypot(slope.y).max(f32::EPSILON);
        // How far the slanted edge fades along the horizontal.
        let fade = FEATHER / 2.0 * length / bounds.height.max(1.0);
        let clear = |color: Color| Color { a: 0.0, ..color };
        let mut row = |y: f32, width: f32, color: Color| {
            let solid = left + (width - fade).max(0.0);
            [
                self.vertex(Point::new(left, y), color),
                self.vertex(Point::new(solid, y), color),
                self.vertex(Point::new(left + width + fade, y), clear(color)),
            ]
        };
        let first = row(upper, before, top);
        let last = row(lower, after, bottom);
        for step in 0..2 {
            self.span(
                [first[step], first[step + 1]],
                [last[step], last[step + 1]],
            );
        }
    }

    /// A filled shape without a dent. Its corners go around it against the
    /// clock.
    pub(crate) fn fill(&mut self, corners: &[Point], color: Color) {
        let count = corners.len();
        let clear = Color { a: 0.0, ..color };
        let mut rim: Vec<[u32; 2]> = Vec::with_capacity(count);
        for (index, at) in corners.iter().enumerate() {
            let from = corners[(index + count - 1) % count];
            let to = corners[(index + 1) % count];
            let out = across(from, *at, to) * (FEATHER / 2.0);
            rim.push([
                self.vertex(*at - out, color),
                self.vertex(*at + out, clear),
            ]);
        }
        for pair in rim.windows(2).skip(1) {
            self.indices.extend([rim[0][0], pair[0][0], pair[1][0]]);
        }
        for (index, row) in rim.iter().enumerate() {
            self.span(*row, rim[(index + 1) % count]);
        }
    }

    /// A soft shadow around a shape without a dent: a point, a way between two
    /// of them, or more corners. It is full up to one distance from the shape
    /// and gone at the other, and fades ever more slowly, so that nobody sees
    /// where it ends.
    pub(crate) fn shadow(
        &mut self,
        corners: &[Point],
        (full, gone): (f32, f32),
        color: Color,
    ) {
        const AROUND: usize = 24;
        const STEPS: usize = 8;
        let part = 1.0 / corners.len() as f32;
        let middle = corners.iter().fold(Point::ORIGIN, |sum, corner| {
            sum + Vector::new(corner.x, corner.y) * part
        });
        // Every way out begins at the corner that lies furthest that way.
        let ways: [(Point, Vector); AROUND] = std::array::from_fn(|index| {
            let angle = TAU * (index as f32 + 0.5) / AROUND as f32;
            let out = Vector::new(angle.cos(), angle.sin());
            let far = |corner: &Point| corner.x * out.x + corner.y * out.y;
            let start = corners.iter().max_by(|a, b| far(a).total_cmp(&far(b)));
            (*start.unwrap_or(&middle), out)
        });
        let mut inside = [self.vertex(middle, color); AROUND];
        for step in 0..=STEPS {
            let share = step as f32 / STEPS as f32;
            let reach = full + (gone - full) * share;
            let color = Color {
                a: color.a * (1.0 - share).powi(2),
                ..color
            };
            let ring = ways
                .map(|(start, out)| self.vertex(start + out * reach, color));
            for (index, (from, to)) in inside.iter().zip(&ring).enumerate() {
                let next = (index + 1) % AROUND;
                self.span([*from, inside[next]], [*to, ring[next]]);
            }
            inside = ring;
        }
    }

    /// Where its triangles meet, and how much of a color is there.
    #[cfg(test)]
    pub(crate) fn corners(&self) -> impl Iterator<Item = (Point, f32)> {
        self.vertices.iter().map(|vertex| {
            let [x, y] = vertex.position;
            (Point::new(x, y), vertex.color.components()[3])
        })
    }

    /// Draws the shape, cut at `clip`.
    pub(crate) fn draw(self, renderer: &mut Renderer, clip: Rectangle) {
        if self.indices.is_empty() {
            return;
        }
        renderer.draw_mesh(Mesh::Solid {
            buffers: mesh::Indexed {
                vertices: self.vertices,
                indices: self.indices,
            },
            transformation: Transformation::IDENTITY,
            clip_bounds: clip,
        });
    }
}

/// The direction across a line at a point, long enough to keep its thickness
/// around a corner, but never a spike.
fn across(from: Point, at: Point, to: Point) -> Vector {
    let normal = |from: Point, to: Point| {
        let along = to - from;
        let length = along.x.hypot(along.y);
        (length > f32::EPSILON)
            .then(|| Vector::new(-along.y / length, along.x / length))
    };
    let (first, second) = match (normal(from, at), normal(at, to)) {
        (Some(first), Some(second)) => (first, second),
        (Some(only), None) | (None, Some(only)) => (only, only),
        (None, None) => return Vector::new(0.0, 1.0),
    };
    let sum = first + second;
    let length = sum.x.hypot(sum.y);
    if length < 0.2 {
        return second;
    }
    let middle = Vector::new(sum.x / length, sum.y / length);
    let facing = middle.x * second.x + middle.y * second.y;
    middle * (1.0 / facing.max(0.6))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_keeps_its_place_through_standstill_and_corners() {
        let points = [
            Point::new(0.0, 10.0),
            Point::new(4.0, 10.0),
            // Two samples at the same place must not break the line.
            Point::new(4.0, 10.0),
            Point::new(8.0, 0.0),
            Point::new(12.0, 10.0),
        ];
        let mut shape = Shape::default();
        shape.line(&points, 1.6, Color::WHITE);
        assert_eq!(shape.vertices.len(), points.len() * 4);
        for vertex in &shape.vertices {
            let [x, y] = vertex.position;
            assert!(x.is_finite() && y.is_finite());
            // The sharp corner stays close to its point.
            assert!((-3.0..=15.0).contains(&x) && (-4.0..=14.0).contains(&y));
        }
        let count = shape.vertices.len() as u32;
        assert!(shape.indices.iter().all(|index| *index < count));
    }

    #[test]
    fn nothing_is_drawn_from_a_single_sample() {
        let mut shape = Shape::default();
        shape.line(&[Point::ORIGIN], 1.6, Color::WHITE);
        shape.area(&[Point::ORIGIN], 10.0, Color::WHITE);
        assert!(shape.indices.is_empty());
    }

    #[test]
    fn the_join_on_a_closed_line_meets_on_both_edges() {
        let mut shape = Shape::default();
        shape.line(
            &[
                Point::ORIGIN,
                Point::new(4., 0.),
                Point::new(4., 5.),
                Point::ORIGIN,
            ],
            1.25,
            Color::WHITE,
        );
        let vertices: Vec<_> = shape.corners().collect();
        assert_eq!(vertices[..4], vertices[vertices.len() - 4..]);
    }

    #[test]
    fn a_filled_shape_fades_outside_of_its_corners() {
        let mut sign = Shape::default();
        let corners = [(-10.0, -10.0), (-10.0, 10.0), (10.0, 0.0)];
        sign.fill(&corners.map(|(x, y)| Point::new(x, y)), Color::WHITE);
        for rim in sign.vertices.chunks(2) {
            let [solid, gone] = [rim[0], rim[1]].map(|vertex| {
                let [x, y] = vertex.position;
                (x.hypot(y), vertex.color.components()[3])
            });
            assert!(solid.0 < gone.0);
            assert_eq!((solid.1, gone.1), (1.0, 0.0));
        }
    }

    #[test]
    fn a_shadow_is_full_beside_its_shape_and_gone_at_its_end() {
        let mut shadow = Shape::default();
        let way = [Point::ORIGIN, Point::new(40.0, 0.0)];
        shadow.shadow(&way, (4.0, 22.0), Color::BLACK);
        for vertex in &shadow.vertices {
            let [x, y] = vertex.position;
            let far = (x - x.clamp(0.0, 40.0)).hypot(y);
            let seen = vertex.color.components()[3];
            if far < 4.01 {
                assert_eq!(seen, 1.0);
            } else if far > 21.99 {
                assert_eq!(seen, 0.0);
            } else {
                assert!(0.0 < seen && seen < 1.0);
            }
        }
    }
}
