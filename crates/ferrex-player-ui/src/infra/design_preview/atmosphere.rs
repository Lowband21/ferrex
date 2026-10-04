//! Bounded local-artwork study. No model requests or persistent library writes.
use ferrex_model::{MediaID, MovieID, SeriesID};
use iced::widget::image::Handle;
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct Work {
    pub id: MediaID,
    pub source_id: String,
    pub title: String,
    pub year: i32,
    pub format: String,
    pub overview: String,
    pub genres: Vec<String>,
    pub runtime_minutes: Option<u32>,
    #[serde(skip)]
    pub poster: Handle,
    #[serde(skip)]
    pub backdrop: Option<Handle>,
}
pub fn media_id(index: usize, series: bool) -> MediaID {
    let id =
        Uuid::from_u128(0x61746d6f_7370_7000_8000_000000000000 + index as u128);
    if series {
        MediaID::Series(SeriesID(id))
    } else {
        MediaID::Movie(MovieID(id))
    }
}
pub fn artwork_id(index: usize, backdrop: bool) -> Uuid {
    Uuid::from_u128(
        0x61746d6f_6172_7000_8000_000000000000
            + index as u128 * 2
            + u128::from(backdrop),
    )
}
#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub works: Vec<Work>,
    pub exploring: bool,
    pub direction: usize,
    pub saved: Vec<MediaID>,
    pub notice: Option<String>,
    pub scroll_y: f32,
    pub expanded_region: Option<usize>,
    pub overview_offsets: [f32; 3],
    pub expanded_offsets: [f32; 3],
    #[serde(skip)]
    pub materials: Vec<Handle>,
}
#[derive(Debug, Clone)]
pub enum Action {
    Explore,
    Browse,
    Direction(usize),
    Inspect(MediaID),
    Save(MediaID),
    Scrolled(f32),
    ExpandRegion(usize),
    CollapseRegion,
    RegionScrolled {
        region: usize,
        expanded: bool,
        y: f32,
    },
}

/// Decode fixture originals to the display request budget, as the production
/// image service normally does. The original curated pack remains untouched.
pub fn fixture_image(bytes: &[u8], max_width: u32) -> Result<Handle, String> {
    let decoded = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let max_height = decoded
        .height()
        .saturating_mul(max_width)
        .checked_div(decoded.width())
        .unwrap_or(max_width)
        .max(1);
    let rgba = decoded.thumbnail(max_width, max_height).into_rgba8();
    Ok(Handle::from_rgba(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    ))
}

pub fn region_scroll_id(region: usize, expanded: bool) -> &'static str {
    match (region, expanded) {
        (0, false) => "atmosphere-region-0-overview",
        (1, false) => "atmosphere-region-1-overview",
        (_, false) => "atmosphere-region-2-overview",
        (0, true) => "atmosphere-region-0-expanded",
        (1, true) => "atmosphere-region-1-expanded",
        (_, true) => "atmosphere-region-2-expanded",
    }
}
