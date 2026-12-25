//! Lines and slopes with soft edges.
//!
//! The desktop app runs without antialiasing for meshes, so a plain canvas
//! line would show steps there. These shapes carry their own soft edge: one
//! pixel of falling opacity on each side.

use iced::advanced::graphics::color;
use iced::advanced::graphics::mesh::{self, Mesh, Renderer as _};
use iced::{Color, Point, Rectangle, Renderer, Transformation, Vector};

/// How far an edge fades, in logical pixels.
const FEATHER: f32 = 1.0;

/// Triangles of one drawing.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    vertices: Vec<mesh::SolidVertex2D>,
    indices: Vec<u32>,
}

impl Shape {
    fn vertex(&mut self, at: Point, color: Color) -> u32 {
        let index = self.vertices.len() as u32;
        self.vertices.push(mesh::SolidVertex2D {
            position: [at.x, at.y],
            color: color::pack(color),
        });
        index
    }

    /// Two triangles between two pairs of points that run side by side.
    fn span(&mut self, [a, b]: [u32; 2], [c, d]: [u32; 2]) {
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
        for (index, point) in points.iter().enumerate() {
            let from = points[index.saturating_sub(1)];
            let to = points[(index + 1).min(points.len() - 1)];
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
}
