//! Turn the response into a single tab order shared by pointer, keyboard and remote.
//! Navigation targets come only from the current response. Back stores requests,
//! never responses, so even an old stop on a trail gets the current permissions.
use super::*;
use std::ops::Range;

#[derive(Clone)]
pub(super) enum Command {
    Back,
    Close,
    Refresh,
    Search,
    Keyboard,
    Read(ConnectionRequest),
    Change(InterestUpdate),
    Open(ConnectionLink),
}

pub(super) enum Line {
    Buttons(Range<usize>),
    Heading(ConnectionKind, String, String),
    Item {
        title: String,
        subtitle: String,
        reasons: Vec<String>,
        art: Option<ConnectionLink>,
        buttons: Range<usize>,
    },
}

pub(super) struct Page {
    pub title: String,
    pub detail: String,
    pub notice: Option<String>,
    pub hint: Option<String>,
    pub lines: Vec<Line>,
    pub choices: Vec<(String, Command)>,
    pub coverage: String,
}
impl Page {
    pub fn empty() -> Self {
        Self {
            title: String::new(),
            detail: String::new(),
            notice: None,
            hint: None,
            lines: vec![],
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
        page.end_row(2);
        page
    }
    fn add(&mut self, actions: Vec<ConnectionAction>) {
        self.choices.extend(
            actions
                .into_iter()
                .map(|a| (a.label, Command::Read(a.request))),
        );
    }
    fn end_row(&mut self, start: usize) {
        if self.choices.len() > start {
            self.lines.push(Line::Buttons(start..self.choices.len()));
        }
    }
    pub fn new(response: ConnectionResponse, tv: bool) -> Self {
        let c = response.coverage;
        let mut page = Self {
            title: response.title,
            detail: response.detail,
            notice: response.notice,
            hint: response.search_hint,
            coverage: format!(
                "Credits in your library   ·   {}/{} films   ·   {}/{} series   ·   {}/{} episodes   ·   {} episodes with guest credits",
                c.movies_with_credits,
                c.movies,
                c.series_with_credits,
                c.series,
                c.episodes_with_credits,
                c.episodes,
                c.episodes_with_guests
            ),
            ..Self::empty()
        };
        if page.hint.is_some() {
            if tv {
                page.choices.push(("Keyboard".into(), Command::Keyboard));
            }
            page.choices.push(("Search".into(), Command::Search));
        }
        page.add(response.actions);
        page.end_row(2);
        for group in response.groups {
            page.lines.push(Line::Heading(
                group.kind,
                group.title,
                group.detail,
            ));
            let start = page.choices.len();
            page.add(group.actions);
            if let Some(change) = group.interest {
                let label = if change.follow {
                    "Follow this reason"
                } else {
                    "Unfollow"
                };
                page.choices.push((label.into(), Command::Change(change)));
            }
            page.end_row(start);
            for item in group.items {
                let start = page.choices.len();
                if let Some(link) = &item.open {
                    page.choices
                        .push(("Details".into(), Command::Open(link.clone())));
                }
                page.add(item.actions);
                page.lines.push(Line::Item {
                    title: item.title,
                    subtitle: item.subtitle,
                    reasons: item.reasons,
                    art: item.open,
                    buttons: start..page.choices.len(),
                });
            }
        }
        page
    }
}
