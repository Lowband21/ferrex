//! Retained server-ordered identities. No catalogue hydration, merging or sort.
use super::{ItemKey, MediaKey, SurfaceGeometry};

#[derive(Debug, Default)]
pub struct BrowseIndex {
    pub movies: Vec<MediaKey>,
    pub series: Vec<MediaKey>,
}
impl BrowseIndex {
    pub fn groups(&self) -> [&[MediaKey]; 2] {
        [&self.movies, &self.series]
    }
    pub fn key(media: MediaKey) -> ItemKey {
        ItemKey(format!("{}:{:?}", media.library_id, media.media_id))
    }
    pub fn anchor(
        &self,
        geometry: SurfaceGeometry,
        offset: f32,
    ) -> Option<MediaKey> {
        let mut top = 0.0;
        for items in self.groups() {
            top += SurfaceGeometry::SECTION_HEIGHT;
            let height = if items.is_empty() {
                SurfaceGeometry::SECTION_HEIGHT
            } else {
                items.len().div_ceil(geometry.columns) as f32
                    * geometry.row_height
            };
            if offset < top + height {
                let index = (((offset - top).max(0.0) / geometry.row_height)
                    .floor() as usize
                    * geometry.columns)
                    .min(items.len().saturating_sub(1));
                if let Some(media) = items.get(index) {
                    return Some(*media);
                }
            }
            top += height;
        }
        self.groups().iter().rev().find_map(|g| g.last().copied())
    }
    pub fn visible(
        &self,
        geometry: SurfaceGeometry,
        surface: &super::SurfaceState,
        limit: usize,
    ) -> Vec<MediaKey> {
        let mut result = Vec::new();
        let mut top = 0.0;
        for items in self.groups() {
            top += SurfaceGeometry::SECTION_HEIGHT;
            let rows = geometry.section_rows(items.len(), top, surface);
            let start = (rows.start * geometry.columns).min(items.len());
            let end = (rows.end * geometry.columns).min(items.len());
            result.extend(
                items[start..end]
                    .iter()
                    .copied()
                    .take(limit.saturating_sub(result.len())),
            );
            top += if items.is_empty() {
                SurfaceGeometry::SECTION_HEIGHT
            } else {
                items.len().div_ceil(geometry.columns) as f32
                    * geometry.row_height
            };
        }
        result
    }
    pub fn offset(
        &self,
        geometry: SurfaceGeometry,
        key: Option<MediaKey>,
    ) -> f32 {
        let Some(key) = key else { return 0.0 };
        let mut top = 0.0;
        for items in self.groups() {
            top += SurfaceGeometry::SECTION_HEIGHT;
            if let Some(index) = items.iter().position(|media| *media == key) {
                return top
                    + (index / geometry.columns) as f32 * geometry.row_height;
            }
            top += if items.is_empty() {
                SurfaceGeometry::SECTION_HEIGHT
            } else {
                items.len().div_ceil(geometry.columns) as f32
                    * geometry.row_height
            };
        }
        0.0
    }
}
