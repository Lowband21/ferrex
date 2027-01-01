//! Everything that waits in Review, group by group: files, and titles of
//! sources.

use super::{Desk, Message, Tab};
use crate::{
    clock::count,
    review::{Group, unclear},
};
use uuid::Uuid;

/// A group of what waits.
#[derive(Debug, Clone)]
pub struct Stack {
    /// What it is called.
    pub name: &'static str,
    /// How much is in it.
    pub count: u64,
    /// Whether it is the open one.
    pub on: bool,
    /// Whether somebody has to do something about the open one.
    pub warns: bool,
    /// What opens it.
    pub open: Message,
}

impl Desk {
    /// The groups of Review. Titles of sources are one of them, as soon as
    /// there is a source.
    pub fn stacks(&self) -> Vec<Stack> {
        let (review, sources) = (&self.console.review, &self.console.sources);
        let is_of_sources = review.is_of_sources();
        let known = review.known().into_iter().flat_map(|all| &all.groups);
        let known = known.filter(|one| one.group != Group::Unknown);
        let mut all: Vec<_> = known
            .map(|one| {
                let on = !is_of_sources && review.group() == one.group;
                Stack {
                    name: one.group.title(),
                    count: one.count,
                    on,
                    warns: on && one.count > 0 && one.group != Group::Decided,
                    open: Message::ReviewGroup(one.group),
                }
            })
            .collect();
        let open = Message::Unclear(None, None);
        let mut of = sources.all.iter().flatten();
        if of.any(|one| !one.waits()) && self.may(&open) {
            let count = sources.unclear();
            let decided = Group::Decided.title();
            let place = all.iter().position(|one| one.name == decided);
            all.insert(
                place.unwrap_or(all.len()),
                Stack {
                    name: unclear::TITLE,
                    count,
                    on: is_of_sources,
                    warns: is_of_sources && count > 0,
                    open,
                },
            );
        }
        all
    }

    /// What stands beside the heading above them: `42 to look at`.
    pub fn waits_in_review(&self) -> String {
        let known = self.console.review.known();
        match self.console.sources.unclear() {
            0 => known.map(|all| all.summary()).unwrap_or_default(),
            some => {
                let files = known.map_or(0, |all| all.open());
                format!("{} to look at", count(files + some))
            }
        }
    }

    /// The sources with titles that wait, to look at those of one alone.
    /// There is nothing to choose if they are all of the same one.
    pub fn waiting_sources(&self) -> Vec<(Option<Uuid>, String)> {
        let open = self.console.review.source();
        let all = self.console.sources.all.iter().flatten();
        let all = all.filter(|one| {
            let has_some = one.titles.unclear() > 0 && !one.waits();
            has_some || open == Some(one.id)
        });
        let all: Vec<_> =
            all.map(|one| (Some(one.id), one.name.clone())).collect();
        if all.len() < 2 {
            return Vec::new();
        }
        let every = (None, "All sources".to_owned());
        std::iter::once(every).chain(all).collect()
    }

    /// The source of the title that somebody looks at in Review: `Open North
    /// TV`, and what does that.
    pub fn opens_source(&self) -> Option<(String, Message)> {
        let id = self.console.review.source_of_it()?;
        let one = self.console.sources.source(id)?;
        let open = Message::OpenSource(id, Tab::Sources);
        self.may(&open)
            .then(|| (format!("Open {}", one.name), open))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ask::Ask,
        desk::tests::{desk, ok},
        origins::Origin,
        page::Page,
        sample,
    };

    #[test]
    fn titles_of_sources_wait_beside_files() {
        let mut desk = desk();
        for news in sample::news() {
            desk.update(news);
        }
        let effects = desk.update(Message::Open(Page::Review));
        sample::settle(&mut desk, effects);
        let names = |desk: &Desk| {
            let all = desk.stacks().into_iter();
            all.map(|one| one.name).collect::<Vec<_>>()
        };
        let all = [
            "Not matched",
            "Could be wrong",
            "Cannot be read",
            "Details missing",
            "From sources",
            "Decided",
        ];
        assert_eq!(names(&desk), all);
        assert_eq!(desk.waits_in_review(), "42 to look at");
        assert!(desk.stacks()[0].on && !desk.stacks()[4].on);
        assert!(desk.waiting_sources().is_empty(), "there is only one");

        let effects = desk.update(desk.stacks()[4].open.clone());
        sample::settle(&mut desk, effects);
        let open = &desk.stacks()[4];
        assert!(open.on && open.warns && !desk.stacks()[0].on);
        assert_eq!(open.count, 23);
        let (name, _) = desk.opens_source().unwrap();
        assert_eq!(name, "Open North TV");

        // Those of one source alone, as soon as there are others.
        let mut sources = sample::origins();
        sources[2].titles.films_unclear = 2;
        desk.update(Message::Answered(Ask::Sources, ok(&sources)));
        let choices = desk.waiting_sources().into_iter();
        let choices: Vec<_> = choices.map(|(_, name)| name).collect();
        assert_eq!(choices, ["All sources", "North TV", "Old account"]);

        // Nobody without a source reads about them.
        let none: [Origin; 0] = [];
        desk.update(Message::Answered(Ask::Sources, ok(&none)));
        assert!(!names(&desk).contains(&"From sources"));
    }
}
