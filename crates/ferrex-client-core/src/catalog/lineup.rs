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

/// All rendering information for one bounded row window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogWindow {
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
    /// End-of-track behavior.
    pub repeat: CatalogRepeat,
}

/// All changes apply to occurrences. Replacing the verified login discards
/// the queue. Queue actions never change a saved playlist.
#[derive(Clone, Default)]
pub struct CatalogLineup {
    pub(super) rows: Vec<CatalogSlot>,
    pub(super) index: usize,
    pub(super) serial: u64,
    pub(super) original: Option<Vec<u64>>,
    pub(super) repeat: CatalogRepeat,
    pub(super) resume: super::queues::Restart,
    return_to: Option<(u64, CatalogTarget, u64)>,
}

impl CatalogLineup {
    /// Upper bound for one in-memory queue. Load larger shelves in windows.
    pub const LIMIT: usize = 32_768;

    /// The currently selected occurrence, even for two copies in succession.
    pub fn current(&self) -> Option<&CatalogSlot> {
        self.rows.get(self.index)
    }

    /// The window is bounded independently of the source.
    pub fn window(&self, start: u32, limit: u32) -> CatalogWindow {
        CatalogWindow {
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
        }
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
        self.rows.splice(at..at, slots);
        self.resume.changed();
        true
    }

    /// Enqueue every occurrence in order, preserving duplicates and assigning
    /// fresh identities. A failed edit cannot leave half an album in the queue.
    pub fn extend_from(&mut self, source: &Self, next: bool) -> bool {
        self.insert(source.rows.iter().map(|s| s.title.clone()).collect(), next)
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
        if to.same_timeline {
            self.return_to = None;
            return clock;
        }
        let Some(current) = self.current() else {
            return 0;
        };
        if &current.title.target == from {
            self.return_to = Some((current.number, from.clone(), clock));
        } else if self.return_to.as_ref().is_some_and(|(n, target, _)| {
            current.number == *n
                && target.library == from.library
                && target.item == to.item
        }) {
            return self.return_to.take().map_or(0, |(_, _, ms)| ms);
        }
        0
    }

    /// A choice is always a particular repeat, never a title search.
    pub fn choose(&mut self, number: u64) -> Option<CatalogTarget> {
        self.index = self
            .rows
            .iter()
            .position(|r| r.number == number && r.title.available)?;
        self.return_to = None;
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
        self.return_to = None;
        Some(self.rows[self.index].title.target.clone())
    }

    fn destination(&self, previous: bool, automatic: bool) -> Option<usize> {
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
        self.rows.remove(i);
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
        if from == to {
            return false;
        }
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

    /// Toggle the unplayed tail between a deterministic shuffle and the
    /// original sequence. Preserve the current occurrence and edited rows.
    pub fn shuffle(&mut self, seed: u64) {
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
            let mut state = seed;
            let start = self.index + 1;
            for i in (start + 1..self.rows.len()).rev() {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let span = (i + 1 - start) as u128;
                self.rows.swap(
                    i,
                    start + ((u128::from(state) * span) >> 64) as usize,
                );
            }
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
