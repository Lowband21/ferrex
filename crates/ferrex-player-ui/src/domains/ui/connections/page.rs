//! Keep the server's actions intact. Only local presentation (a chapter or
//! a poster turn) can change without reading a new page.
use super::*;
use std::ops::Range;

#[derive(Clone)]
pub(super) enum Command {
    Back,
    Close,
    Refresh,
    More,
    Search,
    Keyboard,
    Section(usize),
    Turn,
    Read(ConnectionRequest),
    Change(InterestUpdate),
    Open(ConnectionLink),
}

pub(super) struct Card {
    pub title: String,
    pub subtitle: String,
    pub reasons: Vec<String>,
    pub evidence: Vec<ConnectionEvidence>,
    pub art: Option<ConnectionLink>,
    /// Buttons alongside the cover. The cover has its own target when it turns.
    pub front: Range<usize>,
    pub turn: Option<usize>,
    pub reverse: Range<usize>,
    pub work: bool,
    pub names_destination: bool,
}

pub(super) struct Section {
    pub kind: ConnectionKind,
    pub title: String,
    pub detail: String,
    pub selector: Option<usize>,
    pub cards: Vec<Card>,
    pub shared: Vec<ConnectionEvidence>,
    pub controls: Range<usize>,
}

pub(super) fn credit_heading<'a>(
    kind: ConnectionKind,
    detail: &str,
    title: &'a str,
) -> Option<(&'static str, &'a str)> {
    if kind == ConnectionKind::Similarity && detail == "Shared subject" {
        return Some(("Same subject", title));
    }
    if kind != ConnectionKind::Credits || detail != "Shared credit" {
        return None;
    }
    [
        (" · Director", "Also directed by"),
        (" · Cast", "Also in the cast"),
        (" · Writer", "Also written by"),
        (" · Screenplay", "Screenplay by"),
        (" · Editor", "Also edited by"),
        (" · Director of Photography", "Cinematography by"),
    ]
    .into_iter()
    .find_map(|(suffix, lead)| {
        let name = title.strip_suffix(suffix)?;
        (!name.is_empty()).then_some((lead, name))
    })
}

impl Section {
    /// Only condense the standard single-credit heading. Keep richer
    /// explanations, unfamiliar roles and non-credit evidence intact.
    pub fn credit_heading(&self) -> Option<(&'static str, &str)> {
        credit_heading(self.kind, &self.detail, &self.title)
    }

    pub fn columns(&self, wide: bool) -> usize {
        if wide
            && self.kind != ConnectionKind::Path
            && self.cards.len() > 1
            && self.cards.iter().all(|item| item.art.is_some())
        {
            2
        } else {
            1
        }
    }
}

pub(super) struct Page {
    /// An admitted response may contain no titles. Local errors never carry art.
    pub accepted: bool,
    pub title: String,
    pub detail: String,
    pub notice: Option<String>,
    pub profile: Option<ConnectionProfile>,
    pub hint: Option<String>,
    pub actions: Range<usize>,
    pub sections: Vec<Section>,
    pub choices: Vec<(String, Command)>,
    pub coverage: String,
}
impl Page {
    pub fn related(&self) -> bool {
        self.detail
            == "Choose a connection to explore, or bring a second title."
    }

    pub fn empty() -> Self {
        Self {
            accepted: false,
            title: String::new(),
            detail: String::new(),
            notice: None,
            profile: None,
            hint: None,
            actions: 2..2,
            sections: vec![],
            coverage: String::new(),
            choices: vec![
                ("Back".into(), Command::Back),
                ("Close".into(), Command::Close),
            ],
        }
    }
    pub fn failed(message: &str) -> Self {
        let mut page = Self::empty();
        page.title = "Connections unavailable".into();
        page.detail = message.into();
        page.choices.push(("Refresh".into(), Command::Refresh));
        page.actions = 2..3;
        page
    }
    /// Highlight a pick only when its entire trailing clue matches a
    /// supplied action. The title itself may contain middle dots.
    pub fn evidence_source<'a>(
        &self,
        card: &Card,
        reason: &'a str,
    ) -> Option<&'a str> {
        card.reverse.clone().find_map(|i| {
            let (label, command) = &self.choices[i];
            let Command::Read(query) = command else {
                return None;
            };
            if query.topic.is_none()
                || !matches!(query.other, Some(ConnectionNode::Work(_)))
                || label.is_empty()
            {
                return None;
            }
            reason
                .strip_suffix(label.as_str())?
                .strip_suffix(" · ")
                .filter(|s| !s.is_empty())
        })
    }

    fn add(&mut self, actions: Vec<ConnectionAction>) {
        self.choices.extend(actions.into_iter().map(|a| {
            let label = match a.label.as_str() {
                "Skip this reason" if a.request.filters.without.is_some() => {
                    "Exclude this connection".into()
                }
                "Restore skipped reason" => "Restore excluded titles".into(),
                _ => a.label,
            };
            (label, Command::Read(a.request))
        }));
    }

    pub fn new(response: ConnectionResponse, tv: bool) -> Self {
        let c = response.coverage;
        let mut counts = vec![];
        for (name, credited, total) in [
            (
                if c.movies == 1 { "film" } else { "films" },
                c.movies_with_credits,
                c.movies,
            ),
            ("series", c.series_with_credits, c.series),
            (
                if c.episodes == 1 {
                    "episode"
                } else {
                    "episodes"
                },
                c.episodes_with_credits,
                c.episodes,
            ),
        ] {
            if total > 0 {
                counts.push(format!("{credited}/{total} {name}"));
            }
        }
        if c.episodes > 0 {
            counts
                .push(format!("{} with guest credits", c.episodes_with_guests));
        }
        let mut page = Self {
            accepted: true,
            title: response.title,
            detail: response.detail,
            notice: response.notice,
            profile: response.profile,
            hint: response.search_hint,
            coverage: if counts.is_empty() {
                "No title credits available".to_owned()
            } else {
                format!(
                    "Credits in your library   ·   {}",
                    counts.join("   ·   ")
                )
            },
            ..Self::empty()
        };
        if page.hint.is_some() {
            if tv {
                page.choices.push(("Keyboard".into(), Command::Keyboard));
            }
            page.choices.push(("Search".into(), Command::Search));
        }
        if let Some(person) = &page.profile
            && let Some(request) = &person.about
        {
            page.choices
                .push(("About".into(), Command::Read(request.clone())));
        }
        page.add(response.actions);
        page.actions.end = page.choices.len();
        let indexed = response.groups.len() > 1
            && response.groups.iter().any(|g| !g.items.is_empty());
        for (section, group) in response.groups.into_iter().enumerate() {
            let selector = indexed.then(|| {
                let index = page.choices.len();
                page.choices
                    .push((group.title.clone(), Command::Section(section)));
                index
            });
            let mut cards = Vec::with_capacity(group.items.len());
            for item in group.items {
                let work = item.open.is_some()
                    || item.actions.iter().any(|a| {
                        matches!(a.request.other, Some(ConnectionNode::Work(_)))
                    });
                let start = page.choices.len();
                if let Some(link) = &item.open {
                    page.choices
                        .push(("Details".into(), Command::Open(link.clone())));
                }
                // A cast member, a search choice and a step along a credit path
                // expose their actions in place. A film can fan out on the reverse.
                let turn = if item.open.is_some()
                    && !item.actions.is_empty()
                    && group.kind != ConnectionKind::Path
                {
                    let turn = page.choices.len();
                    page.choices.push((item.title.clone(), Command::Turn));
                    Some(turn)
                } else {
                    None
                };
                // Name the destination only when this action starts with the
                // identical typed work. The transmitted request is untouched.
                let mut actions = item.actions;
                let mut names_destination = false;
                for action in &mut actions {
                    let next = &action.request;
                    if action.label == "Explore"
                        && next.view == ConnectionView::Explore
                        && next.other.is_none()
                        && next.topic.is_none()
                        && item.open.as_ref().is_some_and(|link| {
                            next.source == ConnectionNode::Work(link.media_id)
                        })
                    {
                        action.label = if item.title.is_empty() {
                            "Start from this title".into()
                        } else {
                            format!("Start from {}", item.title)
                        };
                        names_destination = true;
                    }
                }
                page.add(actions);
                let middle = turn.map_or(page.choices.len(), |i| i + 1);
                cards.push(Card {
                    title: item.title,
                    subtitle: item.subtitle,
                    // Full flat captions remain on the wire for older players.
                    // All of a film's jobs can be accounted for in the heading.
                    reasons: if group.shared.is_empty()
                        && item.evidence.is_empty()
                    {
                        item.reasons
                    } else {
                        Vec::new()
                    },
                    evidence: item.evidence,
                    art: item.open,
                    front: start..turn.unwrap_or(middle),
                    turn,
                    reverse: middle..page.choices.len(),
                    work,
                    names_destination,
                });
            }
            let start = page.choices.len();
            page.add(group.actions);
            if let Some(change) = group.interest {
                let label = if change.follow {
                    "Follow this connection"
                } else {
                    "Unfollow"
                };
                page.choices.push((label.into(), Command::Change(change)));
            }
            page.sections.push(Section {
                kind: group.kind,
                title: group.title,
                detail: group.detail,
                shared: group.shared,
                cards,
                selector,
                controls: start..page.choices.len(),
            });
        }
        page
    }
}

/// The two scroll regions share one tab order. Every entry here has a visible
/// control in this layout, so even a queued press cannot activate a hidden row.
#[derive(Default)]
pub(super) struct Navigation {
    pub index: Vec<usize>,
    pub rows: Vec<Vec<usize>>,
    return_to: Option<usize>,
}

impl Navigation {
    pub fn for_grid(items: usize, columns: usize, more: bool) -> Self {
        let mut nav = Self::default();
        let end = items + 2;
        for start in (2..end).step_by(columns) {
            nav.rows.push((start..(start + columns).min(end)).collect());
        }
        if more {
            nav.rows.push(vec![end]);
        }
        nav
    }

    pub fn for_panel(p: &Panel, wide: bool) -> Self {
        if p.loading {
            return Self::default();
        }
        let mut nav = Self {
            index: p.page.actions.clone().collect(),
            ..Self::default()
        };
        for (i, group) in p.page.sections.iter().enumerate() {
            if wide && let Some(selector) = group.selector {
                nav.index.push(selector);
                if i != p.trail.section {
                    continue;
                }
                nav.return_to = Some(selector);
            }
            for pair in group.cards.chunks(group.columns(wide)) {
                let front: Vec<_> = pair
                    .iter()
                    .flat_map(|item| {
                        item.turn.into_iter().chain(item.front.clone())
                    })
                    .collect();
                if !front.is_empty() {
                    nav.rows.push(front);
                }
                for item in pair {
                    if item.turn.is_some() && item.turn == p.turned {
                        nav.rows.push(item.reverse.clone().collect());
                    }
                }
            }
            if !group.controls.is_empty() {
                nav.rows.push(group.controls.clone().collect());
            }
        }
        nav
    }
    pub fn contains(&self, i: usize) -> bool {
        i < 2
            || self.index.contains(&i)
            || self.rows.iter().any(|r| r.contains(&i))
    }
    pub fn first_card(&self) -> Option<usize> {
        self.rows.first().and_then(|r| r.first()).copied()
    }
    pub fn first(&self) -> usize {
        self.index
            .first()
            .copied()
            .or_else(|| self.first_card())
            .unwrap_or(0)
    }
    pub fn tab(&self, at: usize, forward: bool) -> usize {
        let all: Vec<_> = (0..2)
            .chain(self.index.iter().copied())
            .chain(self.rows.iter().flatten().copied())
            .collect();
        let i = all.iter().position(|v| *v == at).unwrap_or(1);
        all[if forward {
            (i + 1) % all.len()
        } else {
            (i + all.len() - 1) % all.len()
        }]
    }

    pub fn step(
        &self,
        at: usize,
        direction: SpatialDirection,
        wide: bool,
    ) -> usize {
        use SpatialDirection::*;
        if at < 2 {
            return match direction {
                Left => 0,
                Right => 1,
                Down if wide && at == 1 => {
                    self.first_card().unwrap_or_else(|| self.first())
                }
                Down => self.first(),
                Up => at,
            };
        }
        if let Some(i) = self.index.iter().position(|v| *v == at) {
            return match direction {
                Up => i.checked_sub(1).map_or(0, |j| self.index[j]),
                Right if wide => self.first_card().unwrap_or(at),
                Down | Right => self
                    .index
                    .get(i + 1)
                    .copied()
                    .or_else(|| self.first_card())
                    .unwrap_or(at),
                Left => self.index[i.saturating_sub(1)],
            };
        }
        let Some((row, col)) =
            self.rows.iter().enumerate().find_map(|(i, r)| {
                r.iter().position(|v| *v == at).map(|j| (i, j))
            })
        else {
            return self.first();
        };
        let index = self.return_to.or_else(|| self.index.last().copied());
        let same_column = |r: &Vec<usize>| r[col.min(r.len() - 1)];
        match direction {
            Left if col > 0 => self.rows[row][col - 1],
            Left => index.unwrap_or(at),
            Right => self.rows[row].get(col + 1).copied().unwrap_or(at),
            Up if row > 0 => same_column(&self.rows[row - 1]),
            Up if wide => 1,
            Up => index.unwrap_or(0),
            Down => self.rows.get(row + 1).map_or(at, same_column),
        }
    }
}
