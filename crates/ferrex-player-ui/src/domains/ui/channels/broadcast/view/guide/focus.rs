//! Keep the remote on the same point in the schedule across rows and guide refreshes.
use super::*;

/// Vertical remote navigation follows a moment, not the midpoint of each
/// intervening programme. A station without a listing is still tunable.
#[derive(Debug)]
pub(crate) struct Grid {
    now: i64,
    next: Option<i64>,
    channels: Vec<Uuid>,
    rows: Vec<(Id, Vec<(Id, i64, i64)>)>,
}

pub(crate) fn grid(root: &State) -> Option<Grid> {
    let s = live(root);
    if s.page != Page::Guide
        || s.search.is_some()
        || s.draft.is_some()
        || s.confirmation.is_some()
        || !s.term.is_empty()
        || Columns::new(Context::new(root)).stacked
    {
        return None;
    }
    let g = s.guide.as_ref()?;
    let window = s.window(g);
    let rows = g
        .channels
        .iter()
        .map(|ch| {
            let cells = window
                .slots(ch)
                .iter()
                .filter_map(|slot| {
                    Some((
                        key(slot
                            .shows
                            .first()
                            .map(|p| p.id.to_string())
                            .or_else(|| gap_timer(s, g, ch, slot))?),
                        slot.start,
                        slot.end,
                    ))
                })
                .collect();
            (key(format!("watch-{}", ch.id)), cells)
        })
        .collect();
    Some(Grid {
        now: g.now,
        rows,
        next: (window.end + SPAN <= g.now + 21 * DAY).then_some(window.end),
        channels: g.channels.iter().map(|ch| ch.id).collect(),
    })
}

impl Grid {
    pub(crate) fn later(&self, from: &Id) -> Option<UiMessage> {
        let start = self.next?;
        let row = self.rows.iter().position(|(_, cells)| {
            cells.last().is_some_and(|(id, _, _)| id == from)
        })?;
        Some(ui(Message::Later(*self.channels.get(row)?, start)))
    }
    pub(crate) fn station_for(&self, from: &Id) -> Option<Uuid> {
        let row = self.rows.iter().position(|(watch, cells)| {
            watch == from || cells.iter().any(|(id, _, _)| id == from)
        })?;
        self.channels.get(row).copied()
    }
    pub(crate) fn current(&self, channel: Uuid) -> Option<Id> {
        let row = self.channels.iter().position(|id| *id == channel)?;
        let (watch, cells) = self.rows.get(row)?;
        Some(
            cells
                .iter()
                .find(|(_, start, end)| (*start..*end).contains(&self.now))
                .or_else(|| cells.first())
                .map(|t| &t.0)
                .unwrap_or(watch)
                .clone(),
        )
    }
    pub(crate) fn vertical(
        &self,
        from: &Id,
        down: bool,
        anchor: Option<&(Id, i64)>,
    ) -> Option<(Id, i64)> {
        let retained = anchor.filter(|(id, _)| id == from).map(|(_, t)| *t);
        let (row, at) =
            self.rows
                .iter()
                .enumerate()
                .find_map(|(i, (watch, cells))| {
                    if watch == from {
                        return retained.map(|at| (i, at));
                    }
                    let (_, start, end) =
                        cells.iter().find(|(id, _, _)| id == from)?;
                    let at = retained.unwrap_or_else(|| {
                        if (*start..*end).contains(&self.now) {
                            self.now
                        } else {
                            start + (end - start) / 2
                        }
                    });
                    Some((i, at))
                })?;
        let next = if down { row + 1 } else { row.checked_sub(1)? };
        let (watch, shows) = self.rows.get(next)?;
        let id = shows
            .iter()
            .min_by_key(|(_, start, end)| {
                at.abs_diff(at.clamp(*start, *end - 1))
            })
            .map(|(id, _, _)| id)
            .unwrap_or(watch);
        Some((id.clone(), at))
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    #[test]
    fn down_through_long_programme_and_empty_station_keeps_the_time() {
        let grid = Grid {
            now: 28,
            next: Some(180),
            channels: (1..=4).map(Uuid::from_u128).collect(),
            rows: vec![
                (key("tune1"), vec![(key("a"), 0, 30), (key("b"), 30, 90)]),
                (key("tune2"), vec![(key("film"), 0, 180)]),
                (key("tune3"), vec![]),
                (
                    key("tune4"),
                    vec![(key("news"), 0, 30), (key("late"), 30, 90)],
                ),
            ],
        };
        let next = grid.vertical(&key("a"), true, None).unwrap();
        assert_eq!(next, (key("film"), 28));
        let last = grid.vertical(&next.0, true, Some(&next)).unwrap();
        assert_eq!(last, (key("tune3"), 28));
        assert_eq!(
            grid.vertical(&last.0, true, Some(&last)),
            Some((key("news"), 28))
        );
        assert_eq!(grid.vertical(&key("tune3"), false, None), None);
        assert!(grid.later(&key("a")).is_none());
        assert!(grid.later(&key("b")).is_some());
        assert!(grid.later(&key("tune3")).is_none());
        let station = grid.station_for(&key("late")).unwrap();
        assert_eq!(station, Uuid::from_u128(4));
        assert_eq!(grid.current(station), Some(key("news")));
    }
}
