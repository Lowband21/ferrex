//! What the search at the top finds, apart from settings.

use crate::{
    desk::{Desk, Message, Subject},
    libraries::Kind,
    page::{MENU, Page},
};
use uuid::Uuid;

/// Something that leads somewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Find {
    /// A page.
    Page(Page),
    /// A library with its name and what is in it.
    Library(Uuid, String, Kind),
    /// Somebody with an account.
    Person(Uuid, String),
    /// Films and series with these words that somebody watched.
    Watched(String),
    /// Lines of the log with these words.
    Lines(String),
}

impl Find {
    /// What to call it.
    pub fn name(&self) -> String {
        match self {
            Self::Page(page) => page.title().into(),
            Self::Library(_, name, _) | Self::Person(_, name) => name.clone(),
            Self::Watched(words) => {
                format!("\u{201c}{words}\u{201d} in what was watched")
            }
            Self::Lines(words) => format!("\u{201c}{words}\u{201d} in the log"),
        }
    }

    /// What it is.
    pub fn what(&self) -> &'static str {
        match self {
            Self::Page(_) => "Page",
            Self::Library(..) => "Library",
            Self::Person(..) => "Person",
            Self::Watched(_) => "Films and series, by title",
            Self::Lines(_) => "What the server wrote down",
        }
    }

    /// What leads there.
    pub fn message(&self) -> Message {
        match self {
            Self::Page(page) => Message::Open(*page),
            Self::Library(id, ..) => Message::Look(Subject::Library(*id)),
            Self::Person(id, _) => Message::Look(Subject::Account(*id)),
            Self::Watched(words) => Message::FindWatched(words.clone()),
            Self::Lines(words) => Message::FindLines(words.clone()),
        }
    }
}

impl Desk {
    /// The pages, libraries and people that fit the search.
    pub fn found(&self) -> Vec<Find> {
        let wanted = self.search.trim().to_lowercase();
        let fits = |name: &str| name.to_lowercase().contains(&wanted);
        let pages = MENU.iter().flat_map(|group| group.pages);
        let pages = pages.filter(|page| page.is_ready() && fits(page.title()));
        let mut found: Vec<_> = pages.copied().map(Find::Page).collect();
        let libraries = self.console.libraries.iter().flat_map(|all| &all.all);
        let libraries = libraries.filter(|one| fits(&one.name));
        found.extend(
            libraries
                .map(|one| Find::Library(one.id, one.name.clone(), one.kind)),
        );
        let people = self.console.people.iter().flat_map(|all| &all.accounts);
        let people =
            people.filter(|one| fits(&one.name) || fits(&one.username));
        found.extend(people.map(|one| Find::Person(one.id, one.name.clone())));
        found
    }

    /// Where else the same words can be looked for.
    pub fn elsewhere(&self) -> [Find; 2] {
        let words = self.search.trim();
        [Find::Watched(words.into()), Find::Lines(words.into())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ask::Ask,
        clock::Clock,
        desk::{Effect, Place, Tab},
    };

    fn paths(effects: &[Effect]) -> Vec<&str> {
        let asked = effects.iter().filter_map(|effect| match effect {
            Effect::Ask(request) => Some(request.path.as_str()),
            _ => None,
        });
        asked.collect()
    }

    #[test]
    fn a_name_leads_to_the_person_and_words_to_the_log() {
        let mut desk = Desk::new(Place::default());
        desk.update(Message::Tick(Clock::new(1_000_000, 0)));
        let effects = desk.update(Message::Search("an".into()));
        assert_eq!(paths(&effects), ["/api/v1/admin/people"], "who is there");
        assert_eq!(desk.update(Message::Search("ann".into())), []);
        let people = r#"{"data":{"roles":[],"libraries":[],"accounts":[{
            "id":"00000000-0000-0000-0000-000000000001","username":"anna",
            "name":"Anna","active":true,"you":true,"created_at":"",
            "seen_at":null,"roles":[],"libraries":null,"devices":[]}]}}"#;
        let people = Ok((200, people.to_owned()));
        desk.update(Message::Answered(Ask::People, people));
        let [anna]: [Find; 1] = desk.found().try_into().unwrap();
        assert_eq!((anna.name().as_str(), anna.what()), ("Anna", "Person"));
        desk.update(anna.message());
        assert_eq!((desk.page(), desk.search.as_str()), (Page::People, ""));

        desk.update(Message::Search(" Dune ".into()));
        let [watched, lines] = desk.elsewhere();
        let effects = desk.update(watched.message());
        assert_eq!((desk.page(), desk.tab), (Page::Activity, Tab::History));
        let asked = paths(&effects);
        assert!(asked.iter().any(|path| path.ends_with("?title=Dune")));
        let effects = desk.update(lines.message());
        assert_eq!((desk.page(), desk.find.as_str()), (Page::Log, "Dune"));
        let asked = paths(&effects);
        assert!(
            asked.iter().any(|path| path.contains("find=Dune")),
            "{asked:?}"
        );
    }
}
