//! The ten-foot detail page: its rows, and how a remote moves through them.
//!
//! Android TV and the desktop's ten-foot mode draw this page with different
//! toolkits. What must not differ lives here: which row follows which, where
//! focus lands in each, what the page keeps on screen and what moving does. A
//! host lists the rows it draws, sends the remote's directions, and puts focus
//! and the scroll position where the view says. Nothing is guessed from
//! geometry, so no row can be skipped and none can trap the remote.

use crate::core::{Controller, CopyText, Now, Step};
use crate::detail_page::SectionKind;
use crate::play_intent::{MediaKey, Ms};
use crate::watch_bar::BarPlace;
use serde::{Deserialize, Serialize};

/// One row of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CouchRow {
    /// The watch bar, under the title.
    Bar,
    /// What failed, each with its retry.
    Notices,
    /// A rail, or the season tabs.
    Section {
        /// Which.
        kind: SectionKind,
    },
    /// The whole synopsis and the facts.
    About,
}

/// What a row holds. Rows are listed in the order they are drawn; an empty one
/// takes no focus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CouchRowFact {
    /// The watch bar's controls, `⋯` included ([`crate::watch_bar::WatchBar::row`]).
    Bar {
        /// Their places.
        controls: Vec<BarPlace>,
    },
    /// The notices, one under another.
    Notices {
        /// How many.
        count: u32,
    },
    /// A rail, or the season tabs.
    Section {
        /// Which.
        kind: SectionKind,
        /// How many items.
        count: u32,
        /// The item that stands for the row: the season shown, the episode to
        /// watch next.
        selected: Option<u32>,
        /// What the row lists, where that can change under it (a season's
        /// episodes). A row that lists something else forgets where the remote
        /// was in it.
        subject: Option<MediaKey>,
    },
    /// The whole synopsis and the facts, a screenful at a time.
    About {
        /// How many screenfuls.
        pages: u32,
    },
}

impl CouchRowFact {
    fn row(&self) -> CouchRow {
        match self {
            Self::Bar { .. } => CouchRow::Bar,
            Self::Notices { .. } => CouchRow::Notices,
            Self::Section { kind, .. } => CouchRow::Section { kind: *kind },
            Self::About { .. } => CouchRow::About,
        }
    }

    fn count(&self) -> u32 {
        match self {
            Self::Bar { controls } => controls.len() as u32,
            Self::Notices { count } | Self::Section { count, .. } => *count,
            Self::About { pages } => *pages,
        }
    }

    fn selected(&self) -> Option<u32> {
        match self {
            Self::Section {
                selected, count, ..
            } => selected.filter(|index| index < count),
            _ => None,
        }
    }

    fn subject(&self) -> Option<MediaKey> {
        match self {
            Self::Section { subject, .. } => *subject,
            _ => None,
        }
    }

    /// Up and Down step through the row before they leave it.
    fn stacked(&self) -> bool {
        matches!(self, Self::Notices { .. } | Self::About { .. })
    }
}

/// Where focus is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CouchFocus {
    /// The row.
    pub row: CouchRow,
    /// The control, item or screenful within it.
    pub index: u32,
}

/// What the page keeps on screen for the focus it has.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CouchReveal {
    /// The top of the page: a page opens on its title, never part way down.
    #[default]
    Top,
    /// These rows with their headings ([`scroll_to`]). The season tabs and
    /// their episodes stay together, since one changes the other.
    Rows {
        /// The first.
        first: CouchRow,
        /// The last.
        last: CouchRow,
    },
}

/// A direction on the remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CouchDirection {
    /// Up.
    Up,
    /// Down.
    Down,
    /// Left.
    Left,
    /// Right.
    Right,
}

/// Events the page accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CouchEvent {
    /// The rows the page draws now.
    Show {
        /// In order.
        rows: Vec<CouchRowFact>,
    },
    /// The remote moved.
    Move {
        /// Where to.
        direction: CouchDirection,
    },
    /// Something else put focus here: a pointer, or a return to this page.
    Focus {
        /// Where.
        focus: CouchFocus,
    },
}

/// Work the host carries out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CouchEffect {
    /// Show this season's episodes: focus moved onto its tab.
    SelectSeason {
        /// Its position in the season tabs.
        index: u32,
    },
    /// Left from the first control of a row: focus goes to the sidebar.
    LeaveToSidebar,
}

/// What the host renders.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CouchView {
    /// Where focus is; none while the page has nothing to focus.
    pub focus: Option<CouchFocus>,
    /// What stays on screen.
    pub reveal: CouchReveal,
}

/// A stretch of the page, from its top.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CouchSpan {
    /// Where it starts.
    pub top: f64,
    /// Where it ends.
    pub bottom: f64,
}

/// The scroll position that shows `rows` ([`CouchReveal`]; the empty span at
/// zero for the top of the page) in `viewport`, with `margin` around them. It
/// depends only on what has focus, not on how focus got there, so a row always
/// sits in the same place. The least scrolling wins and rows taller than the
/// screen show from their top, but `focus`, the focused control's own row, is
/// on screen whatever the text size.
pub fn scroll_to(
    rows: CouchSpan,
    focus: CouchSpan,
    viewport: f64,
    margin: f64,
) -> f64 {
    let show = |span: CouchSpan, from: f64| {
        let lowest = (span.top - margin).max(0.0);
        let enough = (span.bottom + margin - viewport).max(0.0);
        from.max(enough).min(lowest)
    };
    let rows = if rows.bottom > rows.top {
        show(rows, 0.0)
    } else {
        0.0
    };
    show(focus, rows)
}

/// Copy owned by this area (D5).
pub mod copy {
    /// What is left of something part way through; the text names the minutes.
    pub const TIME_LEFT: &str = "couch_detail.time_left";
}

/// What is left of something part way through, for the line under its bar: the
/// Play above it already says where it resumes.
pub fn time_left(position_ms: Ms, duration_ms: Ms) -> Option<CopyText> {
    let minutes = duration_ms.checked_sub(position_ms)?.div_ceil(60_000);
    (minutes > 0)
        .then(|| CopyText::new(copy::TIME_LEFT, format!("{minutes} min left")))
}

/// The ten-foot detail page's rows and focus, for one visit.
#[derive(Debug, Clone, Default)]
pub struct CouchDetail {
    rows: Vec<CouchRowFact>,
    focus: Option<CouchFocus>,
    /// Where the remote last was in each row it left.
    left: Vec<CouchFocus>,
    /// A season asked for and not shown yet.
    asked: Option<u32>,
    view: CouchView,
    revision: u64,
}

const SEASONS: CouchRow = CouchRow::Section {
    kind: SectionKind::Seasons,
};
const EPISODES: CouchRow = CouchRow::Section {
    kind: SectionKind::Episodes,
};

impl CouchDetail {
    /// A page with nothing shown.
    pub fn new() -> Self {
        Self::default()
    }

    /// The latest view.
    pub fn view(&self) -> CouchView {
        self.view
    }

    fn position(&self, row: CouchRow) -> Option<usize> {
        self.rows
            .iter()
            .position(|fact| fact.row() == row && fact.count() > 0)
    }

    /// Where focus lands in a row entered from another: on the season shown,
    /// where the remote was before, on the row's own choice, or at its start.
    fn landing(&self, fact: &CouchRowFact, from_below: bool) -> CouchFocus {
        let row = fact.row();
        let last = fact.count().saturating_sub(1);
        let before = self
            .left
            .iter()
            .find(|focus| focus.row == row)
            .map(|focus| focus.index.min(last));
        let index = if fact.stacked() {
            if from_below { last } else { 0 }
        } else if row == SEASONS {
            fact.selected().or(before).unwrap_or(0)
        } else {
            before.or(fact.selected()).unwrap_or(0)
        };
        CouchFocus { row, index }
    }

    fn first(&self) -> Option<CouchFocus> {
        self.rows
            .iter()
            .find(|fact| fact.count() > 0)
            .map(|fact| self.landing(fact, false))
    }

    fn land(&mut self, focus: CouchFocus, effects: &mut Vec<CouchEffect>) {
        self.left.retain(|left| left.row != focus.row);
        self.left.push(focus);
        self.focus = Some(focus);
        if focus.row == SEASONS {
            let shown = self
                .position(SEASONS)
                .and_then(|at| self.rows[at].selected());
            let next = self.asked.or(shown);
            if next != Some(focus.index) {
                self.asked = Some(focus.index);
                effects.push(CouchEffect::SelectSeason { index: focus.index });
            }
        }
    }

    fn show(&mut self, rows: Vec<CouchRowFact>) {
        let before = ::core::mem::replace(&mut self.rows, rows);
        let old = |row| before.iter().find(|fact| fact.row() == row);
        // A row that lists something else starts afresh.
        let changed = self
            .rows
            .iter()
            .filter(|fact| {
                old(fact.row())
                    .is_some_and(|old| old.subject() != fact.subject())
            })
            .map(CouchRowFact::row)
            .collect::<Vec<_>>();
        self.left.retain(|left| !changed.contains(&left.row));

        let seasons = self
            .position(SEASONS)
            .and_then(|at| self.rows[at].selected());
        if seasons == self.asked {
            self.asked = None;
        }
        let Some(focus) = self.focus else {
            self.focus = self.first();
            return;
        };
        let Some(at) = self.position(focus.row) else {
            // The focused row is gone: the nearest row above it still here.
            let above = before
                .iter()
                .take_while(|fact| fact.row() != focus.row)
                .map(CouchRowFact::row)
                .collect::<Vec<_>>();
            self.focus = above
                .into_iter()
                .rev()
                .find_map(|row| self.position(row))
                .map(|at| self.landing(&self.rows[at], true))
                .or_else(|| self.first());
            return;
        };
        let fact = &self.rows[at];
        let index = match (fact, old(focus.row)) {
            // The bar's controls come and go; focus stays on its control.
            (
                CouchRowFact::Bar { controls },
                Some(CouchRowFact::Bar { controls: old }),
            ) => old
                .get(focus.index as usize)
                .and_then(|place| controls.iter().position(|now| now == place))
                .map_or(focus.index, |index| index as u32),
            _ if changed.contains(&focus.row) => {
                self.landing(fact, false).index
            }
            // Another season was opened from elsewhere, not from these tabs.
            _ if focus.row == SEASONS && self.asked.is_none() => {
                fact.selected().unwrap_or(focus.index)
            }
            _ => focus.index,
        };
        self.focus = Some(CouchFocus {
            index: index.min(fact.count() - 1),
            ..focus
        });
    }

    fn step_direction(
        &mut self,
        direction: CouchDirection,
        effects: &mut Vec<CouchEffect>,
    ) {
        use CouchDirection as D;
        let Some((at, focus)) = self
            .focus
            .and_then(|focus| Some((self.position(focus.row)?, focus)))
        else {
            return;
        };
        let fact = &self.rows[at];
        let last = fact.count() - 1;
        let beside = |index| Some(CouchFocus { index, ..focus });
        let next = match direction {
            D::Left if fact.stacked() || focus.index == 0 => {
                effects.push(CouchEffect::LeaveToSidebar);
                None
            }
            D::Left => beside(focus.index - 1),
            D::Right if fact.stacked() || focus.index == last => None,
            D::Right => beside(focus.index + 1),
            D::Up if fact.stacked() && focus.index > 0 => {
                beside(focus.index - 1)
            }
            D::Down if fact.stacked() && focus.index < last => {
                beside(focus.index + 1)
            }
            D::Up => self.rows[..at]
                .iter()
                .rev()
                .find(|fact| fact.count() > 0)
                .map(|fact| self.landing(fact, true)),
            D::Down => self.rows[at + 1..]
                .iter()
                .find(|fact| fact.count() > 0)
                .map(|fact| self.landing(fact, false)),
        };
        if let Some(next) = next {
            self.land(next, effects);
        }
    }

    fn reveal(&self) -> CouchReveal {
        match self.focus.map(|focus| focus.row) {
            None | Some(CouchRow::Bar | CouchRow::Notices) => CouchReveal::Top,
            Some(SEASONS | EPISODES)
                if self.position(SEASONS).is_some()
                    && self.position(EPISODES).is_some() =>
            {
                CouchReveal::Rows {
                    first: SEASONS,
                    last: EPISODES,
                }
            }
            Some(row) => {
                // A title's opening suggestion belongs to the title. Only
                // a selected portrait followed by its own films forms a pair.
                for pair in self.rows.windows(2) {
                    if let [
                        first @ CouchRowFact::Section {
                            kind:
                                SectionKind::Cast
                                | SectionKind::GuestCast
                                | SectionKind::Crew,
                            ..
                        },
                        last @ CouchRowFact::Section {
                            kind: SectionKind::Recommendations,
                            ..
                        },
                    ] = pair
                        && first.selected().is_some()
                        && last.count() > 0
                        && (row == first.row() || row == last.row())
                    {
                        return CouchReveal::Rows {
                            first: first.row(),
                            last: last.row(),
                        };
                    }
                }
                CouchReveal::Rows {
                    first: row,
                    last: row,
                }
            }
        }
    }
}

impl Controller for CouchDetail {
    type Event = CouchEvent;
    type Effect = CouchEffect;
    type View = CouchView;

    fn step(
        &mut self,
        event: CouchEvent,
        _now: Now,
    ) -> Step<CouchView, CouchEffect> {
        let mut effects = Vec::new();
        match event {
            CouchEvent::Show { rows } => self.show(rows),
            CouchEvent::Move { direction } => {
                self.step_direction(direction, &mut effects)
            }
            CouchEvent::Focus { focus } => {
                if let Some(at) = self.position(focus.row) {
                    let index = focus.index.min(self.rows[at].count() - 1);
                    self.land(CouchFocus { index, ..focus }, &mut effects);
                }
            }
        }
        let view = CouchView {
            focus: self.focus,
            reveal: self.reveal(),
        };
        let changed = view != self.view;
        if changed {
            self.view = view;
            self.revision += 1;
        }
        Step {
            revision: self.revision,
            view: changed.then_some(view),
            effects,
            wake_at_us: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CouchDirection as D;

    const NOW: Now = Now {
        mono_us: 0,
        unix_ms: 0,
    };

    fn season(id: u128) -> Option<MediaKey> {
        Some(MediaKey(uuid::Uuid::from_u128(id)))
    }

    fn section(kind: SectionKind, count: u32) -> CouchRowFact {
        CouchRowFact::Section {
            kind,
            count,
            selected: None,
            subject: None,
        }
    }

    /// A series on its second season, with its third episode next.
    fn series(shown: u32, next: u32) -> Vec<CouchRowFact> {
        vec![
            CouchRowFact::Bar {
                controls: vec![
                    BarPlace::Primary,
                    BarPlace::StartOver,
                    BarPlace::Save,
                    BarPlace::Toggle,
                    BarPlace::More,
                ],
            },
            CouchRowFact::Notices { count: 0 },
            CouchRowFact::Section {
                kind: SectionKind::Seasons,
                count: 4,
                selected: Some(shown),
                subject: None,
            },
            CouchRowFact::Section {
                kind: SectionKind::Episodes,
                count: 8,
                selected: Some(next),
                subject: season(u128::from(shown)),
            },
            section(SectionKind::Cast, 12),
            section(SectionKind::Crew, 0),
            CouchRowFact::About { pages: 2 },
        ]
    }

    struct Page(CouchDetail, Vec<CouchEffect>);

    impl Page {
        fn new(rows: Vec<CouchRowFact>) -> Self {
            let mut page = Self(CouchDetail::new(), Vec::new());
            page.send(CouchEvent::Show { rows });
            page
        }
        fn send(&mut self, event: CouchEvent) -> (CouchRow, u32) {
            self.1 = self.0.step(event, NOW).effects;
            self.at()
        }
        fn go(&mut self, direction: D) -> (CouchRow, u32) {
            self.send(CouchEvent::Move { direction })
        }
        fn at(&self) -> (CouchRow, u32) {
            let focus = self.0.view().focus.unwrap();
            (focus.row, focus.index)
        }
    }

    const CAST: CouchRow = CouchRow::Section {
        kind: SectionKind::Cast,
    };

    #[test]
    fn only_a_chosen_credit_and_the_films_below_it_share_a_viewport() {
        use SectionKind::{Cast, Crew, GuestCast, Recommendations};
        let films = CouchRow::Section {
            kind: Recommendations,
        };
        for kind in [Cast, GuestCast, Crew] {
            let people = CouchRow::Section { kind };
            let credit = CouchRowFact::Section {
                kind,
                count: 6,
                selected: Some(3),
                subject: None,
            };
            let titles = CouchRowFact::Section {
                kind: Recommendations,
                count: 4,
                selected: Some(1),
                subject: None,
            };
            let mut page = Page::new(vec![titles.clone(), section(kind, 6)]);
            assert_eq!(
                page.0.view().reveal,
                CouchReveal::Rows {
                    first: films,
                    last: films
                }
            );
            assert_eq!(page.go(D::Down), (people, 0));
            assert_eq!(page.go(D::Right), (people, 1));
            page.go(D::Right);
            page.go(D::Right);
            page.send(CouchEvent::Show {
                rows: vec![credit, titles],
            });
            let both = CouchReveal::Rows {
                first: people,
                last: films,
            };
            assert_eq!(page.0.view().reveal, both);
            assert_eq!(page.go(D::Down), (films, 1));
            assert_eq!(page.0.view().reveal, both);
            assert_eq!(page.go(D::Up), (people, 3));
            assert_eq!(page.0.view().reveal, both);
        }
    }

    /// The remote reaches every row that holds something, once each and in
    /// order, and comes back the way it went, whatever the page has.
    #[test]
    fn down_visits_every_row_and_up_returns_to_play() {
        let all = series(1, 2);
        for missing in 0..=all.len() {
            let rows = all
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != missing)
                .map(|(_, row)| row.clone())
                .collect::<Vec<_>>();
            let expected = rows
                .iter()
                .filter(|row| row.count() > 0)
                .map(CouchRowFact::row)
                .collect::<Vec<_>>();
            let mut page = Page::new(rows);
            let mut down = vec![page.at().0];
            for _ in 0..20 {
                let row = page.go(D::Down).0;
                if down.last() != Some(&row) {
                    down.push(row);
                }
            }
            assert_eq!(down, expected);
            let mut up = vec![page.at().0];
            for _ in 0..20 {
                let row = page.go(D::Up).0;
                if up.last() != Some(&row) {
                    up.push(row);
                }
            }
            up.reverse();
            assert_eq!(up, expected);
        }
    }

    /// Down from Play lands on the season shown, moving along the tabs shows
    /// each season's episodes, and Down again lands on the one to watch next.
    #[test]
    fn season_tabs_follow_focus_and_keep_their_episodes() {
        let mut page = Page::new(series(1, 2));
        assert_eq!(page.at(), (CouchRow::Bar, 0));
        page.go(D::Right);
        assert_eq!(page.go(D::Down), (SEASONS, 1));
        assert!(page.1.is_empty(), "the season shown is not asked for again");

        assert_eq!(page.go(D::Right), (SEASONS, 2));
        assert_eq!(page.1, [CouchEffect::SelectSeason { index: 2 }]);
        // A refresh of the season still shown does not pull focus back.
        assert_eq!(
            page.send(CouchEvent::Show { rows: series(1, 2) }),
            (SEASONS, 2)
        );
        page.send(CouchEvent::Show { rows: series(2, 5) });
        assert_eq!(page.go(D::Down), (EPISODES, 5));
        page.go(D::Left);
        assert_eq!(page.go(D::Up), (SEASONS, 2));
        assert_eq!(
            page.go(D::Down),
            (EPISODES, 4),
            "the same season keeps the remote's place"
        );
        page.go(D::Up);
        page.go(D::Left);
        page.send(CouchEvent::Show { rows: series(1, 2) });
        assert_eq!(page.go(D::Down), (EPISODES, 2));
        // The tabs and the episodes they change stay on screen together.
        assert_eq!(
            page.0.view().reveal,
            CouchReveal::Rows {
                first: SEASONS,
                last: EPISODES
            }
        );
        page.go(D::Up);
        page.go(D::Up);
        assert_eq!(page.at(), (CouchRow::Bar, 1));
        assert_eq!(page.0.view().reveal, CouchReveal::Top);
    }

    /// Pressing a control can change the row it is in. Focus stays with the
    /// control, and a row that goes away hands focus to the one above.
    #[test]
    fn focus_stays_with_its_control_when_the_page_changes() {
        let mut page = Page::new(series(1, 2));
        for _ in 0..3 {
            page.go(D::Right);
        }
        let mut watched = series(1, 0);
        watched[0] = CouchRowFact::Bar {
            controls: vec![BarPlace::Primary, BarPlace::Save, BarPlace::Toggle],
        };
        assert_eq!(
            page.send(CouchEvent::Show {
                rows: watched.clone()
            }),
            (CouchRow::Bar, 2)
        );
        page.send(CouchEvent::Focus {
            focus: CouchFocus {
                row: CAST,
                index: 40,
            },
        });
        assert_eq!(page.at(), (CAST, 11));
        watched[4] = section(SectionKind::Cast, 0);
        assert_eq!(
            page.send(CouchEvent::Show { rows: watched }),
            (EPISODES, 0)
        );
    }

    /// Left walks to the first control and then to the sidebar; a synopsis
    /// longer than the screen is read a screenful at a time.
    #[test]
    fn left_reaches_the_sidebar_and_a_long_synopsis_can_be_read() {
        let mut page = Page::new(series(1, 2));
        page.go(D::Right);
        assert_eq!(page.go(D::Left), (CouchRow::Bar, 0));
        assert!(page.1.is_empty());
        assert_eq!(page.go(D::Left), (CouchRow::Bar, 0));
        assert_eq!(page.1, [CouchEffect::LeaveToSidebar]);

        for _ in 0..4 {
            page.go(D::Down);
        }
        assert_eq!(page.at(), (CouchRow::About, 0));
        assert_eq!(page.go(D::Down), (CouchRow::About, 1));
        assert_eq!(page.go(D::Down), (CouchRow::About, 1));
        assert_eq!(page.go(D::Up), (CouchRow::About, 0));
        assert_eq!(page.go(D::Up).0, CAST);
    }

    /// A row has one scroll position: none while the first screen shows it, its
    /// top when it is taller than the screen, and always enough to see the
    /// control that has focus.
    #[test]
    fn a_row_has_one_scroll_position_and_focus_is_always_on_screen() {
        let span = |top, bottom| CouchSpan { top, bottom };
        let top = CouchSpan::default();
        // The bar, and the seasons with their episodes, on the first screen.
        assert_eq!(scroll_to(top, span(190.0, 226.0), 540.0, 24.0), 0.0);
        let seasons = span(250.0, 500.0);
        assert_eq!(scroll_to(seasons, span(250.0, 284.0), 540.0, 24.0), 0.0);
        assert_eq!(scroll_to(seasons, span(294.0, 500.0), 540.0, 24.0), 0.0);
        let cast = span(520.0, 720.0);
        assert_eq!(scroll_to(cast, cast, 540.0, 24.0), 204.0);
        // At a very large text size the title alone fills the screen.
        assert_eq!(scroll_to(top, span(900.0, 1000.0), 540.0, 24.0), 484.0);
        let tall = span(1100.0, 2200.0);
        assert_eq!(scroll_to(tall, span(1100.0, 1200.0), 540.0, 24.0), 1076.0);
        assert_eq!(scroll_to(tall, span(1300.0, 2200.0), 540.0, 24.0), 1276.0);
    }
}
