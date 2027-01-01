//! Editable, duplicate-preserving running order. A row carries no lease or
//! authority. Every transition must open the target through a current session.

use super::{CatalogTarget, CatalogTitle};

/// Scope of the automatic end-of-track transition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CatalogRepeat {
    /// Stop at the end.
    #[default]
    Off,
    /// Return to the start after the final row.
    All,
    /// Replay this occurrence. An explicit Next still moves on.
    One,
}

/// Stable only within one active queue, including across a shuffle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSlot {
    /// Distinguishes repeated uses of the same target.
    pub number: u64,
    /// A hint for display. Recheck the actual target before playing.
    pub title: CatalogTitle,
}

/// Transient reader preferences for an explicit same-clock switch.
/// Resolve by language on the new sheet since its position can differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogLyricSelection {
    /// Selected language, or the primary sheet.
    pub language: Option<String>,
    /// Local timing adjustment in milliseconds.
    pub adjustment_ms: i32,
    /// Whether the sheet was visible before the switch.
    pub visible: bool,
}

/// All rendering information for one bounded row window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogWindow {
    /// First represented occurrence in the audible order, zero-based.
    pub start: u32,
    /// Rows in audible order.
    pub rows: Vec<CatalogSlot>,
    /// Total rows, including those outside this window.
    pub total: u32,
    /// Absolute zero-based cursor.
    pub index: u32,
    /// Active occurrence.
    pub current: Option<u64>,
    /// Whether the order differs by a requested shuffle.
    pub shuffled: bool,
    /// The last queue edit can be reversed without changing the active item.
    pub can_undo: bool,
    /// Local timer preset. Zero means finish this occurrence, None cancels.
    pub sleep_minutes: Option<u32>,
    /// The viewer opted this local queue into automatic theme skips.
    pub skip_themes: bool,
    /// Only for the current occurrence after an explicit switch.
    pub reading: Option<CatalogLyricSelection>,
    /// End-of-track behavior.
    pub repeat: CatalogRepeat,
}

// Retain at most one removed title. Appending a whole album needs just
// two serials. None of this local editing history travels with a Move.
#[derive(Clone)]
enum Inverse {
    Added {
        after: u64,
    },
    Removed {
        row: Box<CatalogSlot>,
        at: usize,
        original: Option<usize>,
    },
    Moved {
        number: u64,
        from: usize,
    },
}

#[derive(Clone, Copy)]
enum Sleep {
    End,
    Pause {
        minutes: u32,
        at: std::time::Instant,
    },
}

/// All changes apply to occurrences. Replacing the verified login discards
/// the queue. Queue actions never change a saved playlist.
#[derive(Clone, Default)]
pub struct CatalogLineup {
    pub(super) publication: Option<super::PersonalPlaylist>,
    pub(super) source:
        Option<ferrex_api_types::api::types::catalog::OrderSource>,
    members: Vec<uuid::Uuid>,
    pub(super) rows: Vec<CatalogSlot>,
    pub(super) index: usize,
    pub(super) serial: u64,
    pub(super) original: Option<Vec<u64>>,
    pub(super) repeat: CatalogRepeat,
    pub(super) resume: super::queues::Restart,
    return_to: Option<(u64, CatalogTarget, u64)>,
    inverse: Option<Inverse>,
    sleep: Option<Sleep>,
    skip_themes: bool,
    reading: Option<CatalogLyricSelection>,
    browsing: Option<usize>,
}

impl CatalogLineup {
    /// Upper bound for one in-memory queue. Load larger shelves in windows.
    pub const LIMIT: usize = 32_768;

    /// Occurrence numbers in pre-shuffle order, for restoring an exact queue.
    pub fn initial_order(&self) -> Vec<u64> {
        self.original.clone().unwrap_or_default()
    }

    /// Attach the exact source occurrence for every row of a validated
    /// playlist. A queue number never changes when that occurrence moves.
    /// A later insertion always receives a new number outside this range.
    pub fn bind_playlist_members(&mut self, members: Vec<uuid::Uuid>) -> bool {
        if self.source.and_then(|source| source.collection).is_none()
            || !self.members.is_empty()
            || members.is_empty()
            || !self.follows_source(members.len() as u64)
        {
            return false;
        }
        let mut seen = std::collections::HashSet::with_capacity(members.len());
        if members.iter().any(|id| id.is_nil() || !seen.insert(*id)) {
            return false;
        }
        self.members = members;
        true
    }

    /// Saved occurrence if this number came from the source playlist.
    pub fn playlist_member(&self, number: u64) -> Option<uuid::Uuid> {
        let index = usize::try_from(number.checked_sub(1)?).ok()?;
        self.members.get(index).copied()
    }

    /// The currently selected occurrence, even for two copies in succession.
    pub fn current(&self) -> Option<&CatalogSlot> {
        self.rows.get(self.index)
    }

    /// The window is bounded independently of the source.
    pub fn window(&self, start: u32, limit: u32) -> CatalogWindow {
        CatalogWindow {
            start: start.min(self.rows.len() as u32),
            rows: self
                .rows
                .iter()
                .skip(start as usize)
                .take(limit.min(100) as usize)
                .cloned()
                .collect(),
            index: self.index as u32,
            current: self.current().map(|v| v.number),
            total: self.rows.len() as u32,
            repeat: self.repeat,
            shuffled: self.original.is_some(),
            can_undo: self.can_undo(),
            skip_themes: self.skip_themes,
            reading: self.reading.clone(),
            sleep_minutes: self.sleep.map(|timer| match timer {
                Sleep::End => 0,
                Sleep::Pause { minutes, .. } => minutes,
            }),
        }
    }

    /// Queue browsing is local UI state. It must neither move playback nor
    /// invalidate an already authorized next track.
    pub fn queue_page(&self) -> Option<CatalogWindow> {
        const PAGE: usize = 40;
        let last = self.rows.len().checked_sub(1)?;
        let focus = self.browsing.unwrap_or(self.index).min(last);
        Some(self.window((focus / PAGE * PAGE) as u32, PAGE as u32))
    }

    /// Focus a queue page by absolute offset. None follows Now Playing.
    pub fn browse_queue(&mut self, offset: Option<u32>) {
        self.browsing = offset.map(|n| n as usize);
    }

    /// Add an ordered page. Reject the whole edit on a bad target, a
    /// collection node, or a cross-library attempt. Keep unavailable rows.
    pub fn insert(&mut self, titles: Vec<CatalogTitle>, next: bool) -> bool {
        let Some(first) = titles.first() else {
            return false;
        };
        let library = self
            .current()
            .map_or(&first.target.library, |v| &v.title.target.library);
        if titles.len() > Self::LIMIT - self.rows.len()
            || titles.iter().any(|t| {
                &t.target.library != library
                    || t.target.reference().is_err()
                    || !matches!(
                        t.kind.as_str(),
                        "music.recording" | "film.movie" | "tv.episode"
                    )
            })
        {
            return false;
        }
        let at = if next {
            (self.index + 1).min(self.rows.len())
        } else {
            self.rows.len()
        };
        let mut slots = Vec::with_capacity(titles.len());
        for title in titles {
            self.serial += 1;
            slots.push(CatalogSlot {
                number: self.serial,
                title,
            });
        }
        let current = self.current().map(|v| v.number);
        if let Some(original) = self.original.as_mut() {
            let pos = if next {
                original
                    .iter()
                    .position(|n| Some(*n) == current)
                    .map_or(original.len(), |n| n + 1)
            } else {
                original.len()
            };
            original.splice(pos..pos, slots.iter().map(|v| v.number));
        }
        self.inverse = None;
        self.rows.splice(at..at, slots);
        self.resume.changed();
        true
    }

    /// A continuation may arrive after the user shuffles, but never append
    /// results from an old cursor to a manually edited order.
    pub fn follows_source(&self, count: u64) -> bool {
        if self.rows.len() as u64 != count
            || self.serial != count
            || self.inverse.is_some()
        {
            return false;
        }
        match &self.original {
            Some(order) => order.iter().copied().eq(1..=count),
            None => self.rows.iter().map(|row| row.number).eq(1..=count),
        }
    }

    /// Extend a paged queue. Keep the current item and its next authorized
    /// transition stable while mixing new arrivals into the unplayed tail.
    pub fn append_page(
        &mut self,
        titles: Vec<CatalogTitle>,
        seed: u64,
    ) -> bool {
        let start = self
            .destination(false, true)
            .filter(|i| *i > self.index)
            .unwrap_or(self.index)
            + 1;
        if !self.insert(titles, false) {
            return false;
        }
        if self.original.is_some() {
            self.mix_from(start, seed);
        }
        true
    }

    /// A viewer addition is a single undoable edit, including a whole album.
    /// Loading pages of the initial queue uses insert instead.
    pub fn enqueue(&mut self, titles: Vec<CatalogTitle>, next: bool) -> bool {
        let after = self.serial;
        if !self.insert(titles, next) {
            return false;
        }
        if after > 0 {
            self.inverse = Some(Inverse::Added { after });
        }
        true
    }

    /// Enqueue every occurrence in order, preserving duplicates and assigning
    /// fresh identities. A failed edit cannot leave half an album in the queue.
    pub fn extend_from(&mut self, source: &Self, next: bool) -> bool {
        self.enqueue(
            source.rows.iter().map(|s| s.title.clone()).collect(),
            next,
        )
    }

    /// Leave the album cursor in place while watching a related cut.
    /// A verified common clock can follow either way. A different edit
    /// starts at zero and returns to the exact paused queue occurrence.
    pub fn switch_time(
        &mut self,
        from: &CatalogTarget,
        to: &super::CatalogRelated,
        clock: u64,
    ) -> u64 {
        let Some(current) = self.current() else {
            return if to.same_timeline { clock } else { 0 };
        };
        if self.return_to.as_ref().is_some_and(|(n, target, _)| {
            current.number == *n
                && target.library == from.library
                && target.item == to.item
        }) {
            return self.return_to.take().map_or(0, |(_, _, ms)| ms);
        }
        if to.same_timeline {
            return clock;
        }
        if &current.title.target == from {
            self.return_to = Some((current.number, from.clone(), clock));
        }
        0
    }

    /// Select a specific cut from the running player. Preserve the occurrence
    /// number and any other copy of this title, including in a shuffled order.
    /// A different edit is a side trip and keeps the original occurrence.
    pub fn switch_cut(
        &mut self,
        plan: &super::OpenedCatalogItem,
        from: &CatalogTarget,
        to: &super::CatalogRelated,
        clock: u64,
        reading: Option<CatalogLyricSelection>,
    ) -> u64 {
        let ms = self.switch_time(from, to, clock);
        self.reading = None;
        if !to.same_timeline
            || self.current().is_none_or(|slot| &slot.title.target != from)
            || from.reference().ok() != Some(plan.plan.manifest.target)
            || from.item == to.item
        {
            return ms;
        }
        self.reading = reading.filter(|v| {
            v.adjustment_ms.unsigned_abs() <= 30_000
                && v.language.as_ref().is_none_or(|s| s.len() <= 64)
        });
        let row = &mut self.rows[self.index].title;
        row.target.item.clone_from(&to.item);
        row.title.clone_from(&to.title);
        row.cover_path = None;
        row.byline = None;
        self.resume.changed();
        if plan.plan.manifest.kind == super::ItemKind::Recording
            && let Some(lease) =
                plan.plan.lease.as_ref().filter(|l| l.linked_listening)
        {
            self.resume.switch(lease.id, ms);
        }
        ms
    }

    /// Local to the running order. Never follows a Move or a saved list.
    pub fn set_skip_themes(&mut self, enabled: bool) {
        self.skip_themes = enabled;
    }

    /// This is a request, never authorization to steer a shared player.
    pub fn skip_themes(&self) -> bool {
        self.skip_themes
    }

    /// Arm this output only. Do not persist or transfer a bedtime choice.
    /// Stop after this item uses the normal end and completion reporting.
    pub fn set_sleep(&mut self, minutes: Option<u32>) -> bool {
        self.arm(minutes, std::time::Instant::now())
    }

    fn arm(&mut self, minutes: Option<u32>, now: std::time::Instant) -> bool {
        if minutes.is_some() && self.current().is_none() {
            return false;
        }
        self.sleep = match minutes {
            None => None,
            Some(0) => Some(Sleep::End),
            Some(minutes @ (15 | 30 | 60)) => Some(Sleep::Pause {
                minutes,
                at: now
                    + std::time::Duration::from_secs(u64::from(minutes) * 60),
            }),
            _ => return false,
        };
        true
    }

    /// Called by the playback owner, even when the controls are closed.
    /// Exactly one tick pauses a timed queue. Resume remains manual.
    pub fn take_sleep_pause(&mut self) -> bool {
        self.due(std::time::Instant::now())
    }

    fn due(&mut self, now: std::time::Instant) -> bool {
        if matches!(self.sleep, Some(Sleep::Pause { at, .. }) if now >= at) {
            self.sleep = None;
            return true;
        }
        false
    }

    fn clear_end(&mut self) {
        if matches!(self.sleep, Some(Sleep::End)) {
            self.sleep = None;
        }
    }

    /// A choice is always a particular repeat, never a title search.
    pub fn choose(&mut self, number: u64) -> Option<CatalogTarget> {
        self.index = self
            .rows
            .iter()
            .position(|r| r.number == number && r.title.available)?;
        self.clear_end();
        self.browsing = None;
        self.return_to = None;
        self.reading = None;
        Some(self.rows[self.index].title.target.clone())
    }

    /// Look ahead without changing the current occurrence or writing history.
    /// The returned number is the exact queue occurrence, including repeats.
    pub fn upcoming(&self) -> Option<CatalogSlot> {
        self.destination(false, true)
            .map(|index| self.rows[index].clone())
    }

    /// A queued decoder may only commit the exact expected transition. A
    /// changed order, user skip or removal invalidates any outstanding prefetch.
    pub fn commit_upcoming(&mut self, current: u64, next: u64) -> bool {
        if self.current().is_none_or(|v| v.number != current) {
            return false;
        }
        let Some(index) = self.destination(false, true) else {
            return false;
        };
        if self.rows[index].number != next {
            return false;
        }
        self.index = index;
        self.return_to = None;
        self.reading = None;
        true
    }

    /// Advance on acknowledged EOF or an explicit transport action. Never
    /// wrap unless Repeat All is set. Skip unavailable rows at most once.
    pub fn advance(
        &mut self,
        previous: bool,
        automatic: bool,
    ) -> Option<CatalogTarget> {
        self.index = self.destination(previous, automatic)?;
        if !automatic {
            self.browsing = None;
        }
        self.clear_end();
        self.return_to = None;
        self.reading = None;
        Some(self.rows[self.index].title.target.clone())
    }

    fn destination(&self, previous: bool, automatic: bool) -> Option<usize> {
        if automatic && matches!(self.sleep, Some(Sleep::End)) {
            return None;
        }
        if automatic && self.repeat == CatalogRepeat::One {
            return self
                .current()
                .filter(|v| v.title.available)
                .map(|_| self.index);
        }
        let len = self.rows.len();
        for delta in 1..=len {
            let i = if previous {
                if delta > self.index && self.repeat != CatalogRepeat::All {
                    return None;
                }
                (self.index + len - delta) % len
            } else {
                if self.index + delta >= len
                    && self.repeat != CatalogRepeat::All
                {
                    return None;
                }
                (self.index + delta) % len
            };
            let candidate = &self.rows[i].title;
            if automatic && !previous && self.original.is_none() {
                let from = &self.rows[self.index].title;
                if (candidate.kind == "tv.episode"
                    && candidate.gap_from.as_ref() == Some(&from.target.item))
                    || (!candidate.available
                        && matches!(
                            candidate.kind.as_str(),
                            "tv.episode" | "film.movie"
                        ))
                {
                    return None;
                }
            }
            if candidate.available {
                return Some(i);
            }
        }
        None
    }

    /// Delete a queued occurrence without invalidating the decoder owner.
    pub fn remove(&mut self, number: u64) -> bool {
        let Some(i) = self.rows.iter().position(|v| v.number == number) else {
            return false;
        };
        if i == self.index {
            return false;
        }
        let row = self.rows.remove(i);
        self.inverse = Some(Inverse::Removed {
            row: Box::new(row),
            at: i,
            original: self
                .original
                .as_ref()
                .and_then(|order| order.iter().position(|n| *n == number)),
        });
        self.resume.changed();
        if i < self.index {
            self.index -= 1;
        }
        if let Some(original) = &mut self.original {
            original.retain(|n| *n != number);
        }
        true
    }

    /// Move one occurrence directly in front of another. An edit in shuffle
    /// mode applies to that temporary order only.
    pub fn move_before(&mut self, number: u64, target: u64) -> bool {
        let Some(from) = self.rows.iter().position(|v| v.number == number)
        else {
            return false;
        };
        let Some(to) = self.rows.iter().position(|v| v.number == target) else {
            return false;
        };
        self.relocate(number, from, to)
    }

    /// Move this occurrence, including a previously played one. It keeps
    /// its identity and any duplicate elsewhere in the queue stays put.
    pub fn play_next(&mut self, number: u64) -> bool {
        let Some(from) = self.rows.iter().position(|s| s.number == number)
        else {
            return false;
        };
        if from == self.index || !self.rows[from].title.available {
            return false;
        }
        self.relocate(number, from, self.index + 1)
    }

    fn relocate(&mut self, number: u64, from: usize, to: usize) -> bool {
        if from == to || from + 1 == to {
            return false;
        }
        self.inverse = Some(Inverse::Moved { number, from });
        let current = self.rows[self.index].number;
        let moved = self.rows.remove(from);
        self.resume.changed();
        self.rows.insert(to - usize::from(from < to), moved);
        self.index = self
            .rows
            .iter()
            .position(|r| r.number == current)
            .unwrap_or_default();
        true
    }

    fn can_undo(&self) -> bool {
        match (&self.inverse, self.current()) {
            (Some(Inverse::Added { after }), Some(current)) => {
                current.number <= *after
            }
            (Some(_), Some(_)) => true,
            _ => false,
        }
    }

    /// Reverse exactly one successful edit. Never remove or restart the
    /// decoder's current occurrence, even if the item appears several times.
    pub fn undo(&mut self) -> bool {
        if !self.can_undo() {
            return false;
        }
        let current = self.rows[self.index].number;
        match self.inverse.take() {
            Some(Inverse::Added { after }) => {
                self.rows.retain(|slot| slot.number <= after);
                if let Some(original) = &mut self.original {
                    original.retain(|n| *n <= after);
                }
            }
            Some(Inverse::Removed { row, at, original }) => {
                if let (Some(order), Some(i)) = (&mut self.original, original) {
                    order.insert(i, row.number);
                }
                self.rows.insert(at, *row);
            }
            Some(Inverse::Moved { number, from }) => {
                let Some(at) =
                    self.rows.iter().position(|s| s.number == number)
                else {
                    return false;
                };
                let row = self.rows.remove(at);
                self.rows.insert(from, row);
            }
            None => return false,
        }
        self.index = self
            .rows
            .iter()
            .position(|r| r.number == current)
            .unwrap_or_default();
        self.resume.changed();
        true
    }

    /// Toggle the unplayed tail between a deterministic shuffle and the
    /// original sequence. Preserve the current occurrence and edited rows.
    pub fn shuffle(&mut self, seed: u64) {
        self.inverse = None;
        self.browsing = None;
        self.resume.changed();
        if let Some(original) = self.original.take() {
            let current = self.current().map(|v| v.number);
            let order: std::collections::HashMap<_, _> = original
                .into_iter()
                .enumerate()
                .map(|(i, n)| (n, i))
                .collect();
            self.rows.sort_by_key(|v| order.get(&v.number).copied());
            self.index = self
                .rows
                .iter()
                .position(|r| Some(r.number) == current)
                .unwrap_or_default();
        } else if self.rows.len() > 1 {
            self.original = Some(self.rows.iter().map(|s| s.number).collect());
            self.mix_from(self.index + 1, seed);
        }
    }

    /// Shuffle a newly loaded album or artist before opening any recording.
    /// Unlike the transport toggle this includes the first song in the draw.
    pub fn start_shuffled(&mut self, seed: u64) -> bool {
        if self.index != 0
            || self.original.is_some()
            || self.rows.is_empty()
            || self.rows.iter().any(|r| r.title.kind != "music.recording")
        {
            return false;
        }
        if self.rows.len() > 1 {
            self.inverse = None;
            self.original = Some(self.rows.iter().map(|s| s.number).collect());
            self.mix_from(0, seed);
            self.resume.changed();
        }
        true
    }

    fn mix_from(&mut self, start: usize, seed: u64) {
        let mut state = seed;
        for i in (start + 1..self.rows.len()).rev() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let span = (i + 1 - start) as u128;
            self.rows
                .swap(i, start + ((u128::from(state) * span) >> 64) as usize);
        }
    }

    /// Cycle Off, All, One.
    pub fn cycle(&mut self) -> CatalogRepeat {
        self.repeat = match self.repeat {
            CatalogRepeat::Off => CatalogRepeat::All,
            CatalogRepeat::All => CatalogRepeat::One,
            CatalogRepeat::One => CatalogRepeat::Off,
        };
        self.repeat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(item: u128, available: bool) -> CatalogTitle {
        CatalogTitle {
            target: CatalogTarget {
                library: uuid::Uuid::from_u128(1).to_string(),
                item: uuid::Uuid::from_u128(item).to_string(),
            },
            title: item.to_string(),
            kind: "music.recording".into(),
            revision: 1,
            cover_path: None,
            byline: None,
            gap_from: None,
            available,
        }
    }

    #[test]
    fn playlist_members_follow_queue_numbers_not_positions_or_track_ids() {
        use uuid::Uuid;
        let mut q = CatalogLineup::default();
        let song = title(2, true);
        let first = Uuid::from_u128(31);
        let second = Uuid::from_u128(32);
        let list = crate::catalog::CatalogPlaylist {
            library: song.target.library.clone(),
            id: Uuid::from_u128(4).to_string(),
            name: "Duet".into(),
            revision: 2,
            imported: false,
            rule: None,
            access: None,
        };
        q.from_playlist(&list).unwrap();
        assert!(q.insert(vec![song.clone(), song.clone()], false));
        assert!(!q.bind_playlist_members(vec![first]));
        assert!(!q.bind_playlist_members(vec![first, first]));
        assert!(!q.bind_playlist_members(vec![first, Uuid::nil()]));
        assert!(q.bind_playlist_members(vec![first, second]));
        assert!(!q.bind_playlist_members(vec![second, first]));
        assert!(q.move_before(2, 1));
        assert_eq!(q.playlist_member(q.current().unwrap().number), Some(first));
        assert_eq!(
            q.playlist_member(q.window(0, 2).rows[0].number),
            Some(second)
        );
        q.shuffle(23);
        assert!(q.enqueue(vec![song], true));
        assert_eq!(q.playlist_member(0), None);
        assert_eq!(q.playlist_member(1), Some(first));
        assert_eq!(q.playlist_member(2), Some(second));
        assert_eq!(q.playlist_member(3), None);
        assert!(q.undo());
        assert_eq!(q.playlist_member(2), Some(second));
    }

    #[test]
    fn catalog_switch_back_resumes_the_original_occurrence_and_never_the_next_copy()
     {
        let mut q = CatalogLineup::default();
        let audio = title(2, true);
        let video = title(5, true);
        assert!(q.insert(vec![audio.clone(), audio.clone()], false));
        let link = |title: &CatalogTitle, same_timeline| {
            crate::catalog::CatalogRelated {
                item: title.target.item.clone(),
                title: title.title.clone(),
                video: title == &video,
                same_timeline,
            }
        };
        assert_eq!(
            q.switch_time(&audio.target, &link(&video, false), 80000),
            0
        );
        assert_eq!(
            q.switch_time(&video.target, &link(&audio, false), 7000),
            80000
        );
        assert_eq!(
            q.switch_time(&audio.target, &link(&video, true), 82000),
            82000
        );
        assert_eq!(
            q.switch_time(&audio.target, &link(&video, false), 90000),
            0
        );
        let other = title(7, true);
        assert_eq!(
            q.switch_time(&video.target, &link(&other, true), 5000),
            5000
        );
        assert_eq!(
            q.switch_time(&other.target, &link(&audio, false), 8000),
            90000
        );
        assert_eq!(
            q.switch_time(&audio.target, &link(&video, false), 90000),
            0
        );
        q.advance(false, false).unwrap();
        assert_eq!(q.switch_time(&video.target, &link(&audio, false), 2000), 0);
    }

    #[test]
    fn lookahead_checks_both_occurrences_and_does_not_consume_a_row() {
        let mut q = CatalogLineup::default();
        assert!(q.insert(
            vec![
                title(2, true),
                title(3, false),
                title(4, true),
                title(4, true)
            ],
            false
        ));
        assert_eq!(q.upcoming().unwrap().number, 3);
        assert_eq!(q.current().unwrap().number, 1);
        assert!(q.remove(3));
        assert!(!q.commit_upcoming(1, 3));
        assert!(q.commit_upcoming(1, 4));
        assert!(q.upcoming().is_none());
        assert!(!q.commit_upcoming(1, 4));
        q.cycle();
        assert_eq!(q.upcoming().unwrap().number, 1);
        q.cycle();
        assert_eq!(q.upcoming().unwrap().number, 4);
        assert!(q.commit_upcoming(4, 4));
    }

    #[test]
    fn queuing_an_album_invalidates_the_preview_and_keeps_its_duplicate_rows() {
        let mut playing = CatalogLineup::default();
        assert!(playing.insert(vec![title(2, true), title(3, true)], false));
        let preview = playing.upcoming().unwrap();
        let mut album = CatalogLineup::default();
        assert!(album.insert(
            vec![title(3, true), title(3, true), title(4, true)],
            false
        ));
        assert!(playing.extend_from(&album, true));
        assert!(!playing.commit_upcoming(1, preview.number));
        let before = playing.window(0, 20);
        assert_eq!(before.current, Some(1));
        assert_eq!(
            before.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
            [1, 3, 4, 5, 2]
        );
        let mut other = title(5, true);
        other.target.library = uuid::Uuid::from_u128(10).to_string();
        let mut foreign = CatalogLineup::default();
        assert!(foreign.insert(vec![other], false));
        assert!(!playing.extend_from(&foreign, true));
        assert_eq!(playing.window(0, 20), before);
        assert!(playing.commit_upcoming(1, 3));
        assert_eq!(playing.upcoming().unwrap().number, 4);
    }

    #[test]
    fn catalog_sleep_is_local_and_does_not_change_the_playback_cursor() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut q = CatalogLineup::default();
        assert!(!q.arm(Some(30), now));
        assert!(q.insert(vec![title(1, true), title(2, true)], false));
        assert!(q.arm(Some(15), now));
        assert!(!q.arm(Some(999), now));
        assert_eq!(q.window(0, 0).sleep_minutes, Some(15));
        assert!(!q.due(now + Duration::from_secs(899)));
        assert!(q.commit_upcoming(1, 2));
        assert!(q.due(now + Duration::from_secs(900)));
        assert_eq!(q.current().unwrap().number, 2);
        assert!(!q.due(now + Duration::from_secs(1000)));
        assert!(q.arm(Some(60), now));
        assert!(q.set_sleep(None));
        assert!(!q.due(now + Duration::from_secs(3601)));
    }

    #[test]
    fn catalog_sleep_after_item_cancels_prefetch_and_beats_repeat() {
        let mut q = CatalogLineup::default();
        assert!(q.insert(vec![title(1, true), title(1, true)], false));
        assert_eq!(q.upcoming().unwrap().number, 2);
        assert!(q.set_sleep(Some(0)));
        assert!(!q.commit_upcoming(1, 2));
        assert!(q.upcoming().is_none());
        assert_eq!(q.cycle(), CatalogRepeat::All);
        assert!(q.advance(false, true).is_none());
        assert_eq!(q.cycle(), CatalogRepeat::One);
        assert!(q.advance(false, true).is_none());
        assert!(q.advance(false, false).is_some());
        assert_eq!(q.window(0, 0).sleep_minutes, None);
        assert_eq!(q.upcoming().unwrap().number, 2);
    }

    #[test]
    fn catalog_queue_browsing_does_not_advance_or_replace_occurrences() {
        let mut queue = CatalogLineup::default();
        assert!(queue.queue_page().is_none());
        assert!(queue.insert(vec![title(1, true); 10_001], false));
        let upcoming = queue.upcoming().unwrap();
        queue.browse_queue(Some(10_000));
        let last = queue.queue_page().unwrap();
        assert_eq!((last.start, last.rows.len(), last.index), (10_000, 1, 0));
        assert!(queue.commit_upcoming(1, upcoming.number));
        assert_eq!(queue.queue_page().unwrap().start, 10_000);
        assert!(queue.play_next(last.rows[0].number));
        assert_eq!(queue.upcoming().unwrap().number, 10_001);
        assert!(queue.undo());
        assert_eq!(queue.upcoming().unwrap().number, 3);
        assert!(queue.remove(10_001));
        assert_eq!(queue.queue_page().unwrap().start, 9960);
        queue.browse_queue(None);
        assert_eq!(queue.queue_page().unwrap().start, 0);
        assert!(queue.choose(10_000).is_some());
        assert!(!queue.play_next(10_000));
        assert!(queue.play_next(1));
        assert_eq!(queue.upcoming().unwrap().number, 1);
        assert!(queue.undo());
        assert!(queue.upcoming().is_none());
        assert_eq!(queue.current().unwrap().number, 10_000);
    }

    #[test]
    fn catalog_undo_uses_occurrences_and_restores_both_orders() {
        let mut list = CatalogLineup::default();
        assert!(list.insert(
            vec![
                title(1, true),
                title(2, true),
                title(1, true),
                title(4, true)
            ],
            false
        ));
        assert!(!list.window(0, 10).can_undo);
        let base = list.window(0, 10);
        list.shuffle(847);
        let shuffled = list.window(0, 10);
        assert!(list.remove(3));
        assert!(list.window(0, 10).can_undo);
        assert!(!list.remove(1));
        assert!(list.undo());
        assert!(!list.undo());
        assert_eq!(list.window(0, 10), shuffled);
        list.shuffle(1);
        assert_eq!(list.window(0, 10), base);
        assert!(list.move_before(4, 1));
        assert_eq!(list.choose(3), Some(title(1, true).target));
        assert!(list.undo());
        let exact = list.window(0, 10);
        assert_eq!(exact.rows, base.rows);
        assert_eq!(exact.current, Some(3));
        assert_eq!(exact.index, 2);
        assert!(list.remove(2));
        list.shuffle(21);
        assert!(!list.undo());
    }

    #[test]
    fn catalog_undo_never_drops_active_or_reuses_an_outstanding_prefetch() {
        let mut list = CatalogLineup::default();
        assert!(list.insert(vec![title(1, true), title(2, true)], false));
        list.shuffle(51);
        let base = list.window(0, 10);
        let batch = vec![title(2, true), title(2, true)];
        assert!(list.enqueue(batch.clone(), true));
        let next = list.upcoming().unwrap().number;
        assert!(list.undo());
        assert_eq!(list.window(0, 10), base);
        assert!(list.enqueue(batch, true));
        assert!(!list.commit_upcoming(1, next));
        let next = list.upcoming().unwrap().number;
        assert!(list.commit_upcoming(1, next));
        assert!(!list.window(0, 10).can_undo);
        assert!(!list.undo());
        assert_eq!(list.current().unwrap().number, next);
        list.shuffle(91);
        assert_eq!(list.window(0, 10).total, 4);
    }

    #[test]
    fn repeated_occurrences_survive_shuffle_addition_removal_and_repeat() {
        let mut q = CatalogLineup::default();
        assert!(q.advance(false, true).is_none());
        assert!(q.insert(
            vec![
                title(2, true),
                title(2, true),
                title(3, false),
                title(4, true),
                title(5, true)
            ],
            false
        ));
        assert_eq!(q.advance(false, true), Some(title(2, true).target));
        assert_eq!(q.window(0, 10).current, Some(2));
        q.shuffle(42);
        assert!(q.insert(vec![title(6, true)], true));
        assert!(!q.remove(2));
        assert!(q.remove(1));
        q.shuffle(8);
        let w = q.window(0, 10);
        assert_eq!(
            w.rows.iter().map(|r| r.number).collect::<Vec<_>>(),
            [2, 6, 3, 4, 5]
        );
        assert_eq!(w.index, 0);
        assert!(q.move_before(5, 4));
        assert_eq!(q.advance(false, true), Some(title(6, true).target));
        assert_eq!(q.advance(false, true), Some(title(5, true).target));
        assert_eq!(q.advance(false, true), Some(title(4, true).target));
        assert!(q.advance(false, true).is_none());
        assert_eq!(q.cycle(), CatalogRepeat::All);
        assert_eq!(q.advance(false, true), Some(title(2, true).target));
        assert_eq!(q.cycle(), CatalogRepeat::One);
        assert_eq!(q.advance(false, true), Some(title(2, true).target));
        assert_eq!(q.advance(false, false), Some(title(6, true).target));
        let mut foreign = title(2, true);
        foreign.target.library = uuid::Uuid::from_u128(9).to_string();
        assert!(!q.insert(vec![foreign], true));
    }

    #[test]
    fn catalog_more_pages_mix_after_the_prepared_occurrence_and_restore_in_order()
     {
        let mut q = CatalogLineup::default();
        assert!(q.insert(vec![title(1, true); 50], false));
        q.choose(39).unwrap();
        q.shuffle(84);
        assert!(q.follows_source(50));
        let next = q.upcoming().unwrap();
        let playing = q.window(0, 40);
        assert!(q.append_page(vec![title(1, true); 50], 9));
        assert_eq!(q.window(0, 40).rows, playing.rows);
        assert_eq!(q.upcoming(), Some(next.clone()));
        assert!(q.window(40, 10).rows.iter().any(|r| r.number > 50));
        assert!(q.follows_source(100));
        assert!(q.commit_upcoming(39, next.number));
        q.shuffle(5);
        assert!(q.window(0, 100).rows.iter().map(|r| r.number).eq(1..=100));
        assert_eq!(q.current(), Some(&next));
        assert!(q.move_before(7, 2));
        q.shuffle(91);
        assert!(!q.follows_source(100));
    }

    #[test]
    fn catalog_initial_shuffle_can_select_any_occurrence_including_later_pages()
    {
        let mut q = CatalogLineup::default();
        assert!(q.insert(vec![title(1, true); 100], false));
        assert!(q.start_shuffled(33));
        let first = q.current().unwrap().number;
        assert_ne!(first, 1);
        assert!(q.window(0, 8).rows.iter().any(|r| r.number > 50));
        assert_eq!(q.window(0, 0).index, 0);
        q.shuffle(1);
        assert_eq!(q.current().unwrap().number, first);
        assert!(q.window(0, 100).rows.iter().map(|r| r.number).eq(1..=100));
        let mut q = CatalogLineup::default();
        let mut episode = title(1, true);
        episode.kind = "tv.episode".into();
        assert!(q.insert(vec![episode], false));
        assert!(!q.start_shuffled(3));
    }

    #[test]
    fn catalog_numbering_gap_needs_an_explicit_step_even_when_prefetching() {
        let mut queue = CatalogLineup::default();
        let mut a = title(10, true);
        let mut b = title(12, true);
        a.kind = "tv.episode".into();
        b.kind = a.kind.clone();
        b.gap_from = Some(a.target.item.clone());
        assert!(queue.insert(vec![a.clone(), b.clone()], false));
        assert!(queue.upcoming().is_none());
        assert!(queue.advance(false, true).is_none());
        assert_eq!(queue.current().unwrap().title, a);
        assert_eq!(queue.advance(false, false), Some(b.target.clone()));
        let mut missing = title(13, false);
        missing.kind = a.kind.clone();
        assert!(queue.insert(vec![missing, a.clone()], false));
        assert_eq!(queue.advance(false, true), None);
        assert_eq!(queue.advance(false, false), Some(a.target));
    }
}
