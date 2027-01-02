//! What the search at the top finds, apart from settings.

use crate::{
    access::Access,
    connections::Part,
    desk::{Desk, Message, Subject},
    libraries::Kind,
    log,
    page::{Page, Tab},
    people, viewing,
};
use ferrex_settings::wire::SETTINGS;
use uuid::Uuid;

/// Something that leads somewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Find {
    /// A page.
    Page(Page),
    /// Recording storage and television sources under Libraries.
    Broadcast,
    /// A library with its name and what is in it.
    Library(Uuid, String, Kind),
    /// Somebody with an account.
    Person(Uuid, String),
    /// Something that is connected, with its kind, its id and its name.
    Connection(Part, String, String),
    /// A source with its name.
    Source(Uuid, String),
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
            Self::Broadcast => Tab::Broadcast.title().into(),
            Self::Library(_, name, _)
            | Self::Person(_, name)
            | Self::Connection(_, _, name)
            | Self::Source(_, name) => name.clone(),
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
            Self::Broadcast => "Setup in Libraries",
            Self::Library(..) => "Library",
            Self::Person(..) => "Person",
            Self::Connection(Part::Program, ..) => "Connected program",
            Self::Connection(Part::Target, ..) => "Place for messages",
            Self::Connection(..) => "Key of a program",
            Self::Source(..) => "Source",
            Self::Watched(_) => "Films and series, by title",
            Self::Lines(_) => "What the server wrote down",
        }
    }

    /// What leads there.
    pub fn message(&self) -> Message {
        match self {
            Self::Page(page) => Message::Open(*page),
            Self::Broadcast => Message::OpenBroadcast,
            Self::Library(id, ..) => Message::Look(Subject::Library(*id)),
            Self::Person(id, _) => Message::Look(Subject::Account(*id)),
            Self::Connection(part, id, _) => {
                Message::Look(Subject::Connection(*part, id.clone()))
            }
            Self::Source(id, _) => Message::OpenSource(*id, Tab::Sources),
            Self::Watched(words) => Message::FindWatched(words.clone()),
            Self::Lines(words) => Message::FindLines(words.clone()),
        }
    }
}

/// What somebody looks for who does not know the title of a page. Names of
/// what is connected are found as well, but only once it is.
fn also_about(page: Page) -> &'static [&'static str] {
    match page {
        Page::PlaybackMarkers => &[
            "check chapters",
            "analyze library",
            "intro detection",
            "skip opening",
            "end credits",
            "post-credit scenes",
            "extra scenes",
        ],
        Page::Connections => &[
            "programs",
            "downloads",
            "imports",
            "webhooks",
            "API keys",
            "notifications",
            "ntfy",
            "Discord",
            "email",
        ],
        Page::Sources => &[
            "providers",
            "Xtream Codes",
            "IPTV",
            "video on demand",
            "catalogue",
            "friends",
            "sharing",
            "invitations",
        ],
        _ => &[],
    }
}

// Live TV has its own access check and lives one level below the menu.
// An Xtream account can supply both a catalogue and live channels.
const BROADCAST: &[&str] = &[
    "live television",
    "DVR",
    "recordings",
    "recording storage",
    "tuners",
    "programme guide",
    "EPG",
    "IPTV",
    "playlist",
    "M3U8",
    "XMLTV",
    "HDHomeRun",
    "Xtream Codes",
    "Dispatcharr",
    "timeshift",
];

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
    /// The pages, libraries, people, connections and sources that fit the
    /// search.
    pub fn found(&self) -> Vec<Find> {
        let wanted = self.search.trim().to_lowercase();
        let fits = |name: &str| name.to_lowercase().contains(&wanted);
        let pages = self.console.access.menu().flat_map(|(_, pages)| pages);
        let about = |page: &Page| also_about(*page).iter().any(|&it| fits(it));
        let pages = pages.filter(|page| fits(page.title()) || about(page));
        let mut found: Vec<_> = pages.map(Find::Page).collect();
        if !wanted.is_empty()
            && self.may(&Message::OpenBroadcast)
            && (fits(Tab::Broadcast.title())
                || BROADCAST.iter().any(|s| fits(s)))
        {
            found.push(Find::Broadcast);
        }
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
        let clock = self.console.clock();
        let connected = self.console.connections.iter().flat_map(|all| {
            Part::ALL.into_iter().flat_map(move |part| {
                let rows = all.rows(part, clock).into_iter();
                rows.map(move |one| Find::Connection(part, one.id, one.name))
            })
        });
        found.extend(connected.filter(|one| fits(&one.name())));
        let sources = self.console.sources.all.iter().flatten();
        let sources = sources.filter(|one| fits(&one.name));
        found.extend(sources.map(|one| Find::Source(one.id, one.name.clone())));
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
        sample,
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
    fn a_page_is_found_by_what_nobody_has_connected_yet() {
        let mut desk = Desk::new(Place::default(), Access::all());
        for words in ["download", "webhook", "Discord", "api key"] {
            desk.update(Message::Search(words.into()));
            let page = Find::Page(Page::Connections);
            assert_eq!(desk.found(), [page], "{words}");
        }
    }

    #[test]
    fn marker_search_follows_the_same_access_as_the_menu() {
        let mut desk = Desk::new(
            Place::default(),
            Access::new(false, ["libraries:update"]),
        );
        for words in ["markers", "intro", "chapters", "credits", "scenes"] {
            desk.update(Message::Search(words.into()));
            assert_eq!(desk.found(), [Find::Page(Page::PlaybackMarkers)]);
        }
        let mut desk =
            Desk::new(Place::default(), Access::new(false, ["libraries:scan"]));
        desk.update(Message::Search("intro".into()));
        assert!(desk.found().is_empty());
    }

    #[test]
    fn live_tv_opens_its_own_tab_and_only_for_an_administrator() {
        let mut desk = Desk::new(Place::default(), Access::all());
        desk.update(Message::Open(Page::Sources));
        for words in ["IPTV", "Xtream"] {
            desk.update(Message::Search(words.into()));
            assert_eq!(
                desk.found(),
                [Find::Page(Page::Sources), Find::Broadcast]
            );
        }
        for words in ["Live TV", "HDHomeRun", "M3U", "XMLTV", " dVr "] {
            let effects = desk.update(Message::Search(words.into()));
            assert!(!paths(&effects).contains(&crate::broadcast::SETUP));
            assert_eq!(desk.found(), [Find::Broadcast], "{words}");
        }
        let effects = desk.update(Find::Broadcast.message());
        assert_eq!((desk.page(), desk.tab), (Page::Libraries, Tab::Broadcast));
        assert!(desk.search.is_empty());
        assert!(paths(&effects).contains(&crate::broadcast::SETUP));

        let limited =
            Access::new(false, ["libraries:scan", "server:read_settings"]);
        let mut desk = Desk::new(Place::default(), limited);
        desk.update(Message::Search("DVR".into()));
        assert!(desk.found().is_empty());
        assert!(!desk.may(&Message::OpenBroadcast));
        assert_eq!(desk.update(Message::OpenBroadcast), []);
        assert_ne!(desk.tab, Tab::Broadcast);
    }

    #[test]
    fn a_source_is_found_by_its_name_and_by_what_it_is() {
        let mut desk = Desk::new(Place::default(), Access::all());
        let all = Ok((200, sample::answer(&sample::origins())));
        desk.update(Message::Answered(Ask::Sources, all));
        desk.update(Message::Search("provider".into()));
        assert_eq!(desk.found(), [Find::Page(Page::Sources)]);
        desk.update(Message::Search("north".into()));
        let [north]: [Find; 1] = desk.found().try_into().unwrap();
        desk.update(north.message());
        assert_eq!((desk.page(), desk.tab), (Page::Sources, Tab::Sources));
        let open = desk.console.sources.open().unwrap();
        assert_eq!(open.id, sample::origins()[0].id);
    }

    #[test]
    fn a_name_leads_to_the_person_and_words_to_the_log() {
        let mut desk = Desk::new(Place::default(), Access::all());
        desk.update(Message::Tick(Clock::new(1_000_000, 0)));
        let effects = desk.update(Message::Search("an".into()));
        // The sources are known, because the menu counts their titles.
        let all = ["people", "connections"];
        let all = all.map(|one| format!("/api/v1/admin/{one}"));
        assert_eq!(paths(&effects), all, "who and what is there");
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
