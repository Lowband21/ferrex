//! A guide page is a clock interval, independent of the data density.
//! Slice at the page edges, preserve silence between listings and keep the
//! duration exact even for very short programmes.
use super::{Guide, Live, Programme, SPAN, Station};
use chrono::{DateTime, Local, Timelike};
use uuid::Uuid;

pub(super) const STEP: i64 = 30 * 60;

#[derive(Debug, Copy, Clone)]
pub(super) struct Window {
    pub start: i64,
    pub end: i64,
}

#[derive(Debug)]
pub(super) struct Slot<'a> {
    pub start: i64,
    pub end: i64,
    pub shows: Vec<&'a Programme>,
}

impl Window {
    pub fn new(g: &Guide, fixed: bool) -> Self {
        // The default response supplies 30 minutes of history. Snap to *local*
        // time, including in regions with a quarter-hour UTC offset. Subtract
        // elapsed time so that the second 01:30 at fall-back stays the second.
        let start = if fixed {
            g.start
        } else {
            let local = DateTime::from_timestamp(g.now, 0)
                .map(|d| d.with_timezone(&Local).num_seconds_from_midnight())
                .unwrap_or_default();
            (g.now - i64::from(local) % STEP).max(g.start)
        };
        Self {
            start,
            end: start + SPAN,
        }
    }

    pub fn slots(self, ch: &Station) -> Vec<Slot<'_>> {
        let mut result = Vec::<Slot<'_>>::new();
        let mut cursor = self.start;
        // Adjacent shorts share one target. Do not turn a narrow portion of a
        // long programme into a separate time interval or stretch a gap.
        const SHORT: i64 = 12 * 60;
        for p in &ch.programmes {
            let from = self.start.max(p.start);
            let to = self.end.min(p.end);
            if to <= from {
                continue;
            }
            if from > cursor {
                result.push(Slot {
                    start: cursor,
                    end: from,
                    shows: vec![],
                });
            }
            if let Some(last) = result.last_mut()
                && !last.shows.is_empty()
                && (from < last.end
                    || (from == last.end
                        && last.end - last.start < SHORT
                        && to - from < SHORT))
            {
                last.shows.push(p);
                last.end = last.end.max(to);
            } else {
                result.push(Slot {
                    start: from,
                    end: to,
                    shows: vec![p],
                });
            }
            cursor = cursor.max(to);
        }
        if cursor < self.end {
            result.push(Slot {
                start: cursor,
                end: self.end,
                shows: vec![],
            });
        }
        result
    }
}

impl Live {
    pub(super) fn window(&self, g: &Guide) -> Window {
        Window::new(g, self.start.is_some())
    }

    pub(super) fn first_station(&self) -> Option<&Station> {
        let g = self.guide.as_ref()?;
        self.focus_station
            .and_then(|id| self.station(id))
            .or_else(|| g.channels.first())
    }

    pub(super) fn first_listing(&self) -> Option<Uuid> {
        let g = self.guide.as_ref()?;
        let window = self.window(g);
        let ch = self.first_station()?;
        if !self.term.is_empty() {
            return ch.programmes.first().map(|p| p.id);
        }
        let slots = window.slots(ch);
        let slot = slots
            .iter()
            .find(|s| s.start <= g.now && g.now < s.end && !s.shows.is_empty())
            .or_else(|| slots.iter().find(|s| !s.shows.is_empty()))?;
        slot.shows.first().map(|p| p.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_airings_and_gaps_use_exact_seconds_on_both_pages() {
        let (mut s, _, _) = super::super::tests::fixture();
        let guide = s.guide.as_mut().unwrap();
        let channel = &mut guide.channels[0];
        let show = channel.programmes[0].clone();
        channel.programmes = [
            (-120, 300),
            (300, 420),
            (660, 1700),
            (1500, 2800),
            (3600, 7900),
            (7900, 8300),
        ]
        .map(|(start, end)| Programme {
            start,
            end,
            id: Uuid::new_v4(),
            ..show.clone()
        })
        .into();
        let first = Window {
            start: 0,
            end: SPAN,
        }
        .slots(channel);
        assert_eq!(
            first
                .iter()
                .map(|p| (p.start, p.end, p.shows.len()))
                .collect::<Vec<_>>(),
            [
                (0, 420, 2),
                (420, 660, 0),
                (660, 2800, 2),
                (2800, 3600, 0),
                (3600, 7200, 1)
            ]
        );
        let next = Window {
            start: SPAN,
            end: SPAN * 2,
        }
        .slots(channel);
        assert_eq!(next[0].start, first.last().unwrap().end);
        assert_eq!(next.last().unwrap().end, SPAN * 2);
        assert_eq!(next.iter().flat_map(|p| &p.shows).count(), 2);
        channel.programmes.clear();
        assert_eq!(
            Window {
                start: 0,
                end: SPAN
            }
            .slots(channel)[0]
                .end,
            SPAN
        );
    }

    #[test]
    fn the_next_page_starts_where_the_visible_axis_ends() {
        let (mut s, _, p) = super::super::tests::fixture();
        assert_eq!(s.first_listing(), Some(p));
        let g = s.guide.as_ref().unwrap();
        let w = s.window(g);
        assert!(w.start <= g.now && w.end > g.now);
        s.start = Some(w.end);
        assert_eq!(s.query().start, Some(w.end));
        assert_eq!(s.query().end, Some(w.end + SPAN));
    }
}
