//! Pure, bounded viewport planning and read lifecycle, independent of wire DTOs.
use super::presentation::Member;
use crate::domains::ui::views::virtual_carousel::types::CarouselKey;
use ferrex_core::api::types::catalog_indices::AllLibraryIndexStamp;
use ferrex_core::domain::content_access::ContentAccessSnapshot;
use ferrex_player_api::media_references::same_authority;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque, num::NonZeroUsize, ops::Range, time::Instant,
};
use uuid::Uuid;

pub const MAX_WINDOWS: usize = 8;
pub const MAX_MEMBERS_PER_READ: usize = 50;
pub const MAX_RETAINED_MEMBERS: usize = 256;
pub const MAX_PREPARING_ATTEMPTS: u8 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RowKey {
    pub carousel: CarouselKey,
    /// Captured retained-query identity; wire normalization is validated by the
    /// future transport binding before its result reaches this pure state.
    pub query: String,
}

impl RowKey {
    pub fn accepts(&self, member: &Member) -> bool {
        use ferrex_model::MediaID;
        match &self.carousel {
            CarouselKey::Custom("ContinueWatching") => matches!(
                member.card.media_id,
                MediaID::Movie(_) | MediaID::Series(_)
            ),
            CarouselKey::Custom(
                "RecentlyAddedMovies" | "RecentlyReleasedMovies",
            ) => matches!(member.card.media_id, MediaID::Movie(_)),
            CarouselKey::Custom(
                "RecentlyAddedSeries" | "RecentlyReleasedSeries",
            ) => matches!(member.card.media_id, MediaID::Series(_)),
            CarouselKey::LibraryMovies(id) => {
                matches!(member.card.media_id, MediaID::Movie(_))
                    && member.card.library_id.to_uuid() == *id
            }
            CarouselKey::LibrarySeries(id) => {
                matches!(member.card.media_id, MediaID::Series(_))
                    && member.card.library_id.to_uuid() == *id
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub row: RowKey,
    pub range: Range<usize>,
}

/// Sorted unique presentation holes in one current demanded row. A verified
/// missing summary is present in the shared cache and is not a hole. These
/// transient positions are bounded by active viewport demand, not catalogue size.
#[derive(Debug, Clone)]
pub(crate) struct PresentationGaps {
    pub row: RowKey,
    pub positions: Vec<usize>,
}

/// Count readiness is independent of retained member coverage. In particular,
/// dropping a window must never turn a known empty row back into an unknown row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CountState {
    #[default]
    Unknown,
    Empty,
    Populated(NonZeroUsize),
}

impl CountState {
    pub fn known(total: usize) -> Self {
        NonZeroUsize::new(total).map_or(Self::Empty, Self::Populated)
    }

    pub fn total(self) -> Option<usize> {
        match self {
            Self::Unknown => None,
            Self::Empty => Some(0),
            Self::Populated(total) => Some(total.get()),
        }
    }
}

/// Keep visible coverage separate until flight selection. `retained` includes
/// overscan, but it cannot consume a flight ahead of another row's visible gap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Demand {
    pub retained: Window,
    pub visible: Range<usize>,
}

impl Demand {
    pub fn visible(window: Window) -> Self {
        Self {
            visible: window.range.clone(),
            retained: window,
        }
    }

    pub fn counts(row: RowKey) -> Self {
        Self::visible(Window { row, range: 0..0 })
    }
}

#[derive(Debug, Clone)]
pub struct RowViewport {
    pub row: RowKey,
    pub top: f32,
    pub height: f32,
    pub count: CountState,
    /// Use geometry-derived initial bounds when the widget is unmeasured.
    pub visible: Range<usize>,
    pub overscan_before: usize,
    pub overscan_after: usize,
}

/// Actual intersecting viewport demand, independent of wire/offscreen limits.
/// Each flight still selects at most8 windows and50 transferred members.
pub fn plan(
    rows: impl IntoIterator<Item = RowViewport>,
    vertical: Range<f32>,
) -> Vec<Demand> {
    if !vertical.start.is_finite()
        || !vertical.end.is_finite()
        || vertical.end <= vertical.start
    {
        return vec![];
    }
    let mut visible = Vec::new();
    for row in rows {
        if !row.top.is_finite()
            || !row.height.is_finite()
            || row.height <= 0.0
            || !(row.top + row.height).is_finite()
            || row.top >= vertical.end
            || row.top + row.height <= vertical.start
            || row.row.query.is_empty()
            || row.row.query.len() > 128
            || visible.iter().any(|d: &Demand| d.retained.row == row.row)
        {
            continue;
        }
        let Some(total) = row.count.total() else {
            visible.push(Demand::counts(row.row));
            continue;
        };
        if total == 0 {
            visible.push(Demand::counts(row.row));
            continue;
        }
        let start = row.visible.start.min(total);
        let end = row.visible.end.min(total);
        if end <= start {
            continue;
        }
        visible.push(Demand {
            retained: Window {
                row: row.row,
                range: start.saturating_sub(row.overscan_before)
                    ..end.saturating_add(row.overscan_after).min(total),
            },
            visible: start..end,
        });
    }
    visible
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flight {
    pub request: Uuid,
    pub visit: Uuid,
    pub generation: u64,
    pub windows: Vec<Window>,
    pub expected: Option<AllLibraryIndexStamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Preparing { retry_at: Instant },
    Unsupported,
    PresentationCapacity,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct LoadedWindow {
    pub window: Window,
    pub total: usize,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone)]
pub enum RowResult {
    Ready(LoadedWindow),
    Failed { window: Window, failure: Failure },
}

#[derive(Debug, Clone)]
struct Row {
    key: RowKey,
    count: CountState,
    loaded: Option<LoadedWindow>,
    failure: Option<Failure>,
    preparing_attempts: u8,
    ordering_hash: Option<String>,
}

/// Actual viewport windows plus8 offscreen rows/256 offscreen members. Failures
/// share those record bounds; only the five fixed Empty booleans live outside.
#[derive(Debug, Default)]
pub struct State {
    visit: Uuid,
    generation: u64,
    grant: Option<ContentAccessSnapshot>,
    stamp: Option<AllLibraryIndexStamp>,
    flight: Option<Flight>,
    rows: VecDeque<Row>,
    // Five fixed, revision/visit-fenced negative facts; no identities/queries.
    curated_empty: u8,
    active_demand: Vec<Window>,
    capacity_refusal: Option<[u8; 32]>,
}

impl State {
    #[cfg(test)]
    pub(crate) fn pending_flight(&self) -> Option<&Flight> {
        self.flight.as_ref()
    }

    /// Inspect raw storage, so an obsolete grant cannot hide stale publication.
    #[cfg(test)]
    pub(crate) fn has_no_published_data(&self) -> bool {
        self.stamp.is_none()
            && self.curated_empty == 0
            && self.rows.iter().all(|row| {
                row.count == CountState::Unknown
                    && row.loaded.is_none()
                    && row.failure.is_none()
                    && row.preparing_attempts == 0
                    && row.ordering_hash.is_none()
            })
    }

    pub fn visit(&self) -> Uuid {
        self.visit
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn stamp(&self) -> Option<&AllLibraryIndexStamp> {
        self.stamp.as_ref()
    }
    /// Runtime binding must additionally validate the original API/native
    /// session fence. Grant renewal alone does not invalidate permitted windows.
    pub fn bind(&mut self, visit: Uuid, grant: ContentAccessSnapshot) {
        if self.visit != visit
            || self
                .grant
                .as_ref()
                .is_none_or(|old| !same_authority(old, &grant))
        {
            self.invalidate();
            self.visit = visit;
        }
        self.grant = Some(grant);
    }

    /// Authority/query/watch/catalog drift clears windows and errors together.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.flight = None;
        self.stamp = None;
        self.rows.clear();
        self.rows.shrink_to_fit();
        self.curated_empty = 0;
        self.capacity_refusal = None;
        self.active_demand.clear();
        self.active_demand.shrink_to_fit();
    }

    pub fn revoke(&mut self) {
        self.invalidate();
        self.grant = None;
        self.visit = Uuid::nil();
    }

    /// Details/Play departure drops pending work, while the shell retains the
    /// exact return. Current-authority windows may be reused on exact Back.
    pub fn suspend(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.flight = None;
        self.active_demand.clear();
        self.active_demand.shrink_to_fit();
        self.trim_offscreen();
    }

    pub fn begin(
        &mut self,
        demands: &[Demand],
        now: Instant,
    ) -> Option<Flight> {
        self.begin_with_summary_refresh(demands, &[], now)
    }

    /// Refresh presentation for already retained current-viewport identities
    /// through the same bounded flight. Counts and identities are not cleared.
    pub(crate) fn begin_with_summary_refresh(
        &mut self,
        demands: &[Demand],
        presentation_gaps: &[PresentationGaps],
        now: Instant,
    ) -> Option<Flight> {
        if !self.grant.as_ref()?.is_current_at(chrono::Utc::now()) {
            return None;
        }
        self.retain_demand(demands);
        if self.flight.is_some() || self.capacity_refusal.is_some() {
            return None;
        }
        let mut wanted = Vec::with_capacity(demands.len());
        for demand in demands {
            let window = &demand.retained;
            if window.row.query.is_empty()
                || window.row.query.len() > 128
                || window.range.end < window.range.start
                || demand.visible.end < demand.visible.start
                || demand.visible.start < window.range.start
                || demand.visible.end > window.range.end
                || wanted.iter().any(|d: &Demand| d.retained.row == window.row)
            {
                continue;
            }
            let row = self.rows.iter().find(|r| r.key == window.row);
            if let Some(row) = row {
                match row.failure.as_ref() {
                    Some(Failure::Preparing { retry_at })
                        if *retry_at <= now
                            && row.preparing_attempts
                                < MAX_PREPARING_ATTEMPTS => {}
                    Some(_) => continue,
                    None => {}
                }
            }
            let count = self.count(&window.row);
            if count == CountState::Empty {
                continue;
            }
            let mut demand = demand.clone();
            if window.range.is_empty() {
                if count != CountState::Unknown {
                    continue;
                }
            } else if let Some(total) = count.total() {
                demand.retained.range.end = window.range.end.min(total);
                demand.visible.end = demand.visible.end.min(total);
                if demand.retained.range.end <= demand.retained.range.start {
                    continue;
                }
                demand.visible.start =
                    demand.visible.start.min(demand.visible.end);
            }
            wanted.push(demand);
        }
        let mut selected = Vec::with_capacity(MAX_WINDOWS);
        let mut remaining = MAX_MEMBERS_PER_READ;
        // Counts use a window slot but no member budget. Visit every row even
        // after the member budget is exhausted so unknown counts can progress.
        for demand in &wanted {
            if selected.len() == MAX_WINDOWS {
                break;
            }
            let window = &demand.retained;
            if window.range.is_empty() {
                selected.push(window.clone());
                continue;
            }
            if remaining == 0 {
                continue;
            }
            if let Some(mut range) = missing(
                demand.visible.clone(),
                self.loaded(&window.row),
                gaps_for(&window.row, presentation_gaps),
            ) {
                range.end =
                    range.end.min(range.start.saturating_add(remaining));
                remaining -= range.len();
                selected.push(Window {
                    row: window.row.clone(),
                    range,
                });
            }
        }
        // Only spend the remainder on overscan after all eligible visible
        // ranges are covered by this flight and the retained cache together.
        let visible_covered = wanted.iter().all(|demand| {
            covered(
                &demand.visible,
                self.loaded(&demand.retained.row),
                gaps_for(&demand.retained.row, presentation_gaps),
                selected
                    .iter()
                    .find(|w| w.row == demand.retained.row)
                    .map(|w| &w.range),
            )
        });
        if visible_covered {
            for demand in &wanted {
                if remaining == 0 {
                    break;
                }
                let window = &demand.retained;
                if window.range.is_empty() {
                    continue;
                }
                let Some(mut range) = missing(
                    window.range.clone(),
                    self.loaded(&window.row),
                    gaps_for(&window.row, presentation_gaps),
                ) else {
                    continue;
                };
                if let Some(selected) =
                    selected.iter_mut().find(|w| w.row == window.row)
                {
                    // A single contiguous row window may include cached slots;
                    // all transferred slots still count toward the wire bound.
                    if let Some(before) = missing(
                        window.range.start..selected.range.start,
                        self.loaded(&window.row),
                        gaps_for(&window.row, presentation_gaps),
                    ) {
                        let bridge =
                            selected.range.start.saturating_sub(before.end);
                        if remaining > bridge {
                            let extend = (selected.range.start - before.start)
                                .min(remaining);
                            selected.range.start -= extend;
                            remaining -= extend;
                        }
                    }
                    if let Some(after) = missing(
                        selected.range.end..window.range.end,
                        self.loaded(&window.row),
                        gaps_for(&window.row, presentation_gaps),
                    ) {
                        let bridge =
                            after.start.saturating_sub(selected.range.end);
                        if remaining > bridge {
                            let extend =
                                (after.end - selected.range.end).min(remaining);
                            selected.range.end += extend;
                            remaining -= extend;
                        }
                    }
                } else {
                    if selected.len() == MAX_WINDOWS {
                        continue;
                    }
                    range.end =
                        range.end.min(range.start.saturating_add(remaining));
                    remaining -= range.len();
                    selected.push(Window {
                        row: window.row.clone(),
                        range,
                    });
                }
            }
        }
        if selected.is_empty() {
            return None;
        }
        for window in &selected {
            self.touch(&window.row);
        }
        let flight = Flight {
            request: Uuid::new_v4(),
            visit: self.visit,
            generation: self.generation,
            windows: selected,
            expected: self.stamp.clone(),
        };
        self.flight = Some(flight.clone());
        Some(flight)
    }

    pub(crate) fn current(&self, flight: &Flight) -> bool {
        self.flight.as_ref() == Some(flight)
            && flight.visit == self.visit
            && flight.generation == self.generation
            && self
                .grant
                .as_ref()
                .is_some_and(|g| g.is_current_at(chrono::Utc::now()))
    }

    /// Admission is all-or-nothing for one wire response. A decoder/session
    /// failure must call `fail`; malformed windows never become ready.
    pub fn admit(
        &mut self,
        flight: &Flight,
        stamp: AllLibraryIndexStamp,
        results: Vec<RowResult>,
    ) -> bool {
        if !self.current(flight)
            || flight.expected.as_ref().is_some_and(|s| s != &stamp)
        {
            return false;
        }
        let grant = self.grant.as_ref().unwrap();
        if stamp.account_id != grant.account_id
            || stamp.server_id != grant.server_id
            || stamp.policy_revision != grant.policy_revision
            || stamp.corpus_revision != grant.corpus_revision
            || results.len() != flight.windows.len()
        {
            return false;
        }
        for (expected, result) in flight.windows.iter().zip(&results) {
            let row = match result {
                RowResult::Ready(row) => row,
                RowResult::Failed { window, .. } if window == expected => {
                    continue;
                }
                _ => return false,
            };
            let end =
                expected.range.end.min(row.total).max(expected.range.start);
            if row.window.row != expected.row
                || row.window.range != (expected.range.start..end)
                || row.members.len() != row.window.range.len()
                || row.members.iter().any(|m| {
                    !expected.row.accepts(m)
                        || !m.is_permitted(&grant.permitted_library_ids)
                })
                || row.members.iter().enumerate().any(|(i, member)| {
                    row.members[..i].iter().any(|other| {
                        other.card.media_id == member.card.media_id
                    })
                })
            {
                return false;
            }
            if self
                .count(&expected.row)
                .total()
                .is_some_and(|total| total != row.total)
            {
                return false;
            }
            if let Some(old) = self.loaded(&expected.row) {
                let overlap = old.window.range.start.max(row.window.range.start)
                    ..old.window.range.end.min(row.window.range.end);
                if overlap.into_iter().any(|position| {
                    old.members[position - old.window.range.start]
                        != row.members[position - row.window.range.start]
                }) {
                    return false;
                }
            }
        }
        self.flight = None;
        self.stamp = Some(stamp);
        for result in results {
            match result {
                RowResult::Ready(mut loaded) => {
                    if loaded.total == 0
                        && let Some(bit) = curated_empty_bit(&loaded.window.row)
                    {
                        self.curated_empty |= bit;
                        self.rows.retain(|row| row.key != loaded.window.row);
                        continue;
                    }
                    let desired = self
                        .active_demand
                        .iter()
                        .find(|w| w.row == loaded.window.row)
                        .map(|w| w.range.clone());
                    if let Some(range) = &desired {
                        clip_loaded(&mut loaded, range);
                    }
                    let member_limit = desired
                        .as_ref()
                        .map_or(MAX_RETAINED_MEMBERS, |range| range.len());
                    let row = self.touch(&loaded.window.row);
                    row.count = CountState::known(loaded.total);
                    if !loaded.window.range.is_empty() {
                        row.loaded = Some(merge(
                            row.loaded.take(),
                            loaded,
                            member_limit,
                        ));
                    } else if row.count == CountState::Empty {
                        row.loaded = None;
                    }
                    row.failure = None;
                    row.preparing_attempts = 0;
                }
                RowResult::Failed { window, failure } => {
                    self.record_failure(&window.row, failure);
                }
            }
        }
        self.trim_offscreen();
        true
    }

    /// One failed batch may identify only the failed rows; other rows are free
    /// to load in the next request. Their retry state cannot become a global loop.
    pub fn fail(
        &mut self,
        flight: &Flight,
        rows: &[RowKey],
        failure: Failure,
    ) -> bool {
        if !self.current(flight)
            || rows.is_empty()
            || rows.len() > MAX_WINDOWS
            || rows
                .iter()
                .enumerate()
                .any(|(i, key)| rows[..i].contains(key))
            || rows
                .iter()
                .any(|key| !flight.windows.iter().any(|w| &w.row == key))
        {
            return false;
        }
        self.flight = None;
        for key in rows {
            self.record_failure(key, failure.clone());
        }
        self.trim_offscreen();
        true
    }

    /// A shared active payload refusal stops the entire stationary working
    /// set. Existing identities/counts remain valid; nothing from the response
    /// is admitted. A changed retained demand clears only this failure class.
    pub(crate) fn refuse_presentation(&mut self, flight: &Flight) -> bool {
        if !self.current(flight) {
            return false;
        }
        self.flight = None;
        let keys = self
            .active_demand
            .iter()
            .map(|w| w.row.clone())
            .collect::<Vec<_>>();
        self.capacity_refusal = Some(demand_fingerprint(&self.active_demand));
        for key in keys {
            if !matches!(
                self.failure(&key),
                Some(Failure::Unsupported | Failure::Failed(_))
            ) {
                self.record_failure(&key, Failure::PresentationCapacity);
            }
        }
        self.trim_offscreen();
        true
    }

    pub fn retry(&mut self, row: &RowKey) {
        if self.capacity_refusal.take().is_some() {
            for retained in &mut self.rows {
                if retained.failure == Some(Failure::PresentationCapacity) {
                    retained.failure = None;
                }
            }
        }
        if let Some(row) = self.rows.iter_mut().find(|r| &r.key == row) {
            row.failure = None;
            row.preparing_attempts = 0;
        }
    }

    pub fn loaded(&self, row: &RowKey) -> Option<&LoadedWindow> {
        if !self.grant.as_ref()?.is_current_at(chrono::Utc::now()) {
            return None;
        }
        self.rows.iter().find(|r| &r.key == row)?.loaded.as_ref()
    }

    pub fn count(&self, row: &RowKey) -> CountState {
        if !self
            .grant
            .as_ref()
            .is_some_and(|g| g.is_current_at(chrono::Utc::now()))
        {
            return CountState::Unknown;
        }
        if curated_empty_bit(row)
            .is_some_and(|bit| self.curated_empty & bit != 0)
        {
            return CountState::Empty;
        }
        self.rows
            .iter()
            .find(|r| &r.key == row)
            .map_or(CountState::Unknown, |r| r.count)
    }

    pub fn failure(&self, row: &RowKey) -> Option<&Failure> {
        self.rows.iter().find(|r| &r.key == row)?.failure.as_ref()
    }

    /// Preparing retries itself until its finite budget is exhausted. Other
    /// failures require an explicit user retry immediately.
    pub fn retry_required(&self, row: &RowKey) -> bool {
        self.rows.iter().find(|r| &r.key == row).is_some_and(|r| {
            match r.failure.as_ref() {
                Some(Failure::Preparing { .. }) => {
                    r.preparing_attempts >= MAX_PREPARING_ATTEMPTS
                }
                Some(_) => true,
                None => false,
            }
        })
    }

    pub(crate) fn ordering_hash(&self, key: &RowKey) -> Option<&str> {
        self.rows
            .iter()
            .find(|r| &r.key == key)?
            .ordering_hash
            .as_deref()
    }
    /// Called only after full response admission; hash bindings share the same
    /// active/offscreen records and eviction lifecycle as counts, members and failures.
    pub(crate) fn bind_ordering_hash(&mut self, key: &RowKey, hash: String) {
        if let Some(row) = self.rows.iter_mut().find(|r| &r.key == key) {
            row.ordering_hash = Some(hash);
        }
    }

    /// Fixed Empty facts do not displace dynamic row/query records.
    pub(crate) fn hidden_empty_rows(&self) -> usize {
        self.curated_empty.count_ones() as usize
    }

    pub fn retained_rows(&self) -> usize {
        self.rows.len()
    }
    pub fn retained_members(&self) -> usize {
        self.rows
            .iter()
            .filter_map(|r| r.loaded.as_ref())
            .map(|w| w.members.len())
            .sum()
    }

    fn record_failure(&mut self, key: &RowKey, failure: Failure) {
        let row = self.touch(key);
        if matches!(failure, Failure::Preparing { .. }) {
            row.preparing_attempts = row.preparing_attempts.saturating_add(1);
        }
        row.failure = Some(match failure {
            Failure::Failed(message) => {
                Failure::Failed(message.chars().take(512).collect())
            }
            other => other,
        });
    }

    pub(crate) fn retain_demand(&mut self, demands: &[Demand]) {
        let next: Vec<_> = demands
            .iter()
            .filter(|d| {
                !d.retained.row.query.is_empty()
                    && d.retained.row.query.len() <= 128
                    && d.retained.range.end >= d.retained.range.start
                    && d.visible.end >= d.visible.start
                    && d.visible.start >= d.retained.range.start
                    && d.visible.end <= d.retained.range.end
            })
            .map(|d| d.retained.clone())
            .collect();
        if self
            .capacity_refusal
            .is_some_and(|old| old != demand_fingerprint(&next))
        {
            self.capacity_refusal = None;
            for row in &mut self.rows {
                if row.failure == Some(Failure::PresentationCapacity) {
                    row.failure = None;
                }
            }
        }
        self.active_demand = next;
        for row in &mut self.rows {
            if let Some(wanted) =
                self.active_demand.iter().find(|w| w.row == row.key)
                && let Some(loaded) = &mut row.loaded
            {
                clip_loaded(loaded, &wanted.range);
                if loaded.members.is_empty() {
                    row.loaded = None;
                }
            }
        }
        self.trim_offscreen();
    }
    fn trim_offscreen(&mut self) {
        loop {
            let offscreen = |row: &Row| {
                !self.active_demand.iter().any(|w| w.row == row.key)
            };
            let row_count =
                self.rows.iter().filter(|row| offscreen(row)).count();
            let members: usize = self
                .rows
                .iter()
                .filter(|row| offscreen(row))
                .filter_map(|row| row.loaded.as_ref())
                .map(|w| w.members.len())
                .sum();
            if row_count <= MAX_WINDOWS && members <= MAX_RETAINED_MEMBERS {
                break;
            }
            let index = self
                .rows
                .iter()
                .position(|row| {
                    offscreen(row)
                        && (row_count > MAX_WINDOWS || row.loaded.is_some())
                })
                .unwrap();
            self.rows.remove(index);
        }
        if self.rows.capacity() > 2 * (self.active_demand.len() + MAX_WINDOWS) {
            self.rows.shrink_to_fit();
        }
    }
    pub(crate) fn active_capacity(&self) -> (usize, usize) {
        (
            self.active_demand.len(),
            self.active_demand.iter().map(|w| w.range.len()).sum(),
        )
    }

    fn touch(&mut self, key: &RowKey) -> &mut Row {
        let row = self
            .rows
            .iter()
            .position(|r| &r.key == key)
            .and_then(|index| self.rows.remove(index))
            .unwrap_or_else(|| Row {
                key: key.clone(),
                count: CountState::Unknown,
                loaded: None,
                failure: None,
                preparing_attempts: 0,
                ordering_hash: None,
            });
        self.rows.push_back(row);
        self.rows.back_mut().unwrap()
    }
}

#[cfg(test)]
pub(super) fn capacity_structure_bytes() -> (usize, usize, usize, usize) {
    (
        std::mem::size_of::<State>(),
        std::mem::size_of::<Row>(),
        std::mem::size_of::<Window>(),
        std::mem::size_of::<Member>(),
    )
}

// Keep a refusal across suspension without retaining a second identity/query
// set. This in-memory fingerprint covers bounded row keys and retained ranges.
fn demand_fingerprint(windows: &[Window]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for window in windows {
        let carousel = format!("{:?}", window.row.carousel);
        hash.update(carousel.len().to_le_bytes());
        hash.update(carousel.as_bytes());
        hash.update(window.row.query.len().to_le_bytes());
        hash.update(window.row.query.as_bytes());
        hash.update(window.range.start.to_le_bytes());
        hash.update(window.range.end.to_le_bytes());
    }
    hash.finalize().into()
}

fn curated_empty_bit(row: &RowKey) -> Option<u8> {
    if row.query != "home-v1" {
        return None;
    }
    Some(
        1 << match row.carousel {
            CarouselKey::Custom("ContinueWatching") => 0,
            CarouselKey::Custom("RecentlyAddedMovies") => 1,
            CarouselKey::Custom("RecentlyAddedSeries") => 2,
            CarouselKey::Custom("RecentlyReleasedMovies") => 3,
            CarouselKey::Custom("RecentlyReleasedSeries") => 4,
            _ => return None,
        },
    )
}

fn gaps_for<'a>(
    row: &RowKey,
    gaps: &'a [PresentationGaps],
) -> Option<&'a PresentationGaps> {
    gaps.iter().find(|gaps| &gaps.row == row)
}

fn missing_at(
    position: usize,
    loaded: Option<&LoadedWindow>,
    gaps: Option<&PresentationGaps>,
) -> bool {
    loaded.is_none_or(|loaded| !loaded.window.range.contains(&position))
        || gaps
            .is_some_and(|gaps| gaps.positions.binary_search(&position).is_ok())
}

fn missing(
    wanted: Range<usize>,
    loaded: Option<&LoadedWindow>,
    gaps: Option<&PresentationGaps>,
) -> Option<Range<usize>> {
    let mut holes =
        wanted.filter(|position| missing_at(*position, loaded, gaps));
    let start = holes.next()?;
    let end = holes.next_back().unwrap_or(start) + 1;
    // One contiguous window per row may bridge present interior positions, but
    // starts/ends at actual holes. Present prefixes remain covered next flight.
    Some(start..end)
}

fn covered(
    wanted: &Range<usize>,
    cached: Option<&LoadedWindow>,
    gaps: Option<&PresentationGaps>,
    selected: Option<&Range<usize>>,
) -> bool {
    wanted.clone().all(|position| {
        !missing_at(position, cached, gaps)
            || selected.is_some_and(|range| range.contains(&position))
    })
}

fn clip_loaded(loaded: &mut LoadedWindow, wanted: &Range<usize>) {
    let start = loaded.window.range.start.max(wanted.start);
    let end = loaded.window.range.end.min(wanted.end).max(start);
    if loaded.window.range == (start..end) {
        return;
    }
    let offset = start
        .saturating_sub(loaded.window.range.start)
        .min(loaded.members.len());
    drop(loaded.members.drain(..offset));
    loaded.members.truncate(end - start);
    loaded.members.shrink_to_fit();
    loaded.window.range = start..end;
}

fn merge(
    old: Option<LoadedWindow>,
    new: LoadedWindow,
    member_limit: usize,
) -> LoadedWindow {
    let Some(old) = old else {
        return new;
    };
    let start = old.window.range.start.min(new.window.range.start);
    let end = old.window.range.end.max(new.window.range.end);
    if old.window.range.end < new.window.range.start
        || new.window.range.end < old.window.range.start
        || end - start > member_limit
    {
        return new;
    }
    let members = (start..end)
        .map(|position| {
            if new.window.range.contains(&position) {
                new.members[position - new.window.range.start].clone()
            } else {
                old.members[position - old.window.range.start].clone()
            }
        })
        .collect();
    LoadedWindow {
        window: Window {
            row: new.window.row,
            range: start..end,
        },
        total: new.total,
        members,
    }
}
