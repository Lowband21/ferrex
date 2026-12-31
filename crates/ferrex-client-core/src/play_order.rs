//! A finite playback order shared by audio and video. It has no access to
//! the player or a library. A proposed transition takes effect only after
//! the destination acknowledges that it opened the requested occurrence.
use ferrex_api_types::api::types::catalog::*;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Position of an explicit insertion relative to the active play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// After the entire order, including any remainder of a season.
    Append,
    /// Immediately after this play, even inside an album or season.
    Next,
    /// Before a specific upcoming occurrence, chosen by the user.
    Before(Uuid),
}

/// An uncommitted attempt. A failed open leaves the previous play intact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Start {
    /// The private order being played.
    pub order: Uuid,
    /// Playback pass that requested this transition, if any.
    pub previous: Option<Uuid>,
    /// Occurrence and desired media identity at the time of the request.
    pub entry: PlayEntry,
    /// The new (or resumed) playback pass.
    pub cursor: PlayCursor,
}

/// Decision from a single EOF, including a nonblocking season suggestion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Boundary {
    /// Only present when autoplay is allowed and there is a successor.
    pub start: Option<Start>,
    /// An explicit offer. Accepting it can append the identified season.
    pub season: Option<ItemRef>,
}

/// A bounded edit history. A queue can exist without a current play.
#[derive(Clone, Debug)]
pub struct PlayOrder {
    state: WorkingOrder,
    undo: Option<WorkingOrder>,
}

impl Default for PlayOrder {
    fn default() -> Self {
        Self {
            state: WorkingOrder {
                id: Uuid::new_v4(),
                entries: Vec::new(),
                blocks: Vec::new(),
                original: Vec::new(),
                cursor: None,
                source: None,
                repeat: QueueRepeat::Off,
            },
            undo: None,
        }
    }
}

/// A new insertion, including when a target is already in the order.
pub fn entry(target: PlayTarget, start: EntryStart) -> PlayEntry {
    PlayEntry {
        occurrence: Uuid::new_v4(),
        target,
        start,
        block: None,
        source_entry: None,
        priority: false,
    }
}

impl PlayOrder {
    /// Restore a validated snapshot. This never starts playback.
    pub fn restore(state: WorkingOrder) -> Option<Self> {
        state.valid().then_some(Self { state, undo: None })
    }

    /// A collection revision is an input, never an edit destination.
    pub fn from_source(source: OrderSource) -> Self {
        let mut order = Self::default();
        order.state.source = Some(source);
        order
    }

    /// Use for exact queue saves and recovery, including repeated targets.
    pub fn state(&self) -> &WorkingOrder {
        &self.state
    }

    /// A separate private run does not take over the other output's play.
    pub fn independent_copy(&self) -> Self {
        let mut state = self.state.clone();
        state.id = Uuid::new_v4();
        if let Some(cursor) = &mut state.cursor {
            cursor.play = Uuid::new_v4();
        }
        Self { state, undo: None }
    }

    /// Change repetition without modifying the saved definition.
    pub fn set_repeat(&mut self, repeat: QueueRepeat) {
        self.state.repeat = repeat;
    }

    fn tail(&self) -> usize {
        self.state.current_index().map_or(0, |i| i + 1)
    }

    fn commit(&mut self, mut changed: WorkingOrder) -> bool {
        let blocks: HashSet<_> =
            changed.entries.iter().filter_map(|e| e.block).collect();
        changed.blocks.retain(|b| blocks.contains(&b.id));
        if self.state == changed
            || (!changed.entries.is_empty() && !changed.valid())
        {
            return false;
        }
        let prior = std::mem::replace(&mut self.state, changed);
        self.undo = (!prior.entries.is_empty()).then_some(prior);
        true
    }

    /// Insert an ordered batch atomically. No entry is lost on overflow.
    pub fn insert(
        &mut self,
        mut entries: Vec<PlayEntry>,
        blocks: Vec<PlayBlock>,
        place: Placement,
    ) -> bool {
        let tail = self.tail();
        if entries.is_empty()
            || entries.len() > MAX_QUEUE_ITEMS - self.state.entries.len()
        {
            return false;
        }
        let at = match place {
            Placement::Append => self.state.entries.len(),
            Placement::Next => tail,
            Placement::Before(key) => {
                let Some(at) = self.index(key).filter(|at| *at >= tail) else {
                    return false;
                };
                at
            }
        };
        for entry in &mut entries {
            entry.priority = place == Placement::Next;
        }
        let mut changed = self.state.clone();
        if !changed.original.is_empty() {
            let key = changed.entries.get(at).map(|e| e.occurrence);
            let base = key
                .and_then(|id| changed.original.iter().position(|e| *e == id))
                .unwrap_or(changed.original.len());
            changed
                .original
                .splice(base..base, entries.iter().map(|e| e.occurrence));
        }
        changed.entries.splice(at..at, entries);
        changed.blocks.extend(blocks);
        self.commit(changed)
    }

    fn index(&self, key: Uuid) -> Option<usize> {
        self.state.entries.iter().position(|e| e.occurrence == key)
    }

    /// Explicit reordering may cross a season. Past and current plays stay fixed.
    pub fn move_before(&mut self, key: Uuid, before: Option<Uuid>) -> bool {
        let tail = self.tail();
        let Some(from) = self.index(key).filter(|i| *i >= tail) else {
            return false;
        };
        let to = match before {
            Some(id) => match self.index(id) {
                Some(i) if i >= tail => i,
                _ => return false,
            },
            None => self.state.entries.len(),
        };
        if from == to || from + 1 == to {
            return false;
        }
        let mut changed = self.state.clone();
        let mut item = changed.entries.remove(from);
        item.priority = false;
        changed
            .entries
            .insert(if from < to { to - 1 } else { to }, item);
        if !changed.original.is_empty() {
            changed.original.retain(|id| *id != key);
            let index = before
                .and_then(|id| changed.original.iter().position(|x| *x == id))
                .unwrap_or(changed.original.len());
            changed.original.insert(index, key);
        }
        self.commit(changed)
    }

    /// Remove only the chosen copy. Stopping an active play is a separate action.
    pub fn remove(&mut self, key: Uuid) -> bool {
        let Some(index) = self.index(key).filter(|i| *i >= self.tail()) else {
            return false;
        };
        let mut changed = self.state.clone();
        changed.entries.remove(index);
        changed.original.retain(|id| *id != key);
        self.commit(changed)
    }

    /// Keep the active play and its position. No implicit repeat after clearing.
    pub fn clear_upcoming(&mut self) -> bool {
        let mut changed = self.state.clone();
        changed.entries.truncate(self.tail());
        changed.original.clear();
        changed.repeat = QueueRepeat::Off;
        self.commit(changed)
    }

    /// Whether the most recent edit still refers to this play.
    pub fn can_undo(&self) -> bool {
        self.undo.is_some()
    }

    /// Undo order only, without seeking or replacing the current play.
    pub fn undo(&mut self) -> bool {
        let Some(mut prior) = self.undo.take() else {
            return false;
        };
        prior.cursor = self.state.cursor;
        self.state = prior;
        true
    }

    /// Shuffle remaining groups as units. Preserve deliberate next choices and
    /// interleaved entries through the end of the currently playing group.
    pub fn shuffle(&mut self, seed: u64) -> bool {
        let mut changed = self.state.clone();
        let tail = self.tail();
        if !changed.original.is_empty() {
            let lookup: HashMap<_, _> = changed
                .original
                .iter()
                .enumerate()
                .map(|(i, id)| (*id, i))
                .collect();
            let n = changed.entries[tail..]
                .iter()
                .take_while(|e| e.priority)
                .count();
            changed.entries[tail + n..].sort_by_key(|e| lookup[&e.occurrence]);
            changed.original.clear();
            return self.commit(changed);
        }

        let mut last = HashMap::new();
        for (i, e) in changed.entries.iter().enumerate() {
            if let Some(id) = e.block {
                last.insert(id, i + 1);
            }
        }
        // Overlapping groups stay together even after manual interleaving.
        let end = |e: &PlayEntry| e.block.map_or(0, |id| last[&id]);
        let mut locked = tail;
        let mut first = 0;
        while first < changed.entries.len()
            && (first < locked || changed.entries[first].priority)
        {
            locked = locked.max(end(&changed.entries[first]));
            first += 1;
        }
        let mut spans = Vec::new();
        let mut at = first;
        while at < changed.entries.len() {
            let start = at;
            let mut until = at + 1;
            while at < until {
                until = until.max(end(&changed.entries[at]));
                at += 1;
            }
            spans.push(start..until);
        }
        if spans.len() < 2 {
            return false;
        }
        changed.original =
            changed.entries.iter().map(|e| e.occurrence).collect();
        let mut random = seed;
        for i in (1..spans.len()).rev() {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
            let j = ((u128::from(random) * (i + 1) as u128) >> 64) as usize;
            spans.swap(i, j);
        }
        let mut write = first;
        for span in spans {
            let next = write + span.len();
            changed.entries[write..next]
                .copy_from_slice(&self.state.entries[span]);
            write = next;
        }
        self.commit(changed)
    }

    /// Propose replaying or starting one occurrence. Does not set a cursor.
    pub fn start(&self, key: Uuid) -> Option<Start> {
        let entry = *self.state.entries.get(self.index(key)?)?;
        let position_ms = match entry.start {
            EntryStart::Beginning => 0,
            EntryStart::Resume(ms) => ms,
        };
        Some(Start {
            order: self.state.id,
            previous: self.state.cursor.map(|p| p.play),
            entry,
            cursor: PlayCursor {
                occurrence: key,
                play: Uuid::new_v4(),
                position_ms,
                finished: false,
            },
        })
    }

    /// Reopen the exact pass, or start the unplayed head. A completed item
    /// resumes at its successor with no credit for a second play.
    pub fn resume(&self) -> Option<Start> {
        let Some(cursor) = self.state.cursor else {
            return self.start(self.state.entries.first()?.occurrence);
        };
        if cursor.finished {
            return self.successor(false);
        }
        Some(Start {
            order: self.state.id,
            previous: Some(cursor.play),
            entry: *self.state.current()?,
            cursor,
        })
    }

    /// Explicit Next ignores repeat-one. Only an actual EOF can repeat a track.
    pub fn successor(&self, automatic: bool) -> Option<Start> {
        let at = self.state.current_index()?;
        let index = match self.state.repeat {
            QueueRepeat::One if automatic => at,
            QueueRepeat::All if at + 1 == self.state.entries.len() => 0,
            _ => at + 1,
        };
        self.start(self.state.entries.get(index)?.occurrence)
    }

    /// Commit after playback starts. Duplicate completions and superseded
    /// asynchronous openings cannot advance the order twice.
    pub fn acknowledge(&mut self, start: Start) -> bool {
        if self.state.id != start.order
            || start.previous != self.state.cursor.map(|c| c.play)
            || start.cursor.occurrence != start.entry.occurrence
            || start.cursor.play.is_nil()
            || start.cursor.finished
            || self.index(start.entry.occurrence).is_none_or(|i| {
                self.state.entries[i].target != start.entry.target
            })
        {
            return false;
        }
        if start.previous != Some(start.cursor.play) {
            self.undo = None;
        }
        self.state.cursor = Some(start.cursor);
        true
    }

    /// Only a matching live play can report its current position.
    pub fn checkpoint(&mut self, play: Uuid, position_ms: u64) -> bool {
        let Some(cursor) = &mut self.state.cursor else {
            return false;
        };
        if cursor.play != play
            || cursor.finished
            || position_ms > i64::MAX as u64
        {
            return false;
        }
        cursor.position_ms = position_ms;
        true
    }

    /// Consume one EOF once. Declining autoplay does not lose the next choice.
    pub fn ended(&mut self, play: Uuid, autoplay: bool) -> Option<Boundary> {
        let at = self.state.current_index()?;
        let cursor = self.state.cursor.as_mut()?;
        if cursor.play != play || cursor.finished {
            return None;
        }
        cursor.finished = true;
        let season = self.state.entries[at].block.and_then(|id| {
            let block = self.state.blocks.iter().find(|b| b.id == id)?;
            if self.state.entries[at + 1..]
                .iter()
                .any(|e| e.block == Some(id))
            {
                return None;
            }
            block.following
        });
        Some(Boundary {
            start: if autoplay { self.successor(true) } else { None },
            season,
        })
    }
}

#[cfg(test)]
mod tests;
