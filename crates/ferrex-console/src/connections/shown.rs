//! What a console says about connections.

use super::{
    By, Connections, Folder, Heard, Key, Program, Sight, Target, Used, Wish,
    draft::Way,
};
use crate::{
    Facts, Mood, capital,
    clock::{Clock, many},
    desk::Message,
    libraries::Kind,
    page::Tab,
};
use serde::{Deserialize, Serialize};

/// What kind of connection it is. Each has a tab of its own.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// Programs that bring films and series.
    Program,
    /// Where messages go.
    Target,
    /// Keys of other programs.
    Key,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

impl Part {
    /// All of them, in the order of their tabs.
    pub const ALL: [Self; 3] = [Self::Program, Self::Target, Self::Key];

    /// The tab that shows them.
    pub fn tab(self) -> Tab {
        match self {
            Self::Program => Tab::Programs,
            Self::Target => Tab::Messages,
            Self::Key | Self::Unknown => Tab::Keys,
        }
    }

    /// What a tab shows, if it shows connections.
    pub fn on(tab: Tab) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.tab() == tab)
    }

    /// What there could be, while there is nothing.
    pub fn title(self) -> &'static str {
        match self {
            Self::Program => "Programs that bring films and series",
            Self::Target => "Messages to you",
            Self::Key => "Keys for other programs",
            Self::Unknown => "Unknown",
        }
    }

    /// Its sign in the Lucide set.
    pub fn sign(self) -> &'static str {
        match self {
            Self::Program | Self::Unknown => "plug",
            Self::Target => "bell",
            Self::Key => "key-round",
        }
    }

    /// What it is good for.
    pub fn purpose(self) -> &'static str {
        match self {
            Self::Program => "What they bring is in the library within seconds",
            Self::Target => {
                "Your phone or mailbox hears of trouble while nobody looks \
                 here"
            }
            Self::Key => {
                "A dashboard or a script uses the server without an account"
            }
            Self::Unknown => "Update this app to see what it is",
        }
    }

    /// The same, and what else somebody who has none yet should know.
    pub fn invites(self) -> String {
        let more = match self {
            Self::Program => {
                ". Any program will do that can say which file or folder is \
                 new. Ferrex enters itself in many of them if it gets their \
                 API key"
            }
            Self::Key => {
                ". A program that brings films or series needs no key from \
                 here. Connect it under Programs"
            }
            Self::Target | Self::Unknown => "",
        };
        format!("{}{more}.", self.purpose())
    }

    /// The words on the button that adds one.
    pub fn add(self) -> &'static str {
        match self {
            Self::Program => "Connect one",
            Self::Target => "Add a place",
            Self::Key | Self::Unknown => "Make a key",
        }
    }

    /// The words on the button that finds out whether one works. A key does
    /// what it does, and whoever wants another one makes another one.
    pub fn tries(self) -> Option<&'static str> {
        match self {
            Self::Program => Some("Try"),
            Self::Target => Some("Send a test"),
            Self::Key | Self::Unknown => None,
        }
    }
}

/// One connection in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its id.
    pub id: String,
    /// What people call it.
    pub name: String,
    /// Its sign in the Lucide set, which both kinds of console draw from.
    pub sign: &'static str,
    /// How it is, in a line.
    pub status: String,
    /// Whether that is as it should be.
    pub mood: Mood,
    /// When it was heard of or used last.
    pub last: String,
    /// What that was.
    pub what: String,
}

impl Connections {
    /// `Messages go to 2 places`.
    pub fn summary(&self, part: Part) -> String {
        match part {
            Part::Program => {
                let one = "program is connected";
                many(self.programs.len() as u64, one, "programs are connected")
            }
            Part::Target => {
                let places = self.targets.len() as u64;
                format!("Messages go to {}", many(places, "place", "places"))
            }
            Part::Key | Part::Unknown => {
                let one = "key for another program";
                many(self.keys.len() as u64, one, "keys for other programs")
            }
        }
    }

    /// Everything of one kind.
    pub fn rows(&self, part: Part, clock: &Clock) -> Vec<Row> {
        match part {
            Part::Program => {
                self.programs.iter().map(|one| one.row(clock)).collect()
            }
            Part::Target => {
                self.targets.iter().map(|one| one.row(clock)).collect()
            }
            Part::Key => self.keys.iter().map(|one| one.row(clock)).collect(),
            Part::Unknown => Vec::new(),
        }
    }

    /// The program with this id.
    pub fn program(&self, id: &str) -> Option<&Program> {
        self.programs.iter().find(|one| one.id == id)
    }

    /// The place for messages with this id.
    pub fn target(&self, id: &str) -> Option<&Target> {
        self.targets.iter().find(|one| one.id == id)
    }

    /// The key with this id.
    pub fn key(&self, id: &str) -> Option<&Key> {
        self.keys.iter().find(|one| one.id == id)
    }

    /// What helps to find out whether one works, with the words for it.
    pub fn tries(
        &self,
        part: Part,
        id: &str,
    ) -> Option<(&'static str, Message)> {
        let one = self.program(id).filter(|_| part == Part::Program);
        if one.is_some_and(Program::is_by_hand) {
            // Nobody can ask it for a message. Its address may be lost.
            return Some(("New address", Message::Renew(id.to_owned())));
        }
        Some((part.tries()?, Message::Try(part, id.to_owned())))
    }

    /// What one of them is called.
    pub fn name(&self, part: Part, id: &str) -> Option<&str> {
        Some(match part {
            Part::Program => self.program(id)?.name.as_str(),
            Part::Target => self.target(id)?.name.as_str(),
            Part::Key | Part::Unknown => self.key(id)?.name.as_str(),
        })
    }

    /// Where all of it lies.
    pub fn note(&self) -> String {
        format!("All of it lies in {}. You may edit that file", self.file)
    }

    /// The one that was not there before.
    pub(crate) fn newest(
        &self,
        part: Part,
        before: Option<&Self>,
    ) -> Option<String> {
        let ids = |all: &Self| -> Vec<String> {
            match part {
                Part::Program => {
                    all.programs.iter().map(|one| one.id.clone()).collect()
                }
                Part::Target => {
                    all.targets.iter().map(|one| one.id.clone()).collect()
                }
                Part::Key | Part::Unknown => Vec::new(),
            }
        };
        let before = before.map(&ids).unwrap_or_default();
        ids(self).into_iter().find(|id| !before.contains(id))
    }
}

/// When something was last, and what it was, or that it never was.
fn last(
    clock: &Clock,
    at: Option<&String>,
    what: &str,
    never: &str,
) -> (String, String) {
    match at {
        Some(at) => (capital(&clock.ago(at)), what.to_owned()),
        None => (never.to_owned(), String::new()),
    }
}

impl Program {
    fn row(&self, clock: &Clock) -> Row {
        let (status, mood) = self.status();
        let heard = self.heard_at.as_ref();
        let (last, what) = last(clock, heard, "last news", "No news yet");
        let (id, name) = (self.id.clone(), self.name.clone());
        let sign = match self.brings[..] {
            [Kind::Films] => "film",
            [Kind::Series] => "tv",
            _ => Part::Program.sign(),
        };
        Row {
            id,
            name,
            sign,
            status,
            mood,
            last,
            what,
        }
    }

    /// How it is, in a line.
    pub fn status(&self) -> (String, Mood) {
        if let Some(problem) = &self.problem {
            return (problem.clone(), Mood::Wrong);
        }
        let matters = |folder: &&Folder| match folder.here.as_deref() {
            // Somebody left it out.
            Some(here) => !here.trim().is_empty(),
            // A script may also tell of what is none of Ferrex's business.
            None => !self.is_by_hand(),
        };
        let states = self.folders.iter().filter(matters).map(Folder::status);
        let mut lost = states.filter(|(_, mood)| *mood == Mood::Wrong);
        if let Some((words, mood)) = lost.next() {
            return (words, mood);
        }
        let known = self.folders.iter().filter(matters).count() + self.hidden;
        let words = match known {
            _ if self.is_by_hand() && self.heard_at.is_none() => {
                "Waits for its first message".into()
            }
            0 if self.is_by_hand() && self.brings.is_empty() => {
                "Nothing found yet".into()
            }
            0 if !self.is_by_hand() && !self.folders.is_empty() => {
                "Its folders stay out of Ferrex".into()
            }
            0 => format!("Brings {}", self.brings()),
            some => {
                let folders = many(some as u64, "folder", "folders");
                format!("Brings {} from {folders}", self.brings())
            }
        };
        (words, Mood::Quiet)
    }

    /// What it puts into the library.
    fn brings(&self) -> &'static str {
        match self.brings[..] {
            [Kind::Films] => "films",
            [Kind::Series] => "episodes",
            _ => "titles",
        }
    }

    /// Why it does not work and what to do, if that is so.
    pub fn trouble(&self) -> Option<(&'static str, String)> {
        let problem = self.problem.as_ref()?;
        let what = self.brings();
        let detail = format!(
            "{problem}. Until then, only the regular scans find new {what}."
        );
        Some(("The connection does not work", detail))
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let way = if self.is_by_hand() {
            Way::Hand
        } else {
            Way::Ferrex
        };
        let heard = self.heard_at.as_ref();
        let none = match way {
            Way::Ferrex => "None yet. The next download brings some",
            Way::Hand => {
                "None yet. Have it send a test. If that does not arrive, the \
                 program does not find Ferrex at the address above"
            }
        };
        let heard = heard.map_or(none.into(), |at| capital(&clock.ago(at)));
        let mut facts = vec![("Set up", way.title().to_owned())];
        if let Some(version) = &self.version {
            facts.push(("Version", version.clone()));
        }
        if way == Way::Ferrex {
            facts.push(("Address", self.address.clone()));
        }
        if !self.reach.is_empty() {
            facts.push(("Finds us at", self.reach.clone()));
        }
        facts.push(("Last news", heard));
        if let Some(Heard { title, found }) = &self.heard_of {
            let about = match found {
                true => title.clone(),
                false => format!("{title}, which is not there yet"),
            };
            facts.push(("About", capital(&about)));
        }
        facts
    }
}

impl Sight {
    /// What a look has found.
    pub fn title(&self) -> String {
        format!("{} {} answers", self.name, self.version)
    }
}

impl Folder {
    /// What stands in the empty field for its path.
    pub const EXAMPLE: &str = "Its path in Ferrex";

    /// Says why so many more are not listed.
    pub fn hidden(folders: usize) -> Option<String> {
        match folders {
            0 => None,
            1 => Some(
                "One more belongs to a library that you may not see".into(),
            ),
            some => Some(format!(
                "{some} more belong to libraries that you may not see"
            )),
        }
    }

    /// What it is here, in a line.
    pub fn status(&self) -> (String, Mood) {
        match (&self.here, &self.library) {
            (None, _) => {
                let there = &self.there;
                let words = format!("Nobody knows what {there} is called here");
                (words, Mood::Wrong)
            }
            (Some(here), _) if here.trim().is_empty() => {
                ("Stays out of Ferrex".into(), Mood::Quiet)
            }
            (Some(here), Some(library)) => {
                (format!("{here} in {library}"), Mood::Quiet)
            }
            (Some(here), None) => {
                (format!("{here} is in no library"), Mood::Wrong)
            }
        }
    }

    /// Where it belongs, below the field in which its path stands.
    pub fn belongs(&self) -> (String, Mood) {
        match (&self.here, &self.library) {
            (None, _) => {
                let words = "Ferrex did not find it. Enter the path that \
                             this folder has in its library, such as \
                             /media/films";
                (words.into(), Mood::Wrong)
            }
            (Some(here), _) if here.trim().is_empty() => self.status(),
            (Some(_), Some(library)) => (format!("In {library}"), Mood::Quiet),
            (Some(_), None) => {
                let words = "In no library. Enter the path as Ferrex knows \
                             it, or add a library with it once this is saved";
                (words.into(), Mood::Wrong)
            }
        }
    }

    /// Whether it gets nowhere yet, so that somebody may want to leave it
    /// out.
    pub fn is_lost(&self) -> bool {
        self.belongs().1 == Mood::Wrong
    }

    /// What helps if a folder of this program does not get anywhere, with the
    /// word for it.
    pub fn help(&self, of: &Program) -> Option<(&'static str, Message)> {
        let Some(here) = &self.here else {
            let change = Message::Reconnect(Part::Program, of.id.clone());
            return Some(("Enter it", change));
        };
        if self.library.is_some() || here.trim().is_empty() {
            return None;
        }
        let kind = of.brings.first().copied().unwrap_or_default();
        Some(("Add a library", Message::FillLibrary(kind, here.clone())))
    }
}

impl Target {
    fn row(&self, clock: &Clock) -> Row {
        let (status, mood) = self.status();
        let at = self.arrived_at.as_ref();
        let (last, what) = last(clock, at, "last message", "No message yet");
        let (id, name) = (self.id.clone(), self.name.clone());
        let sign = self.by.sign();
        Row {
            id,
            name,
            sign,
            status,
            mood,
            last,
            what,
        }
    }

    /// How it is, in a line.
    pub fn status(&self) -> (String, Mood) {
        match &self.problem {
            Some(problem) => (problem.clone(), Mood::Wrong),
            None => {
                let hears = hears(&self.wants);
                (
                    format!("{}. Hears of {hears}", self.by.title()),
                    Mood::Quiet,
                )
            }
        }
    }

    /// Why nothing arrives there and what happens now, if that is so.
    pub fn trouble(&self) -> Option<(&'static str, String)> {
        let problem = self.problem.as_ref()?;
        let next = match self.waiting {
            0 => "Send a test once it is corrected.".to_owned(),
            some => format!(
                "Ferrex keeps {} for a day and goes on trying.",
                many(some as u64, "message", "messages")
            ),
        };
        Some(("Messages do not arrive", format!("{problem}. {next}")))
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let at = self.arrived_at.as_ref();
        let at = at.map_or("None yet".into(), |at| capital(&clock.ago(at)));
        let mut facts = vec![
            ("Through", self.by.title().to_owned()),
            ("Address", self.address.clone()),
        ];
        if !self.user.is_empty() {
            facts.push(("Signs in as", self.user.clone()));
        }
        if !self.to.is_empty() {
            facts.push(("Goes to", self.to.join(", ")));
        }
        facts.push(("Hears of", capital(&hears(&self.wants))));
        facts.push(("Last message", at));
        facts
    }
}

/// `trouble, its end and new titles`.
fn hears(wants: &[Wish]) -> String {
    if Wish::ALL.iter().all(|wish| wants.contains(wish)) {
        return "everything".into();
    }
    // Whoever hears of all trouble also hears of backups.
    let trouble = wants.contains(&Wish::Needs);
    let words = wants.iter().filter_map(|wish| match wish {
        Wish::Needs => Some("trouble"),
        Wish::Well => Some("its end"),
        Wish::Backup if trouble => None,
        Wish::Backup => Some("backups that fail"),
        Wish::Device => Some("new devices"),
        Wish::Titles => Some("new titles"),
        Wish::Unknown => None,
    });
    let words: Vec<_> = words.collect();
    match words.as_slice() {
        [] => "nothing".into(),
        [one] => (*one).into(),
        [some @ .., last] => format!("{} and {last}", some.join(", ")),
    }
}

impl By {
    /// Its sign in the Lucide set.
    pub fn sign(self) -> &'static str {
        match self {
            Self::Ntfy | Self::Unknown => "bell",
            Self::Discord => "message-square",
            Self::Email => "mail",
            Self::Webhook => "webhook",
        }
    }
}

impl Key {
    fn row(&self, clock: &Clock) -> Row {
        let (status, mood) = self.status(clock);
        let used = self.used.as_ref();
        let from = used.and_then(|used| used.from.as_deref());
        let what =
            from.map_or("last use".into(), |from| format!("from {from}"));
        let at = used.map(|used| &used.at);
        let (last, what) = last(clock, at, &what, "Never used");
        let (id, name) = (self.id.clone(), self.name.clone());
        let sign = Part::Key.sign();
        Row {
            id,
            name,
            sign,
            status,
            mood,
            last,
            what,
        }
    }

    /// How it is, in a line.
    pub fn status(&self, clock: &Clock) -> (String, Mood) {
        match &self.problem {
            Some(problem) => (problem.clone(), Mood::Wrong),
            None => {
                let opens = self.may.title();
                (format!("{opens}. {}", self.made(clock)), Mood::Quiet)
            }
        }
    }

    /// `Made by Anna, 3 November 2026`.
    fn made(&self, clock: &Clock) -> String {
        let at = self.made_at.as_ref().map(|at| clock.say(at));
        match (&self.made_by, at) {
            (Some(by), Some(at)) => format!("Made by {by}, {at}"),
            (Some(by), None) => format!("Made by {by}"),
            (None, Some(at)) => format!("Made {at}"),
            (None, None) => "Written into the file by hand".into(),
        }
    }

    /// Why it does not work and what to do, if that is so.
    pub fn trouble(&self) -> Option<(&'static str, String)> {
        let problem = self.problem.as_ref()?;
        let detail = format!(
            "{problem}. Make a new key for the program and revoke this one."
        );
        Some(("The key does not work any more", detail))
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let mut facts = vec![
            ("Opens", self.may.title().to_owned()),
            ("Made", self.made(clock)),
        ];
        if let super::May::Music(library) = self.may {
            facts.push(("Music library ID", library.to_string()));
            facts.push(("Key ID", self.id.clone()));
        }
        let Some(Used { at, from, by }) = &self.used else {
            facts.push(("Used", "Never".into()));
            return facts;
        };
        facts.push(("Last used", capital(&clock.ago(at))));
        if let Some(from) = from {
            facts.push(("From", from.clone()));
        }
        if let Some(by) = by {
            facts.push(("By", by.clone()));
        }
        facts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    /// Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
    fn clock() -> Clock {
        Clock::new(sample::NOW, 60)
    }

    #[test]
    fn a_folder_says_what_is_missing() {
        let folder = |here: Option<&str>, library: Option<&str>| Folder {
            there: "/movies".into(),
            here: here.map(str::to_owned),
            library: library.map(str::to_owned),
        };
        let all = sample::connections();
        let help = |one: &Folder| one.help(&all.programs[0]);
        let known = folder(Some("/srv/films"), Some("Films"));
        assert_eq!(known.status(), ("/srv/films in Films".into(), Mood::Quiet));
        assert!(help(&known).is_none() && !known.is_lost());
        let lost = folder(None, None);
        let words = "Nobody knows what /movies is called here";
        assert_eq!(lost.status(), (words.into(), Mood::Wrong));
        assert!(matches!(help(&lost), Some((_, Message::Reconnect(..)))));
        assert!(lost.is_lost());
        let alone = folder(Some("/srv/uhd"), None);
        assert_eq!(alone.status().1, Mood::Wrong);
        assert!(alone.is_lost(), "a wrong path helps nobody either");
        let Some((_, Message::FillLibrary(kind, path))) = help(&alone) else {
            panic!("nothing helps")
        };
        assert_eq!((kind, path.as_str()), (Kind::Films, "/srv/uhd"));
        let out = folder(Some(""), None);
        assert_eq!(out.status(), ("Stays out of Ferrex".into(), Mood::Quiet));
        assert!(help(&out).is_none() && !out.is_lost());

        let mut finder = all.programs[0].clone();
        assert_eq!((finder.folders.len(), finder.hidden), (2, 0));
        finder.hidden = 1;
        assert_eq!(finder.status().0, "Brings films from 3 folders");
        // Nothing comes from a folder that somebody left out.
        finder.hidden = 0;
        finder.folders[1] = out.clone();
        assert_eq!(finder.status().0, "Brings films from 1 folder");
        finder.folders[0] = out;
        assert_eq!(finder.status().0, "Its folders stay out of Ferrex");
    }

    #[test]
    fn a_program_that_somebody_set_up_by_hand_waits_for_its_first_message() {
        let all = sample::connections();
        let mut recorder = all.programs[2].clone();
        let quiet = |words: &str| (words.to_owned(), Mood::Quiet);
        let about = |one: &Program| one.facts(&clock()).pop().unwrap().1;
        assert_eq!(recorder.status(), quiet("Brings titles from 1 folder"));
        assert_eq!(about(&recorder), "Stalker (1979)");
        // Its messages may name folders that are none of Ferrex's business.
        let lost = Folder {
            there: "/music".into(),
            here: None,
            library: None,
        };
        recorder.folders.push(lost.clone());
        let heard = Heard {
            title: "News (2026)".into(),
            found: false,
        };
        recorder.heard_of = Some(heard);
        assert_eq!(recorder.status(), quiet("Brings titles from 1 folder"));
        assert!(lost.help(&recorder).is_some(), "it still can be entered");
        let words = "News (2026), which is not there yet";
        assert_eq!(about(&recorder), words);
        // Until something is found, nobody knows what it brings.
        recorder.folders.clear();
        assert_eq!(recorder.status(), quiet("Brings titles"));
        recorder.brings.clear();
        assert_eq!(recorder.status(), quiet("Nothing found yet"));
        recorder.heard_at = None;
        recorder.heard_of = None;
        assert_eq!(recorder.status(), quiet("Waits for its first message"));
        assert!(about(&recorder).contains("at the address above"));

        // Nobody can ask it whether it works.
        let tries = |part, id: &str| all.tries(part, id).map(|(word, _)| word);
        assert_eq!(tries(Part::Program, &recorder.id), Some("New address"));
        let finder = &all.programs[0].id;
        assert_eq!(tries(Part::Program, finder), Some("Try"));
        assert_eq!(tries(Part::Key, &all.keys[0].id), None);
    }

    #[test]
    fn a_place_says_what_it_hears_of_in_few_words() {
        use Wish::{Backup, Needs, Titles, Well};
        assert_eq!(hears(&Wish::ALL), "everything");
        assert_eq!(hears(&[]), "nothing");
        assert_eq!(hears(&[Titles]), "new titles");
        let some = hears(&[Needs, Well, Backup, Titles]);
        assert_eq!(some, "trouble, its end and new titles");
    }

    #[test]
    fn every_connection_says_how_it_is_and_when_it_was_last_heard_of() {
        let all = sample::connections();
        let said = |part: Part| {
            let rows = all.rows(part, &clock()).into_iter();
            rows.map(|row| (row.name, row.mood, row.last))
                .collect::<Vec<_>>()
        };
        let quiet = |name: &str, last: &str| {
            (name.to_owned(), Mood::Quiet, last.to_owned())
        };
        let wrong = |name: &str, last: &str| {
            (name.to_owned(), Mood::Wrong, last.to_owned())
        };
        let programs = [
            quiet("Film finder", "13 minutes ago"),
            wrong("Series finder", "No news yet"),
            quiet("TV recorder", "2 days ago"),
        ];
        assert_eq!(said(Part::Program), programs);
        assert_eq!(said(Part::Target)[1].1, Mood::Wrong);
        assert_eq!(said(Part::Key)[0], quiet("Homepage", "Just now"));
        for key in &all.keys {
            assert_eq!(key.trouble().is_some(), key.problem.is_some());
        }
    }
}
