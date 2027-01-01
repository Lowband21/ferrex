//! Move between queue pages without changing the source collection or
//! jumping the decoder. The ticket only addresses the displayed occurrences.
use super::*;

#[derive(Clone)]
pub(super) struct Moving {
    pub(super) ticket: Uuid,
    queue: Uuid,
    shape: u64,
    play: Option<Uuid>,
    pub(super) origin: usize,
    pub(super) first: usize,
    keys: Arc<[Uuid]>,
    pub(super) jump: String,
}

impl Moving {
    pub(super) fn end(&self) -> usize {
        self.first + self.keys.len()
    }

    pub(super) fn destination(&self, count: usize) -> Option<usize> {
        let n = self.jump.parse::<usize>().ok()?;
        (1..=count).contains(&n).then(|| n - 1)
    }

    pub(super) fn can_place(&self, at: usize) -> bool {
        !(self.first..=self.end()).contains(&at)
    }
}

impl Controller {
    pub(super) fn moving(&self) -> Option<&Moving> {
        let moving = self.moving.as_ref()?;
        let queue = self.current.as_ref()?;
        let order = queue.order.state();
        (self.panel == Panel::Current
            && self.prompt.is_none()
            && self.preview.is_none()
            && self.opening.is_none()
            && !self.leaving()
            && order.id == moving.queue
            && queue.shape == moving.shape
            && moving.play == order.cursor.map(|c| c.play)
            && order
                .entries
                .get(moving.first..moving.end())?
                .iter()
                .map(|e| e.occurrence)
                .eq(moving.keys.iter().copied()))
        .then_some(moving)
    }

    fn visible_position(&self, slot: usize) -> bool {
        let Some(queue) = &self.current else {
            return false;
        };
        let order = queue.order.state();
        if slot >= order.entries.len() {
            return false;
        }
        let mut at = self.row_start(order, self.page);
        for _ in 0..cards::WINDOW {
            if at >= slot {
                return at == slot;
            }
            at = self.row_end(order, at);
        }
        false
    }

    pub(super) fn arrange(
        &mut self,
        id: Uuid,
        shape: u64,
        at: usize,
        first: Uuid,
        last: Uuid,
    ) {
        if self.panel != Panel::Current
            || self.moving().is_some()
            || !self.visible_position(at)
            || self.prompt.is_some()
            || self.preview.is_some()
        {
            return;
        }
        let Some(queue) = &self.current else {
            return;
        };
        let order = queue.order.state();
        if order.id != id
            || queue.shape != shape
            || order.current_index().is_some_and(|i| i >= at)
        {
            return;
        }
        let end = self.row_end(order, at);
        if order.entries[at].occurrence != first
            || order.entries[end - 1].occurrence != last
        {
            return;
        }
        self.moving = Some(Moving {
            ticket: Uuid::new_v4(),
            origin: self.page,
            queue: id,
            shape,
            play: order.cursor.map(|c| c.play),
            first: at,
            keys: order.entries[at..end]
                .iter()
                .map(|e| e.occurrence)
                .collect(),
            jump: String::new(),
        });
    }

    pub(super) fn before(&mut self, ticket: Uuid, before: Option<Uuid>) {
        let Some(moving) = self.moving().filter(|m| m.ticket == ticket) else {
            return;
        };
        let order = self.current.as_ref().unwrap().order.state();
        let at = match before {
            Some(id) => {
                let Some(i) =
                    order.entries.iter().position(|e| e.occurrence == id)
                else {
                    return;
                };
                if !self.visible_position(i)
                    || order.current_index().is_some_and(|p| i <= p)
                {
                    return;
                }
                i
            }
            None => order.entries.len(),
        };
        if !moving.can_place(at) {
            return;
        }
        let shown = if at > moving.first {
            at - moving.keys.len()
        } else {
            at
        };
        let start = self.row_start(order, self.page);
        let retain = start <= shown
            && (before.is_some()
                || self.visible_position(order.entries.len() - 1));
        let moving = self.moving.take().unwrap();
        let queue = self.current.as_mut().unwrap();
        if queue.order.edit_run(
            &moving.keys,
            Some(before.map_or(Placement::Append, Placement::Before)),
        ) {
            queue.edited();
            if !retain {
                let order = self.current.as_ref().unwrap().order.state();
                let mut at = self.row_start(order, shown);
                for _ in 0..2 {
                    if at == 0 {
                        break;
                    }
                    at = self.row_start(order, at - 1);
                }
                self.page = at;
            }
            self.notice = None;
            self.failed = None;
        } else {
            self.notice =
                Some("The queue changed. Choose the items to move again.");
        }
    }

    pub(super) fn seek_row(&mut self, ticket: Uuid) {
        let Some(moving) = self.moving().filter(|m| m.ticket == ticket) else {
            return;
        };
        let order = self.current.as_ref().unwrap().order.state();
        if let Some(at) = moving.destination(order.entries.len()) {
            self.page = self.row_start(order, at);
        }
    }
}
