//! The phone shell's restore envelope as bytes the host stores (I5): its
//! library selections, viewport anchors, layout visits, the search draft and
//! the host route each stored navigation frame showed, bounded and validated
//! in Rust. The stack itself is the navigation controller's own slot
//! ([`crate::navigation::PERSIST_SLOT`]).
//!
//! Strings Rust cannot interpret yet stay opaque but bounded: a frame's route
//! is the host's persisted route, and a library's sort, filter and browse
//! selection belong to the browse controls that move in Phase 2. The host
//! checks those against its own types after [`decode`].

use crate::navigation::MAX_PERSISTED_FRAMES;
use serde::{Deserialize, Serialize};

/// Who the envelope belongs to; a restore under another identity is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ShellIdentity {
    /// Canonical server URL.
    pub server_url: String,
    /// Account.
    pub account_id: String,
    /// Login generation.
    pub login_generation: String,
    /// Server identity.
    pub server_id: String,
}

/// A browse tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ShellTab {
    /// Movies.
    Movies,
    /// Series.
    Series,
}

/// A grid or list layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ShellLayout {
    /// Wide cards.
    Wide,
    /// Posters.
    Posters,
}

/// One library's browse selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ShellLibraryView {
    /// Library.
    pub library_id: String,
    /// Its tab.
    pub tab: ShellTab,
    /// The host's sort name.
    pub sort: String,
    /// The host's filter name.
    pub filter: String,
    /// Its layout, if chosen.
    pub layout: Option<ShellLayout>,
    /// The host's browse selection, if any.
    pub browse: Option<String>,
}

/// One viewport anchor (I6): a logical item and the host's hints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ShellViewport {
    /// The surface's viewport key.
    pub key: String,
    /// The first visible item.
    pub item_id: Option<String>,
    /// Index hint.
    pub index: u32,
    /// Offset hint.
    pub offset: u32,
}

/// The host route a stored navigation frame showed, keyed by its frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ShellFrameRoute {
    /// The navigation frame.
    pub frame: u64,
    /// Its host route.
    pub route: String,
}

/// A layout chosen for one visit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ShellLayoutVisit {
    /// The visit.
    pub key: String,
    /// The surface kind; never Channels.
    pub view: String,
    /// The layout choice.
    pub mode: String,
}

/// The phone shell's restorable state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ShellEnvelope {
    /// Owner.
    pub identity: ShellIdentity,
    /// Browse tab.
    pub tab: ShellTab,
    /// Selected movie library.
    pub movie_library_id: Option<String>,
    /// Selected series library.
    pub series_library_id: Option<String>,
    /// The host routes of the stored frames, oldest first: the frames
    /// [`crate::navigation::stored_frames`] names for the stored stack, so
    /// no frame still stored loses its route to frames opened and closed
    /// above it.
    pub frame_routes: Vec<ShellFrameRoute>,
    /// Browse layout.
    pub browse_layout: ShellLayout,
    /// Collection layout.
    pub collection_layout: ShellLayout,
    /// Per-library browse selections.
    pub libraries: Vec<ShellLibraryView>,
    /// Viewport anchors.
    pub viewports: Vec<ShellViewport>,
    /// Per-visit layouts.
    pub layout_visits: Vec<ShellLayoutVisit>,
    /// Search draft.
    pub search_query: String,
    /// Search result tab, as the host names it.
    pub search_result_tab: String,
}

/// The slot the envelope is stored in.
pub const SLOT: &str = "navigation.phone_shell";
/// The largest envelope.
pub const MAX_BYTES: usize = 64 * 1024;
/// Frame routes kept: one per stored navigation frame.
pub const MAX_FRAME_ROUTES: usize = MAX_PERSISTED_FRAMES;
/// Library selections kept.
pub const MAX_LIBRARIES: usize = 16;
/// Viewports kept.
pub const MAX_ANCHORS: usize = 32;
/// Layout visits kept.
pub const MAX_LAYOUT_VISITS: usize = 32;
/// The longest search draft, in characters.
pub const MAX_SEARCH_CHARS: usize = 4096;
const MAX_ROUTE: usize = 8192;
const MAX_ID: usize = 2048;
const MAX_KEY: usize = 8192;
const MAX_NAME: usize = 64;
const MAGIC: &[u8; 4] = b"FXSH";
const VERSION: u8 = 2;

fn present(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max
}

fn last<T>(mut items: Vec<T>, keep: usize) -> Vec<T> {
    let drop = items.len().saturating_sub(keep);
    items.drain(..drop);
    items
}

fn distinct_last<T, K: PartialEq>(
    items: Vec<T>,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    // The newest entry for each key wins, in the order the newest entries came.
    let mut kept: Vec<T> = Vec::new();
    for item in items.into_iter().rev() {
        if !kept.iter().any(|seen| key(seen) == key(&item)) {
            kept.push(item);
        }
    }
    kept.reverse();
    kept
}

impl ShellIdentity {
    fn valid(&self) -> bool {
        [
            &self.server_url,
            &self.account_id,
            &self.login_generation,
            &self.server_id,
        ]
        .iter()
        .all(|part| present(part, MAX_ID))
    }
}

/// The envelope within every bound: one route per frame, the newest entries
/// of each list, and a truncated search draft.
pub fn bounded(mut envelope: ShellEnvelope) -> ShellEnvelope {
    envelope.frame_routes = last(
        distinct_last(
            envelope
                .frame_routes
                .into_iter()
                .filter(|frame| present(&frame.route, MAX_ROUTE))
                .collect(),
            |frame| frame.frame,
        ),
        MAX_FRAME_ROUTES,
    );
    envelope.libraries = last(
        distinct_last(envelope.libraries, |view| {
            (view.tab, view.library_id.clone())
        }),
        MAX_LIBRARIES,
    );
    envelope.viewports = last(
        distinct_last(envelope.viewports, |viewport| viewport.key.clone()),
        MAX_ANCHORS,
    );
    envelope.layout_visits = last(
        distinct_last(envelope.layout_visits, |visit| {
            (visit.key.clone(), visit.view.clone())
        }),
        MAX_LAYOUT_VISITS,
    );
    if envelope.search_query.chars().count() > MAX_SEARCH_CHARS {
        envelope.search_query = envelope
            .search_query
            .chars()
            .take(MAX_SEARCH_CHARS)
            .collect();
    }
    envelope
}

/// The bytes the host stores, or `None` when even the smallest form does not
/// fit. Entries are dropped oldest first, frame routes before viewports,
/// libraries and layout visits, until the envelope fits [`MAX_BYTES`].
pub fn encode(envelope: &ShellEnvelope) -> Option<Vec<u8>> {
    let mut envelope = bounded(envelope.clone());
    loop {
        let bytes = write(&envelope);
        if bytes.len() <= MAX_BYTES {
            return Some(bytes);
        }
        if !envelope.frame_routes.is_empty() {
            envelope.frame_routes.remove(0);
        } else if !envelope.viewports.is_empty() {
            envelope.viewports.remove(0);
        } else if !envelope.libraries.is_empty() {
            envelope.libraries.remove(0);
        } else if !envelope.layout_visits.is_empty() {
            envelope.layout_visits.remove(0);
        } else {
            return None;
        }
    }
}

/// Stored bytes back to an envelope, or `None` for anything malformed (I5).
///
/// The header, identity, enums and every length are checked; entries that
/// fail their own checks are dropped, and the result is [`bounded`].
pub fn decode(bytes: &[u8]) -> Option<ShellEnvelope> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let mut reader = Reader { data: bytes };
    if reader.take(4)? != MAGIC || reader.byte()? != VERSION {
        return None;
    }
    let identity = ShellIdentity {
        server_url: reader.text()?,
        account_id: reader.text()?,
        login_generation: reader.text()?,
        server_id: reader.text()?,
    };
    if !identity.valid() {
        return None;
    }
    let tab = tab_from(reader.byte()?)?;
    let movie_library_id = reader.optional_text()?;
    let series_library_id = reader.optional_text()?;
    if [&movie_library_id, &series_library_id]
        .iter()
        .any(|id| id.as_deref().is_some_and(|id| !present(id, MAX_ID)))
    {
        return None;
    }
    let frame_routes = reader.list(|r| {
        Some(ShellFrameRoute {
            frame: r.long()?,
            route: r.text()?,
        })
    })?;
    let browse_layout = layout_from(reader.byte()?)?;
    let collection_layout = layout_from(reader.byte()?)?;
    let libraries = reader.list(|r| {
        let library_id = r.text()?;
        let tab = tab_from(r.byte()?)?;
        let sort = r.text()?;
        let filter = r.text()?;
        let layout = match r.byte()? {
            0 => None,
            byte => Some(layout_from(byte - 1)?),
        };
        let browse = r.optional_text()?;
        Some(ShellLibraryView {
            library_id,
            tab,
            sort,
            filter,
            layout,
            browse,
        })
    })?;
    let viewports = reader.list(|r| {
        Some(ShellViewport {
            key: r.text()?,
            item_id: r.optional_text()?,
            index: r.number()?,
            offset: r.number()?,
        })
    })?;
    let layout_visits = reader.list(|r| {
        Some(ShellLayoutVisit {
            key: r.text()?,
            view: r.text()?,
            mode: r.text()?,
        })
    })?;
    let search_query = reader.text()?;
    let search_result_tab = reader.text()?;
    if !present(&search_result_tab, MAX_NAME) || !reader.data.is_empty() {
        return None;
    }
    let envelope = ShellEnvelope {
        identity,
        tab,
        movie_library_id,
        series_library_id,
        frame_routes,
        browse_layout,
        collection_layout,
        libraries: libraries
            .into_iter()
            .filter(|view| {
                present(&view.library_id, MAX_ID)
                    && present(&view.sort, MAX_NAME)
                    && present(&view.filter, MAX_NAME)
                    && view
                        .browse
                        .as_deref()
                        .is_none_or(|browse| present(browse, MAX_KEY))
            })
            .collect(),
        viewports: viewports
            .into_iter()
            .filter(|viewport| {
                present(&viewport.key, MAX_KEY)
                    && viewport
                        .item_id
                        .as_deref()
                        .is_none_or(|item| present(item, MAX_ID))
            })
            .collect(),
        layout_visits: layout_visits
            .into_iter()
            .filter(|visit| {
                present(&visit.key, MAX_KEY)
                    && present(&visit.view, MAX_NAME)
                    && present(&visit.mode, MAX_NAME)
                    && visit.view != "Channels"
            })
            .collect(),
        search_query,
        search_result_tab,
    };
    Some(bounded(envelope))
}

fn tab_from(byte: u8) -> Option<ShellTab> {
    match byte {
        0 => Some(ShellTab::Movies),
        1 => Some(ShellTab::Series),
        _ => None,
    }
}

fn tab_byte(tab: ShellTab) -> u8 {
    match tab {
        ShellTab::Movies => 0,
        ShellTab::Series => 1,
    }
}

fn layout_from(byte: u8) -> Option<ShellLayout> {
    match byte {
        0 => Some(ShellLayout::Wide),
        1 => Some(ShellLayout::Posters),
        _ => None,
    }
}

fn layout_byte(layout: ShellLayout) -> u8 {
    match layout {
        ShellLayout::Wide => 0,
        ShellLayout::Posters => 1,
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn text(&mut self, value: &str) {
        self.0
            .extend_from_slice(&(value.len() as u32).to_le_bytes());
        self.0.extend_from_slice(value.as_bytes());
    }

    fn optional_text(&mut self, value: Option<&str>) {
        match value {
            Some(value) => {
                self.0.push(1);
                self.text(value);
            }
            None => self.0.push(0),
        }
    }

    fn number(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn long(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn count(&mut self, len: usize) {
        self.number(len as u32);
    }
}

fn write(envelope: &ShellEnvelope) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(MAGIC);
    w.0.push(VERSION);
    let identity = &envelope.identity;
    w.text(&identity.server_url);
    w.text(&identity.account_id);
    w.text(&identity.login_generation);
    w.text(&identity.server_id);
    w.0.push(tab_byte(envelope.tab));
    w.optional_text(envelope.movie_library_id.as_deref());
    w.optional_text(envelope.series_library_id.as_deref());
    w.count(envelope.frame_routes.len());
    for frame in &envelope.frame_routes {
        w.long(frame.frame);
        w.text(&frame.route);
    }
    w.0.push(layout_byte(envelope.browse_layout));
    w.0.push(layout_byte(envelope.collection_layout));
    w.count(envelope.libraries.len());
    for view in &envelope.libraries {
        w.text(&view.library_id);
        w.0.push(tab_byte(view.tab));
        w.text(&view.sort);
        w.text(&view.filter);
        w.0.push(view.layout.map_or(0, |layout| layout_byte(layout) + 1));
        w.optional_text(view.browse.as_deref());
    }
    w.count(envelope.viewports.len());
    for viewport in &envelope.viewports {
        w.text(&viewport.key);
        w.optional_text(viewport.item_id.as_deref());
        w.number(viewport.index);
        w.number(viewport.offset);
    }
    w.count(envelope.layout_visits.len());
    for visit in &envelope.layout_visits {
        w.text(&visit.key);
        w.text(&visit.view);
        w.text(&visit.mode);
    }
    w.text(&envelope.search_query);
    w.text(&envelope.search_result_tab);
    w.0
}

struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.data.len() < n {
            return None;
        }
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn long(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn text(&mut self) -> Option<String> {
        let len = self.number()? as usize;
        if len > MAX_BYTES {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    fn optional_text(&mut self) -> Option<Option<String>> {
        match self.byte()? {
            0 => Some(None),
            1 => Some(Some(self.text()?)),
            _ => None,
        }
    }

    fn list<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        let count = self.number()? as usize;
        // Every entry takes at least four bytes, so a count past what is
        // left is malformed before any allocation.
        if count > self.data.len() / 4 {
            return None;
        }
        (0..count).map(|_| item(self)).collect()
    }
}
