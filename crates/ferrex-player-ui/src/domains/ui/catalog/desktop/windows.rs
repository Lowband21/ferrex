//! A measured range drives both card and art reads. Random seeks never
//! replay a chain of cursors. The older API and ordered children use a
//! cursor per accepted window so the user can still scroll continuously.
use super::*;
use futures::{
    future::{AbortHandle, Abortable},
    stream::once,
};
use std::{collections::BTreeMap, ops::Range};

const PAGE: usize = 50;
const MAX_READS: usize = 2;
const HOT_PAGES: usize = 6;

struct InFlight {
    id: Uuid,
    abort: AbortHandle,
}
impl Drop for InFlight {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

/// A fresh head can have a different order even when the count is the
/// same. Show the old, consistent visit until its visible replacements
/// are ready. Never attach a new position to a card from the previous order.
struct Replacement {
    head: CatalogPage,
    pages: BTreeMap<usize, CatalogPage>,
}

#[derive(Default)]
pub(super) struct Windows {
    pub(super) stops: jump::Stops,
    replacement: Option<Replacement>,
    check_again: bool,
    head_pending: bool,
    extra: BTreeMap<usize, CatalogPage>,
    cursors: BTreeMap<usize, CatalogCall>,
    received: usize,
    pending: HashMap<usize, InFlight>,
    failed: bool,
    geometry: Option<(usize, f32)>,
    range: Range<usize>,
    visit: Option<Visit>,
    dirty: bool,
}

impl Windows {
    pub(super) fn failed(&self) -> bool {
        self.failed
    }
    pub(super) fn retry(&mut self) {
        self.failed = false;
        self.dirty = true;
    }
    fn retire(&mut self) {
        self.pending.clear();
        self.visit = None;
    }
}

pub(super) struct Saved {
    route: CatalogRoute,
    page: CatalogPage,
    more: Option<CatalogCall>,
    previous: Vec<CatalogCall>,
    grid: library_surface::SurfaceState,
    data: Windows,
}

impl Surface {
    pub(in crate::domains::ui::catalog) fn total(
        &self,
        page: &CatalogPage,
    ) -> usize {
        page.grid.as_ref().map_or_else(
            || self.browser.windows.received.max(page.titles.len()),
            |g| g.total as usize,
        )
    }

    pub(in crate::domains::ui::catalog) fn at(
        &self,
        index: usize,
    ) -> Option<(&CatalogTitle, Option<&CatalogCard>)> {
        let page = self.page.as_ref()?;
        let (entry, i) = if index < page.titles.len() {
            (page, index)
        } else {
            let (&offset, page) =
                self.browser.windows.extra.range(..=index).next_back()?;
            (page, index - offset)
        };
        let title = entry.titles.get(i)?;
        let card = entry.grid.as_ref().and_then(|g| g.cards.get(i));
        Some((title, card))
    }

    pub(in crate::domains::ui::catalog) fn browse_range(&self) -> Range<usize> {
        self.browser.windows.range.clone()
    }

    pub(in crate::domains::ui::catalog) fn page_with(
        &self,
        item: &str,
    ) -> Option<&CatalogPage> {
        self.page
            .iter()
            .chain(self.browser.windows.extra.values())
            .find(|p| p.titles.iter().any(|title| title.target.item == item))
    }

    pub(in crate::domains::ui::catalog) fn forget_windows(&mut self) {
        self.browser.windows = Windows::default();
        self.browser.editor = None;
    }

    pub(in crate::domains::ui::catalog) fn save_range(
        &mut self,
        route: CatalogRoute,
    ) {
        if !self.browser.enabled
            || !matches!(
                route,
                CatalogRoute::Titles { .. } | CatalogRoute::Children { .. }
            )
        {
            return;
        }
        let Some(page) = self.page.take() else {
            return;
        };
        let mut data = std::mem::take(&mut self.browser.windows);
        data.retire();
        data.replacement = None;
        self.browser.saved.push(Saved {
            route,
            page,
            more: self.next.take(),
            previous: std::mem::take(&mut self.previous),
            grid: std::mem::replace(&mut self.grid, view::fresh_grid()),
            data,
        });
    }

    pub(in crate::domains::ui::catalog) fn restore_range(
        &mut self,
    ) -> Option<Task<DomainMessage>> {
        let route = self.nav.visit().route;
        if self.browser.saved.last()?.route != route {
            return None;
        }
        let saved = self.browser.saved.pop()?;
        self.grid = saved.grid;
        self.browser.windows = saved.data;
        self.page = Some(saved.page);
        self.next = saved.more;
        self.previous = saved.previous;
        self.busy = false;
        self.reviewing = false;
        self.last_check = Instant::now()
            .checked_sub(CHECK_EVERY)
            .unwrap_or_else(Instant::now);
        let place = self.restore_grid();
        let refresh = self.refresh_cards().unwrap_or_default();
        Some(Task::batch([place, refresh]))
    }

    pub(in crate::domains::ui::catalog) fn refreshing_grid(&self) -> bool {
        self.browser.windows.replacement.is_some()
            || self.browser.editor.is_some()
    }

    pub(in crate::domains::ui::catalog) fn retry_grid(&self) -> bool {
        self.browser.windows.check_again
    }

    /// Revalidate the saved result set after returning from playback or
    /// editing a favorite. A library changes feed alone cannot see either.
    pub(in crate::domains::ui::catalog) fn refresh_cards(
        &mut self,
    ) -> Option<Task<DomainMessage>> {
        if self.busy
            || self.reviewing
            || !grid(self)
            || self.refreshing_grid()
            || self.page.as_ref()?.grid.is_none()
        {
            return None;
        }
        let read = self.window_call(0, None)?;
        self.last_check = Instant::now();
        self.reviewing = true;
        let token = self.token();
        let connection = self.connection.clone();
        Some(Task::perform(
            async move { connection.exchange(&read).await },
            move |answer| msg(Message::Review(token, Box::new(answer))),
        ))
    }

    fn query_for(
        &self,
        offset: usize,
        snapshot: Option<&CatalogPage>,
    ) -> Option<CatalogGridQuery> {
        let s = &self.browser;
        let view = if self.shelf == "library"
            && (!self.submitted.is_empty()
                || s.activity.is_some()
                || s.filters.iter().any(|(key, _)| *key != "artwork"))
        {
            "all"
        } else {
            self.shelf
        };
        let query = CatalogGridQuery {
            view: view.into(),
            query: self.submitted.clone(),
            sort: s.sort.key.into(),
            descending: s.sort.descending,
            filters: s
                .filters
                .iter()
                .map(|(key, v)| ((*key).to_string(), v.clone()))
                .collect(),
            activity: s.activity.map(str::to_string),
            offset: u32::try_from(offset).ok()?,
            limit: PAGE as u16,
            revision: snapshot.map(|p| p.revision),
            viewer_revision: snapshot
                .and_then(|p| p.grid.as_ref()?.viewer_revision),
        };
        Some(query)
    }

    fn window_call(
        &self,
        offset: usize,
        snapshot: Option<&CatalogPage>,
    ) -> Option<CatalogCall> {
        let query = self.query_for(offset, snapshot)?;
        self.session()?.grid(&self.selected()?.id, &query).ok()
    }

    pub(in crate::domains::ui::catalog) fn following(
        &self,
        page: &CatalogPage,
    ) -> Option<following::Following> {
        if !self.browser.enabled {
            return None;
        }
        let count = page.titles.len();
        if let Some(window) = &page.grid {
            let next = window.offset as usize + count;
            if next >= window.total as usize {
                return None;
            }
            return Some(following::Following::grid(
                page.library.clone(),
                self.query_for(next, Some(page))?,
                window.total,
                count,
            ));
        }
        let w = &self.browser.windows;
        let start = w
            .extra
            .iter()
            .find_map(|(&offset, p)| std::ptr::eq(p, page).then_some(offset))
            .unwrap_or(0);
        let call = w.cursors.get(&(start + count)).or_else(|| {
            (start + count == w.received)
                .then_some(self.next.as_ref())
                .flatten()
        })?;
        Some(following::Following::cursor(call.clone(), count))
    }
}

pub(in crate::domains::ui::catalog) fn first(
    s: &mut Surface,
) -> Option<CatalogCall> {
    if !grid(s) || s.browser.legacy || !s.is_collection() {
        return None;
    }
    let call = s.window_call(0, None)?;
    let w = &mut s.browser.windows;
    w.retire();
    w.head_pending = true;
    Some(call)
}

pub(in crate::domains::ui::catalog) fn request_failed(
    state: &mut State,
    error: HistoryError,
) -> DomainUpdateResult {
    if let Some(s) = state.catalog.surface.as_mut()
        && grid(s)
        && std::mem::take(&mut s.browser.windows.head_pending)
        && (matches!(error.failure, HistoryFailure::Unsupported)
            || matches!(error.status, Some(404 | 405)))
    {
        s.browser.legacy = true;
        s.browser.sort = Sort::default();
        s.browser.activity = None;
        s.browser.filters.clear();
        return done(s.on_route().unwrap_or_default());
    }
    failure(state, error)
}

pub(in crate::domains::ui::catalog) fn refreshed(
    s: &mut Surface,
    page: CatalogPage,
) -> Task<DomainMessage> {
    // A background update should not close an editor or lose a draft.
    if s.browser.editor.is_some() {
        s.browser.windows.check_again = true;
        return Task::none();
    }
    if std::mem::take(&mut s.browser.windows.check_again) {
        s.browser.windows.dirty = true;
    }
    let unchanged = s.page.as_ref().is_some_and(|old| {
        old.library == page.library
            && old.revision == page.revision
            && old
                .grid
                .as_ref()
                .zip(page.grid.as_ref())
                .is_some_and(|(a, b)| a.total == b.total)
    });
    if unchanged {
        if s.page.as_ref() == Some(&page) {
            return Task::none();
        }
        if s.query_for(0, None).is_some_and(|q| !q.personal_order()) {
            let windows = &mut s.browser.windows;
            windows.retire();
            windows.dirty = true;
            s.page = Some(page);
            return Task::none();
        }
    }
    let windows = &mut s.browser.windows;
    if page.grid.is_some()
        && windows.range.end > PAGE
        && !windows.extra.is_empty()
        && s.page.as_ref().is_some_and(|old| {
            old.library == page.library && old.grid.is_some()
        })
    {
        windows.pending.clear();
        windows.replacement = Some(Replacement {
            head: page,
            pages: Default::default(),
        });
        windows.failed = false;
        windows.dirty = true;
        return Task::none();
    }
    // A membership or order change retires every old button and index.
    s.nav.refresh();
    accept(s, page, None)
}

pub(in crate::domains::ui::catalog) fn accept(
    s: &mut Surface,
    page: CatalogPage,
    next: Option<CatalogCall>,
) -> Task<DomainMessage> {
    let initial = grid(s);
    if initial {
        let geometry = s.browser.windows.geometry;
        if page.grid.is_none() && s.browser.windows.head_pending {
            s.browser.legacy = true;
        }
        s.browser.windows = Windows {
            stops: jump::Stops::of(&page),
            received: page.titles.len(),
            geometry,
            dirty: true,
            ..Default::default()
        };
    }
    s.page = Some(page);
    s.next = next;
    if initial {
        s.restore_grid()
    } else {
        Task::batch([s.art(), s.restore_grid()])
    }
}

fn wanted(
    page: &CatalogPage,
    windows: &Windows,
    range: &Range<usize>,
    more: bool,
) -> Vec<usize> {
    let loaded = windows.received.max(page.titles.len());
    let mut offsets = vec![];
    if let Some(grid) = &page.grid {
        let total = grid.total as usize;
        let first = range.start / PAGE * PAGE;
        let end = range.end.div_ceil(PAGE) * PAGE;
        offsets
            .extend((first..end.min(total)).step_by(PAGE).filter(|i| *i > 0));
        if end < total && end > 0 {
            offsets.push(end);
        }
        if first > PAGE {
            offsets.push(first - PAGE);
        }
    } else {
        let start = windows
            .cursors
            .range(..=range.start)
            .next_back()
            .map_or(0, |(&i, _)| i);
        offsets.extend(
            windows
                .cursors
                .range(start..range.end.saturating_add(8))
                .map(|(&i, _)| i),
        );
        if more
            && range.end + 8 >= loaded
            && !windows.cursors.contains_key(&loaded)
        {
            offsets.push(loaded);
        }
    }
    offsets
}

fn reflow(
    old: Option<(usize, f32)>,
    geo: SurfaceGeometry,
    count: usize,
    grid: &mut library_surface::SurfaceState,
    picked: Option<usize>,
) -> bool {
    let mut next = grid.scroll_y;
    if let Some((columns, height)) = old
        && (columns != geo.columns || (height - geo.row_height).abs() > 0.5)
    {
        // A selected letter can start partway across a row. Keep that
        // member, even when the next layout shows only one title per row.
        next = if let Some(member) = picked {
            (member / geo.columns) as f32 * geo.row_height
        } else {
            let row = grid.scroll_y / height.max(1.);
            let anchor = row.floor() as usize * columns;
            ((anchor / geo.columns) as f32 + row.fract()) * geo.row_height
        };
    }
    let bottom = count.div_ceil(geo.columns) as f32 * geo.row_height
        + 2. * SurfaceGeometry::PADDING
        - grid.viewport_height;
    next = next.min(bottom.max(0.));
    if (next - grid.scroll_y).abs() < 0.5 {
        return false;
    }
    grid.scroll_y = next;
    true
}

pub(in crate::domains::ui::catalog) fn demand(
    state: &mut State,
) -> Task<DomainMessage> {
    let Some(s) = current(state).filter(|s| s.page.is_some() && !s.busy) else {
        return Task::none();
    };
    let (geo, _) = geometry(state, s, s.mode);
    let s = state.catalog.surface.as_mut().expect("current browser");
    let visit = s.token();
    let page = s.page.as_ref().expect("checked above");
    let total = s.total(page);
    let w = &mut s.browser.windows;
    let shifted = reflow(w.geometry, geo, total, &mut s.grid, w.stops.anchor);
    w.geometry = Some((geo.columns, geo.row_height));
    let range = geo.visible(total, &s.grid);
    if w.visit == Some(visit) && !w.dirty && w.range == range && !shifted {
        return Task::none();
    }
    if w.visit != Some(visit) {
        w.retire();
        w.visit = Some(visit);
    }
    w.range = range.clone();
    w.dirty = false;
    if w.check_again {
        return if shifted {
            Task::batch([s.restore_grid(), s.art()])
        } else {
            s.art()
        };
    }
    if w.replacement.is_some() {
        return replace(s, range, shifted);
    }
    let offsets = wanted(page, w, &range, s.next.is_some());
    w.pending.retain(|offset, _| offsets.contains(offset));
    let cap = HOT_PAGES.max(offsets.len());
    while w.extra.len() > cap {
        let far = w
            .extra
            .keys()
            .filter(|n| !offsets.contains(n))
            .max_by_key(|n| n.abs_diff(range.start))
            .copied();
        let Some(far) = far else {
            break;
        };
        w.extra.remove(&far);
    }
    let mut tasks = Vec::new();
    for offset in offsets {
        let page = s.page.as_ref().expect("grid page");
        let w = &s.browser.windows;
        if w.pending.len() >= MAX_READS || w.failed {
            break;
        }
        // Keep the previous visible cards on screen during a viewer-only
        // refresh. The library order cannot change for a static query.
        let fresh = w.extra.get(&offset).is_some_and(|p| {
            p.grid.as_ref().map(|g| g.viewer_revision)
                == page.grid.as_ref().map(|g| g.viewer_revision)
        });
        if fresh || w.pending.contains_key(&offset) {
            continue;
        }
        let call = if page.grid.is_some() {
            s.window_call(offset, Some(page))
        } else {
            w.cursors.get(&offset).or(s.next.as_ref()).cloned()
        };
        let Some(call) = call else {
            continue;
        };
        if page.grid.is_none() {
            s.browser.windows.cursors.insert(offset, call.clone());
        }
        tasks.push(read_window(s, visit, offset, call));
    }
    if shifted {
        tasks.push(s.restore_grid());
    }
    tasks.push(s.art());
    Task::batch(tasks)
}

fn read_window(
    s: &mut Surface,
    visit: Visit,
    offset: usize,
    call: CatalogCall,
) -> Task<DomainMessage> {
    let (abort, registration) = AbortHandle::new_pair();
    let id = Uuid::new_v4();
    s.browser
        .windows
        .pending
        .insert(offset, InFlight { id, abort });
    let connection = s.connection.clone();
    let read = once(async move { connection.exchange(&call).await });
    Task::run(Abortable::new(read, registration), move |answer| {
        msg(Message::Window(visit, id, offset, Box::new(answer)))
    })
}

fn replace(
    s: &mut Surface,
    range: Range<usize>,
    shifted: bool,
) -> Task<DomainMessage> {
    let visit = s.token();
    let w = &mut s.browser.windows;
    let next = w.replacement.as_mut().expect("refreshing a grid");
    let total = next.head.grid.as_ref().expect("grid refresh").total as usize;
    // If a filter has shrunk the result set, load the last visible rows.
    let end = range.end.min(total);
    let start = end.saturating_sub(range.len()) / PAGE * PAGE;
    let offsets = (start..end)
        .step_by(PAGE)
        .filter(|&n| n > 0)
        .collect::<Vec<_>>();
    w.pending.retain(|n, _| offsets.contains(n));
    next.pages.retain(|n, _| offsets.contains(n));
    let missing = offsets
        .into_iter()
        .filter(|n| !next.pages.contains_key(n))
        .collect::<Vec<_>>();
    if missing.is_empty() && s.browser.editor.is_none() {
        let next = w.replacement.take().unwrap();
        s.nav.refresh();
        let restore = accept(s, next.head, None);
        let w = &mut s.browser.windows;
        w.extra = next.pages;
        w.range = range;
        return Task::batch([restore, s.art()]);
    }
    // Do not retire an open filter draft. Commit after the panel closes.
    if s.browser.editor.is_some() {
        w.dirty = true;
    }
    let mut tasks = Vec::new();
    for offset in missing {
        let w = &s.browser.windows;
        if w.failed || w.pending.len() >= MAX_READS {
            break;
        }
        if w.pending.contains_key(&offset) {
            continue;
        }
        let head = &w.replacement.as_ref().unwrap().head;
        let Some(call) = s.window_call(offset, Some(head)) else {
            s.browser.windows.failed = true;
            break;
        };
        tasks.push(read_window(s, visit, offset, call));
    }
    if shifted {
        tasks.push(s.restore_grid());
    }
    Task::batch(tasks)
}

pub(in crate::domains::ui::catalog) fn received(
    state: &mut State,
    id: Uuid,
    offset: usize,
    answer: Result<CatalogAnswer, HistoryError>,
) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_mut().filter(|s| grid(s)) else {
        return none();
    };
    let w = &mut s.browser.windows;
    let Some(first) = w
        .replacement
        .as_ref()
        .map(|next| &next.head)
        .or(s.page.as_ref())
    else {
        return none();
    };
    if w.pending.get(&offset).is_none_or(|r| r.id != id) {
        return none();
    }
    w.pending.remove(&offset);
    w.dirty = true;
    let answer = match answer {
        Err(e) if matches!(e.failure, HistoryFailure::Conflict) => {
            if first.grid.is_some() {
                // Another publication won the race. Leave the last complete
                // window visible and retire all reads against this snapshot.
                w.pending.clear();
                w.replacement = None;
                w.dirty = false;
                // A busy scanner may publish again before the next page.
                // Bound retries to the normal refresh cadence.
                w.check_again = true;
                if s.last_check.elapsed() >= CHECK_EVERY {
                    return done(s.refresh_cards().unwrap_or_default());
                }
                return none();
            }
            return done(s.on_route().unwrap_or_default());
        }
        Err(e) if matches!(e.failure, HistoryFailure::Unavailable) => {
            w.failed = true;
            return none();
        }
        Err(e) => return failure(state, e),
        Ok(answer) => answer,
    };
    let page = match answer.data {
        CatalogData::Page(p) => Some(p),
        CatalogData::Children(c) => c.page,
        _ => None,
    };
    let Some(page) = page else {
        w.failed = true;
        return none();
    };
    let consistent = match (&first.grid, &page.grid) {
        (Some(a), Some(b)) => {
            a.total == b.total
                && a.viewer_revision == b.viewer_revision
                && b.offset as usize == offset
                && b.cards.len() == page.titles.len()
        }
        (None, None) => true,
        _ => false,
    };
    if !consistent
        || first.library != page.library
        || first.revision != page.revision
        || (page.titles.is_empty()
            && (page.grid.is_some() || answer.next.is_some()))
    {
        w.failed = true;
        return none();
    }
    if page.grid.is_none() && offset == w.received {
        w.received += page.titles.len();
        s.next = answer.next;
    }
    if let Some(next) = &mut w.replacement {
        next.pages.insert(offset, page);
    } else {
        w.extra.insert(offset, page);
    }
    none()
}

#[cfg(test)]
mod tests {
    use super::super::super::desktop_tests::{browse, fixture, title};
    use super::*;

    fn seek(state: &mut State, index: usize) {
        let s = current(state).unwrap();
        let (geo, _) = geometry(state, s, s.mode);
        state.catalog.surface.as_mut().unwrap().grid.scroll_y =
            (index / geo.columns) as f32 * geo.row_height;
        drop(demand(state));
    }

    fn answer(state: &mut State, offset: usize, music: bool) {
        let s = current(state).unwrap();
        let id = s.browser.windows.pending[&offset].id;
        let mut page =
            s.browser.windows.replacement.as_ref().map_or_else(
                || s.page.clone().unwrap(),
                |next| next.head.clone(),
            );
        page.grid.as_mut().unwrap().offset = offset as u32;
        page.titles =
            (offset..offset + PAGE).map(|i| title(music, i)).collect();
        drop(received(
            state,
            id,
            offset,
            Ok(CatalogAnswer {
                data: CatalogData::Page(page),
                next: None,
            }),
        ));
        drop(demand(state));
    }

    #[tokio::test]
    async fn the_edge_picker_requests_only_the_destination_and_rejects_a_replaced_order()
     {
        for music in [true, false] {
            let mut state = fixture(music).await;
            browse(&mut state, music);
            let s = current(&state).unwrap();
            let (id, mode, visit) =
                (s.browser.windows.stops.id, s.mode, s.token());
            let (geo, _) = geometry(&state, s, mode);
            let jump = |stop| Message::Jump(visit, id, mode, stop, 710.);
            drop(update(&mut state, jump(1)));
            let s = current(&state).unwrap();
            let w = &s.browser.windows;
            assert_eq!(
                s.grid.scroll_y,
                (5103 / geo.columns) as f32 * geo.row_height
            );
            assert!(w.range.contains(&5103));
            assert!(w.pending.contains_key(&5100));
            assert!(
                w.pending.len() <= MAX_READS
                    && w.pending.keys().all(|n| n.abs_diff(5100) <= PAGE)
            );
            answer(&mut state, 5100, music);
            let s = current(&state).unwrap();
            assert_eq!(s.at(5103).unwrap().0.target, title(music, 5103).target);
            let y = s.grid.scroll_y;
            drop(update(&mut state, jump(usize::MAX)));
            assert_eq!(current(&state).unwrap().grid.scroll_y, y);
            let s = state.catalog.surface.as_mut().unwrap();
            let mut replacement = s.page.clone().unwrap();
            replacement.grid.as_mut().unwrap().groups =
                vec![("A".into(), 12410)];
            drop(accept(s, replacement, None));
            let next = s.browser.windows.stops.id;
            assert_ne!(next, id);
            drop(update(&mut state, jump(2)));
            assert_eq!(current(&state).unwrap().grid.scroll_y, y);
            // One very large letter still supports free movement within it.
            drop(update(
                &mut state,
                Message::Jump(visit, next, mode, 12000, 710.),
            ));
            assert!(
                current(&state)
                    .unwrap()
                    .browser
                    .windows
                    .range
                    .contains(&12000)
            );
            drop(update(
                &mut state,
                Message::Jump(visit, next, mode, 5103, 710.),
            ));
            state.catalog.surface.as_mut().unwrap().mode = ViewMode::Wide;
            drop(demand(&mut state));
            let s = current(&state).unwrap();
            let (geo, _) = geometry(&state, s, ViewMode::Wide);
            assert_eq!(
                s.grid.scroll_y,
                (5103 / geo.columns) as f32 * geo.row_height
            );
        }
    }

    #[tokio::test]
    async fn changed_order_never_clears_a_live_viewport_or_reuses_its_buttons()
    {
        for music in [true, false] {
            let mut state = fixture(music).await;
            browse(&mut state, music);
            seek(&mut state, 5015);
            answer(&mut state, 5000, music);
            let s = current(&state).unwrap();
            let id = s.at(5015).unwrap().0.target.item.clone();
            let y = s.grid.scroll_y;
            let old = s.token();
            let old_button = Message::Click(old, Action::Detail(id.clone()));
            let mut next = s.page.clone().unwrap();
            next.revision += 1;
            next.grid.as_mut().unwrap().total += 1;
            next.grid.as_mut().unwrap().groups[2].1 += 1;
            next.grid.as_mut().unwrap().cards[15].favorite = true;
            let revision = next.revision;
            drop(refreshed(state.catalog.surface.as_mut().unwrap(), next));
            drop(demand(&mut state));
            let s = current(&state).unwrap();
            assert_eq!(s.token(), old);
            assert_ne!(s.page.as_ref().unwrap().revision, revision);
            assert_eq!(s.at(5015).unwrap().0.target.item, id);
            assert!(!s.at(5015).unwrap().1.unwrap().favorite);
            assert!(s.browser.windows.pending.contains_key(&5000));
            for _ in 0..4 {
                let w = &current(&state).unwrap().browser.windows;
                if w.replacement.is_none() {
                    break;
                }
                let offset = *w.pending.keys().next().unwrap();
                answer(&mut state, offset, music);
            }
            let s = current(&state).unwrap();
            assert_ne!(s.token(), old);
            assert_eq!(s.grid.scroll_y, y);
            assert_eq!(s.page.as_ref().unwrap().revision, revision);
            assert_eq!(s.at(5015).unwrap().0.target.item, id);
            assert!(s.at(5015).unwrap().1.unwrap().favorite);
            drop(update(&mut state, old_button));
            assert!(current(&state).is_some());
        }
    }

    #[tokio::test]
    async fn arbitrary_seeks_keep_a_bounded_set_and_restore_the_exact_detail_parent()
     {
        for music in [true, false] {
            let mut state = fixture(music).await;
            browse(&mut state, music);
            let old_visit = current(&state).unwrap().token();
            for i in 1..=10 {
                let offset = 500 * i;
                seek(&mut state, offset);
                assert!(
                    current(&state).unwrap().browser.windows.pending.len()
                        <= MAX_READS
                );
                answer(&mut state, offset, music);
                let s = current(&state).unwrap();
                let (title, _) = s.at(offset).unwrap();
                assert!(title.title.ends_with(&(offset / 10 + 1).to_string()));
                assert!(s.browser.windows.extra.len() <= HOT_PAGES);
            }
            let s = current(&state).unwrap();
            let y = s.grid.scroll_y;
            let target = s.at(5000).unwrap().0.target.item.clone();
            let click =
                Message::Click(s.token(), Action::Detail(target.clone()));
            drop(update(&mut state, click));
            assert!(contextual(&state));
            assert_eq!(
                state.catalog.surface.as_ref().unwrap().browser.saved.len(),
                1
            );
            drop(back(&mut state));
            drop(demand(&mut state));
            let s = current(&state).unwrap();
            assert_ne!(s.token(), old_visit);
            assert_eq!(s.at(5000).unwrap().0.target.item, target);
            assert_eq!(s.grid.scroll_y, y);
            assert!(s.browser.saved.is_empty());
            let token = s.token();
            let mut page = s.page.clone().unwrap();
            let grid = page.grid.as_mut().unwrap();
            grid.viewer_revision = Some(45);
            grid.cards[0].favorite = true;
            let s = state.catalog.surface.as_mut().unwrap();
            drop(s.refresh_cards());
            assert!(s.reviewing);
            drop(update(
                &mut state,
                Message::Review(
                    token,
                    Box::new(Ok(CatalogAnswer {
                        data: CatalogData::Page(page),
                        next: None,
                    })),
                ),
            ));
            drop(demand(&mut state));
            let s = current(&state).unwrap();
            assert_eq!(s.at(5000).unwrap().0.target.item, target);
            assert!(!s.at(5000).unwrap().1.unwrap().favorite);
            answer(&mut state, 5000, music);
            let s = current(&state).unwrap();
            assert!(s.at(5000).unwrap().1.unwrap().favorite);
            assert_eq!(s.grid.scroll_y, y);
            drop(update(
                &mut state,
                Message::Click(old_visit, Action::Detail(target)),
            ));
            assert!(current(&state).is_some());
        }
    }
}
