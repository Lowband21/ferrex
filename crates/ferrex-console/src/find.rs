//! What the search at the top finds, apart from settings.

use crate::{
    access::Access,
    desk::{Desk, Message, Subject},
    libraries::Kind,
    log,
    page::Page,
    people, viewing,
};
use ferrex_settings::wire::SETTINGS;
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

/// What somebody finds with the search, as in `Find a setting or person`.
pub(crate) fn looks_for(access: &Access) -> String {
    let all = [
        ("setting", SETTINGS),
        ("person", people::PEOPLE),
        ("title", viewing::HISTORY),
        ("log line", log::LOG),
    ];
    let some = all.into_iter().filter(|(_, route)| access.reads(route));
    let mut some: Vec<_> = some.map(|(name, _)| name).collect();
    let last = some.pop().unwrap_or("page");
    match some.join(", ").as_str() {
        "" => format!("Find a {last}"),
        some => format!("Find a {some} or {last}"),
    }
}

impl Desk {
    /// The pages, libraries and people that fit the search.
    pub fn found(&self) -> Vec<Find> {
        let wanted = self.search.trim().to_lowercase();
        let fits = |name: &str| name.to_lowercase().contains(&wanted);
        let pages = self.console.access.menu().flat_map(|(_, pages)| pages);
        let pages = pages.filter(|page| fits(page.title()));
        let mut found: Vec<_> = pages.map(Find::Page).collect();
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

    /// What to try when nothing has the name that somebody looks for.
    pub fn finds_nothing(&self) -> &'static str {
        if self.console.access.reads(SETTINGS) {
            "Try one word of what it does, or the name of a variable."
        } else {
            "Try fewer letters."
        }
    }

    /// Where else the same words can be looked for.
    pub fn elsewhere(&self) -> Vec<Find> {
        let words = self.search.trim();
        let all = [Find::Watched(words.into()), Find::Lines(words.into())];
        let all = all.into_iter();
        all.filter(|find| self.may(&find.message())).collect()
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
    fn the_search_says_what_it_finds() {
        for (rights, words) in [
            (&["users:read"][..], "Find a person"),
            (&["libraries:scan"], "Find a page"),
            (
                &["server:read_settings", "server:read_logs"],
                "Find a setting, title or log line",
            ),
        ] {
            let access = Access::new(false, rights.iter().copied());
            assert_eq!(looks_for(&access), words);
        }
    }

    #[test]
    fn a_name_leads_to_the_person_and_words_to_the_log() {
        let mut desk = Desk::new(Place::default(), Access::all());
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
        let [watched, lines]: [Find; 2] = desk.elsewhere().try_into().unwrap();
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
