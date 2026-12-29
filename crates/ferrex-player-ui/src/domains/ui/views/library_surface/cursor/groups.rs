//! Occupied sort units in the same order as the rendered grid. All libraries
//! has two sections, each with its own heading and possibly a partial last row.
use super::{SurfaceGeometry, SurfaceId};
use ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub label: String,
    /// Position in movies followed by series, without headings or fillers.
    pub start: usize,
    pub count: usize,
    pub series: bool,
}

pub fn project(answer: &AllLibraryIndicesResponse) -> Vec<Group> {
    let source = answer.valid_sort_groups();
    if source.is_empty() {
        return Vec::new();
    }
    let mut groups = Vec::<Group>::with_capacity(source.len());
    let mut start = 0;
    for (series, positions) in [(false, &answer.movies), (true, &answer.series)]
    {
        let mut run = 0;
        let mut prior = None;
        for &position in positions {
            // The server emits each partition in source order. Keep a legacy
            // permutation usable without attaching misleading group labels.
            if prior.is_some_and(|last| position <= last) {
                return Vec::new();
            }
            prior = Some(position);
            while source.get(run + 1).is_some_and(|g| g.start <= position) {
                run += 1;
            }
            let label = &source[run].label;
            if let Some(g) = groups.last_mut()
                && g.series == series
                && g.label == *label
            {
                g.count += 1;
            } else {
                groups.push(Group {
                    label: label.clone(),
                    start,
                    count: 1,
                    series,
                });
            }
            start += 1;
        }
    }
    groups
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub grid: SurfaceGeometry,
    pub movies: usize,
    pub series: usize,
    pub sections: bool,
    pub padding: f32,
    pub height: f32,
}

impl Layout {
    pub fn new(
        id: SurfaceId,
        grid: SurfaceGeometry,
        movies: usize,
        series: usize,
        height: f32,
        whole_rows: bool,
    ) -> Self {
        Self {
            grid,
            movies,
            series,
            sections: id == SurfaceId::BrowseAll,
            padding: if whole_rows {
                0.
            } else {
                SurfaceGeometry::PADDING
            },
            height,
        }
    }

    fn section_height(&self, count: usize) -> f32 {
        if count == 0 && self.sections {
            SurfaceGeometry::SECTION_HEIGHT
        } else {
            count.div_ceil(self.grid.columns) as f32 * self.grid.row_height
        }
    }

    pub fn section_top(&self, series: bool) -> f32 {
        if !self.sections {
            return 0.;
        }
        if series {
            SurfaceGeometry::SECTION_HEIGHT * 2.
                + self.section_height(self.movies)
        } else {
            SurfaceGeometry::SECTION_HEIGHT
        }
    }

    pub fn max_y(&self) -> f32 {
        let content = if self.sections {
            self.section_top(true) + self.section_height(self.series)
        } else {
            self.section_height(self.movies + self.series)
        };
        (content + 2. * self.padding - self.height).max(0.)
    }

    pub fn local_start(&self, group: &Group) -> usize {
        group.start - if group.series { self.movies } else { 0 }
    }

    pub fn offset(&self, series: bool, member: usize) -> f32 {
        let row = member / self.grid.columns;
        let top = self.section_top(series);
        let position = if row == 0 {
            (top - SurfaceGeometry::SECTION_HEIGHT).max(0.)
        } else {
            top + row as f32 * self.grid.row_height
        };
        position.min(self.max_y())
    }

    /// Sample inside the first visible row. The end stop belongs to the
    /// last title, even when its row cannot be scrolled to the top.
    pub fn leading(&self, y: f32) -> usize {
        let count = self.movies + self.series;
        if y > 0. && y + 0.5 >= self.max_y() {
            return count.saturating_sub(1);
        }
        let probe = y + (self.grid.row_height * 0.4).min(self.height * 0.5);
        let in_series = self.movies == 0
            || (self.sections
                && self.series > 0
                && probe
                    >= self.section_top(true)
                        - SurfaceGeometry::SECTION_HEIGHT);
        let (base, length) = if in_series {
            (self.movies, self.series)
        } else {
            (0, self.movies)
        };
        let row = ((probe - self.section_top(in_series) - self.padding)
            / self.grid.row_height)
            .max(0.) as usize;
        base + (row * self.grid.columns).min(length.saturating_sub(1))
    }
}

pub(super) fn group_for(groups: &[Group], position: usize) -> usize {
    groups
        .partition_point(|g| g.start <= position)
        .saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(movies: usize, series: usize) -> Layout {
        Layout::new(
            SurfaceId::BrowseAll,
            SurfaceGeometry {
                columns: 3,
                row_height: 120.,
                card_width: 68.,
                card_height: 110.,
                gap: 10.,
            },
            movies,
            series,
            220.,
            false,
        )
    }

    #[test]
    fn section_headers_partial_rows_and_the_last_page_are_not_members() {
        let layout = fixture(5, 10);
        let mut g = Group {
            label: "A".into(),
            start: 5,
            count: 2,
            series: true,
        };
        assert_eq!(layout.section_top(true), 336.);
        assert_eq!(layout.offset(g.series, layout.local_start(&g)), 288.);
        assert_eq!(
            layout.leading(layout.offset(g.series, layout.local_start(&g))),
            5
        );
        g.start = 7;
        assert_eq!(layout.offset(g.series, layout.local_start(&g)), 288.);
        g.start = 8;
        assert_eq!(layout.offset(g.series, layout.local_start(&g)), 456.);
        assert_eq!(
            layout.leading(layout.offset(g.series, layout.local_start(&g))),
            8
        );
        g.start = 14;
        assert_eq!(
            layout.offset(g.series, layout.local_start(&g)),
            layout.max_y()
        );
        assert_eq!(layout.leading(layout.max_y()), 14);
        assert_eq!(fixture(0, 10).section_top(true), 144.);
        assert_eq!(fixture(0, 10).leading(0.), 0);
        assert_eq!(fixture(5, 0).leading(fixture(5, 0).max_y()), 4);
    }

    #[test]
    fn a_scoped_order_has_no_headings_or_filler() {
        let mut layout = fixture(0, 20);
        layout.sections = false;
        let g = Group {
            label: "Jan 2025".into(),
            start: 6,
            count: 6,
            series: true,
        };
        assert_eq!(layout.offset(g.series, layout.local_start(&g)), 240.);
        assert_eq!(
            layout.leading(layout.offset(g.series, layout.local_start(&g))),
            6
        );
        assert_eq!(layout.max_y(), 636.);
        layout.height = 900.;
        assert_eq!(layout.max_y(), 0.);
    }
}
