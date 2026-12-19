//! A rendition is a choice of resources for one edition. The manifest never
//! contains server paths, provider keys or authority to read the assets.
use super::{
    AssetId, Content, EditionId, ItemKind, ItemRef, PartId, RenditionId,
};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum Extent {
    Whole,
    /// A verified, half-open interval in the source timeline.
    Segment {
        start_ms: u64,
        end_ms: u64,
    },
    /// The source covers several items, but their cut points are unknown.
    Shared {
        ordinal: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Part {
    pub id: PartId,
    pub asset: AssetId,
    pub asset_revision: i64,
    pub extent: Extent,
    /// Whole source duration, independent of an excerpt. Absent for documents.
    pub duration_ms: Option<u64>,
}

impl Part {
    fn valid(&self, content: Content) -> bool {
        if self.id.0.is_nil()
            || self.asset.0.is_nil()
            || self.asset_revision < 1
        {
            return false;
        }
        if !content.timed() {
            return self.duration_ms.is_none() && self.extent == Extent::Whole;
        }
        if self
            .duration_ms
            .is_some_and(|n| n == 0 || n > i64::MAX as u64)
        {
            return false;
        }
        match self.extent {
            Extent::Whole | Extent::Shared { .. } => true,
            Extent::Segment { start_ms, end_ms } => {
                start_ms < end_ms
                    && end_ms <= self.duration_ms.unwrap_or(i64::MAX as u64)
            }
        }
    }

    /// A segment-relative bookmark becomes a source offset only when the
    /// interval is known. Completion is a separate event, never a seek to EOF.
    fn source_offset_ms(&self, offset_ms: u64) -> Option<u64> {
        let (start, end) = match self.extent {
            Extent::Whole => (0, self.duration_ms.unwrap_or(i64::MAX as u64)),
            Extent::Segment { start_ms, end_ms } => (start_ms, end_ms),
            Extent::Shared { .. } => return None,
        };
        start.checked_add(offset_ms).filter(|n| *n < end)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Manifest {
    pub target: ItemRef,
    pub kind: ItemKind,
    pub edition: EditionId,
    pub rendition: RenditionId,
    pub revision: i64,
    pub content: Content,
    /// In presentation order. One file may back several different parts.
    pub parts: Vec<Part>,
}

/// Fixed-point fractions avoid non-finite values and cross-language rounding.
pub const PARTS_PER_MILLION: u32 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum Locator {
    Time {
        part: PartId,
        offset_ms: u64,
    },
    Page {
        part: PartId,
        page: u32,
        within_page_ppm: u32,
    },
    Text {
        part: PartId,
        fragment: Option<String>,
        progression_ppm: u32,
    },
}

impl Locator {
    pub const fn part(&self) -> PartId {
        match self {
            Self::Time { part, .. }
            | Self::Page { part, .. }
            | Self::Text { part, .. } => *part,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Bookmark {
    pub target: ItemRef,
    pub edition: EditionId,
    pub manifest_revision: i64,
    pub location: Locator,
}

/// A validated local position. Reflow and pages never become timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedPosition<'a> {
    Time {
        part: &'a Part,
        source_ms: u64,
    },
    Page {
        part: &'a Part,
        page: u32,
        within_page_ppm: u32,
    },
    Text {
        part: &'a Part,
        fragment: Option<&'a str>,
        progression_ppm: u32,
    },
}

impl Manifest {
    pub fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        !self.target.item.0.is_nil()
            && !self.target.library.0.is_nil()
            && !self.edition.0.is_nil()
            && !self.rendition.0.is_nil()
            && self.kind.accepts(self.content)
            && self.revision > 0
            && !self.parts.is_empty()
            && self
                .parts
                .iter()
                .all(|part| part.valid(self.content) && ids.insert(part.id))
    }

    /// Fail closed on a stale edition or revision. A reader must additionally
    /// resolve an index or text fragment against the opened document.
    pub fn resolve<'a>(
        &'a self,
        bookmark: &'a Bookmark,
    ) -> Option<ResolvedPosition<'a>> {
        if !self.valid()
            || bookmark.target != self.target
            || bookmark.edition != self.edition
            || bookmark.manifest_revision != self.revision
        {
            return None;
        }
        let part = self
            .parts
            .iter()
            .find(|p| p.id == bookmark.location.part())?;
        match &bookmark.location {
            Locator::Time { offset_ms, .. } if self.content.timed() => {
                Some(ResolvedPosition::Time {
                    part,
                    source_ms: part.source_offset_ms(*offset_ms)?,
                })
            }
            Locator::Page {
                page,
                within_page_ppm,
                ..
            } if self.content == Content::Pages
                && *within_page_ppm <= PARTS_PER_MILLION =>
            {
                Some(ResolvedPosition::Page {
                    part,
                    page: *page,
                    within_page_ppm: *within_page_ppm,
                })
            }
            Locator::Text {
                fragment,
                progression_ppm,
                ..
            } if self.content == Content::Text
                && *progression_ppm <= PARTS_PER_MILLION
                && fragment.as_ref().is_none_or(|s| {
                    !s.trim().is_empty()
                        && s.len() <= 1024
                        && !s.chars().any(char::is_control)
                }) =>
            {
                Some(ResolvedPosition::Text {
                    part,
                    fragment: fragment.as_deref(),
                    progression_ppm: *progression_ppm,
                })
            }
            _ => None,
        }
    }
}

/// The client advertises tested outputs. Visualization is a local option on
/// an audio renderer and requires neither a second stream nor a server encoder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, deny_unknown_fields)
)]
pub struct Outputs {
    pub audio: bool,
    pub video: bool,
    pub visualization: bool,
    pub pages: bool,
    pub text: bool,
    pub image: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Presentation {
    #[default]
    Automatic,
    Audio,
    Video,
    Visualize,
    Read,
    View,
}

impl Outputs {
    /// Select presentation only. Codec and delivery checks still apply.
    /// An explicit request must never silently switch to another experience.
    pub fn select(
        self,
        kind: ItemKind,
        content: Content,
        request: Presentation,
    ) -> Option<Presentation> {
        use Presentation::*;
        if !kind.accepts(content) {
            return None;
        }
        let audio = self.audio && content.audio();
        let video =
            self.video && content.video() && (!content.audio() || audio);
        let listen = audio
            && matches!(
                kind,
                ItemKind::Recording
                    | ItemKind::Audiobook
                    | ItemKind::PodcastEpisode
            );
        match request {
            Automatic | Video if video => Some(Video),
            Automatic | Audio if listen => Some(Audio),
            Visualize
                if listen
                    && self.visualization
                    && kind == ItemKind::Recording =>
            {
                Some(Visualize)
            }
            Automatic | Read
                if (self.text && content == Content::Text)
                    || (self.pages && content == Content::Pages) =>
            {
                Some(Read)
            }
            Automatic | View if self.image && content == Content::Image => {
                Some(View)
            }
            _ => None,
        }
    }
}
