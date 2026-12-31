//! What somebody wants to share with a friend's server, as they write it.

use super::{About, shown};
use crate::{
    ask::{Ask, Method, Request, Trouble},
    clock::Clock,
    libraries::{Kind, Libraries, Library},
    shares::{
        Collection, Content, Limits, SHARE, SHARES, Share, TITLES, Title, Use,
        WantedShare,
    },
};
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// A field to fill in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Blank {
    /// What to call the share here.
    Name,
    /// What this server is called there.
    OwnName,
    /// How many streams may run at once.
    Streams,
    /// How many people may watch.
    Viewers,
    /// The last day.
    LastDay,
}

impl Blank {
    /// Whether it takes a number.
    pub fn is_number(self) -> bool {
        matches!(self, Self::Streams | Self::Viewers)
    }

    /// Its name for the keyboard and for screen readers.
    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "share-name",
            Self::OwnName => "share-own-name",
            Self::Streams => "share-streams",
            Self::Viewers => "share-viewers",
            Self::LastDay => "share-last-day",
        }
    }
}

/// How to ask for something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    /// What.
    pub blank: Blank,
    /// The words above the field.
    pub name: &'static str,
    /// What stands in it while it is empty.
    pub example: &'static str,
    /// What helps to fill it in.
    pub help: &'static str,
}

const ASKS: [Asked; 5] = [
    Asked {
        blank: Blank::Name,
        name: "Name",
        example: "Ben and his family",
        help: "What you call the share here",
    },
    Asked {
        blank: Blank::OwnName,
        name: "Name of this server",
        example: "",
        help: "The other owner sees it in your invitation",
    },
    Asked {
        blank: Blank::Streams,
        name: "Most streams at once",
        example: "",
        help: "All of them together, whoever watches there",
    },
    Asked {
        blank: Blank::Viewers,
        name: "Most people",
        example: "Any number",
        help: "So many different people there may watch",
    },
    Asked {
        blank: Blank::LastDay,
        name: "Last day",
        example: "Without an end",
        help: "Such as 2027-01-31",
    },
];

/// The words above the largest picture to choose.
pub const PICTURE: &str = "Largest picture";
/// The words above whole libraries.
pub const LIBRARIES: &str = "Whole libraries";
/// What it means to choose one.
pub const WHOLE: &str = "With everything in them, now and later. Private \
                         libraries cannot be shared.";
/// The words above collections.
pub const COLLECTIONS: &str = "Collections";
/// What it means to choose one.
pub const LATER: &str = "With whatever somebody puts into them later.";
/// The words above single titles.
pub const SINGLES: &str = "Single titles";
/// What they are good for.
pub const APART: &str = "They count more than all of the above, so you can \
                         share one title of a library, or leave one out.";
/// How one of them can stand in a share.
pub const STATES: [(bool, &str); 2] = [(true, "Shared"), (false, "Left out")];
/// What to say if no title has the words that somebody typed.
pub const NOTHING: &str = "Nothing here has these words in its name.";

/// Something that changes a [`Draft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Something was typed into a field.
    Text(Blank, String),
    /// The largest picture.
    Height(Option<u32>),
    /// Whether a whole library is in it.
    Library(Uuid, bool),
    /// Whether a collection is in it.
    Collection(Uuid, bool),
    /// Something was typed into the search for a title.
    Find(String),
    /// Puts a title in it or leaves it out, whatever the libraries and the
    /// collections say.
    Single(Title, bool),
    /// Leaves a title to those again.
    Forget(Uuid),
}

/// What is written so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Written {
    texts: BTreeMap<Blank, String>,
    height: Option<u32>,
    libraries: BTreeSet<Uuid>,
    collections: BTreeSet<Uuid>,
    singles: Vec<(Title, bool)>,
}

/// A share as somebody writes it, a new one or one that is there.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// The share, unless it is a new one.
    pub id: Option<Uuid>,
    now: Written,
    /// What this began with.
    began: Written,
    find: String,
    found: Option<Vec<Title>>,
    /// The search that has no answer yet.
    waits: Option<u64>,
    /// Why it was not saved.
    pub wrong: Option<String>,
    /// Whether it is on its way to the server.
    pub sending: bool,
    number: u64,
    /// The invitation, once it is made. Nobody can see it again.
    pub link: Option<String>,
}

/// An invitation is as good as a key.
impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("id", &self.id)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

impl Draft {
    /// A new one. Nobody has typed what this server is called.
    pub(crate) fn new(own_name: &str) -> Self {
        let mut now = Written::default();
        now.texts.insert(Blank::OwnName, own_name.to_owned());
        now.texts.insert(Blank::Streams, "2".into());
        Self {
            began: now.clone(),
            now,
            ..Self::default()
        }
    }

    /// One that is there.
    pub(crate) fn of(share: &Share, used: &Use, clock: &Clock) -> Self {
        let limits = &share.limits;
        let day = limits.ends_at.as_ref().and_then(|at| clock.day_until(at));
        let texts = BTreeMap::from([
            (Blank::Name, share.name.clone()),
            (Blank::OwnName, share.own_name.clone()),
            (Blank::Streams, limits.streams.to_string()),
            (
                Blank::Viewers,
                limits
                    .viewers
                    .map(|some| some.to_string())
                    .unwrap_or_default(),
            ),
            (
                Blank::LastDay,
                day.map(|day| day.to_string()).unwrap_or_default(),
            ),
        ]);
        let singles = used.singles();
        let now = Written {
            texts,
            height: limits.max_height,
            libraries: used.content.libraries.iter().copied().collect(),
            collections: used.content.collections.iter().copied().collect(),
            singles: singles.map(|(one, is_in)| (one.clone(), is_in)).collect(),
        };
        Self {
            id: Some(share.id),
            began: now.clone(),
            now,
            ..Self::default()
        }
    }

    /// A new one that allows the same as another that is over.
    pub(crate) fn again(share: &Share, used: &Use, clock: &Clock) -> Self {
        let mut draft = Self::of(share, used, clock);
        // Its last day may have passed.
        draft.now.texts.remove(&Blank::LastDay);
        Self {
            id: None,
            began: draft.now.clone(),
            ..draft
        }
    }

    /// The words above it.
    pub fn title(&self) -> String {
        match self.id {
            Some(_) => format!("Change {}", self.began.text(Blank::Name)),
            None => shown::ADD.into(),
        }
    }

    /// The words on the button that saves it.
    pub fn saves(&self) -> &'static str {
        match self.id {
            Some(_) => "Save",
            None => "Make an invitation",
        }
    }

    /// What to fill in. This server keeps the name that it has there.
    pub fn asks(&self) -> impl Iterator<Item = &'static Asked> {
        let is_new = self.id.is_none();
        let all = ASKS.iter();
        all.filter(move |one| is_new || one.blank != Blank::OwnName)
    }

    /// What stands in a field.
    pub fn text(&self, blank: Blank) -> &str {
        self.now.text(blank)
    }

    /// The largest pictures to choose from.
    pub fn heights(&self) -> Vec<(Option<u32>, String)> {
        let mut all = shown::HEIGHTS.to_vec();
        if !all.contains(&self.now.height) {
            all.push(self.now.height);
            all.sort_unstable();
        }
        all.into_iter()
            .map(|one| (one, shown::height(one)))
            .collect()
    }

    /// The largest picture that is chosen.
    pub fn height(&self) -> Option<u32> {
        self.now.height
    }

    /// The libraries to choose from, each with whether it is in it.
    pub fn libraries<'a>(
        &'a self,
        all: Option<&'a Libraries>,
    ) -> impl Iterator<Item = (&'a Library, bool)> {
        let all = all.into_iter().flat_map(|known| &known.all);
        let fit = all.filter(|one| {
            !one.recordings && matches!(one.kind, Kind::Films | Kind::Series)
        });
        fit.map(|one| (one, self.now.libraries.contains(&one.id)))
    }

    /// Collections, each with whether it is in it.
    pub fn collections<'a>(
        &'a self,
        all: &'a [Collection],
    ) -> impl Iterator<Item = (&'a Collection, bool)> {
        let chosen = &self.now.collections;
        all.iter().map(|one| (one, chosen.contains(&one.id)))
    }

    /// Single titles, each with whether it is in it.
    pub fn singles(&self) -> &[(Title, bool)] {
        &self.now.singles
    }

    /// What stands in the search for a title.
    pub fn find(&self) -> &str {
        &self.find
    }

    /// Whether titles are on their way.
    pub fn is_searching(&self) -> bool {
        self.waits.is_some()
    }

    /// Whether no title has the words that somebody searched for.
    pub fn finds_nothing(&self) -> bool {
        self.found.as_ref().is_some_and(Vec::is_empty)
    }

    /// What was found and is not chosen yet: each title, the word for what
    /// somebody can do with it, and whether it is in the share then.
    pub fn found(&self) -> impl Iterator<Item = (&Title, &'static str, bool)> {
        let Written {
            libraries,
            collections,
            singles,
            ..
        } = &self.now;
        let all = self.found.iter().flatten();
        let free = all.filter(move |title| {
            !singles.iter().any(|(one, _)| one.id == title.id)
        });
        free.map(move |title| {
            if libraries.contains(&title.library) {
                (title, "Leave it out", false)
            } else if collections.is_empty() {
                (title, "Share it too", true)
            } else {
                // Nobody can see here whether it is in one of those.
                (title, "Share it, or leave it out", true)
            }
        })
    }

    /// What nobody has saved yet, if anything was typed or chosen.
    pub(crate) fn unsaved(&self) -> Option<String> {
        (self.now != self.began).then(|| match self.id {
            Some(_) => {
                let name = self.began.text(Blank::Name);
                format!("What you changed about {name}")
            }
            None => "The new share".into(),
        })
    }

    /// Takes in what somebody typed or chose. While it is being saved it
    /// takes nothing, because the form closes after that.
    pub(crate) fn edit(&mut self, edit: Edit) {
        if self.sending {
            return;
        }
        self.wrong = None;
        let put = |set: &mut BTreeSet<Uuid>, id, on| {
            if on {
                set.insert(id)
            } else {
                set.remove(&id)
            };
        };
        let singles = &mut self.now.singles;
        match edit {
            Edit::Text(blank, text) => {
                self.now.texts.insert(blank, text);
            }
            Edit::Height(height) => self.now.height = height,
            Edit::Library(id, on) => put(&mut self.now.libraries, id, on),
            Edit::Collection(id, on) => {
                put(&mut self.now.collections, id, on);
            }
            Edit::Find(words) => self.find = words,
            Edit::Single(title, is_in) => {
                let mut all = singles.iter_mut();
                match all.find(|(one, _)| one.id == title.id) {
                    Some(known) => known.1 = is_in,
                    None => singles.push((title, is_in)),
                }
            }
            Edit::Forget(id) => singles.retain(|(one, _)| one.id != id),
        }
    }

    /// Looks for titles of this server, under a number that tells the answer
    /// from others.
    pub(crate) fn search(&mut self, number: u64) -> Option<Request> {
        let words = self.find.trim();
        if words.is_empty() {
            return None;
        }
        self.waits = Some(number);
        Some(Request {
            ask: Ask::Share(number, About::Titles),
            method: Method::Get,
            path: format!("{TITLES}?for={}", crate::escape(words)),
            body: None,
        })
    }

    pub(crate) fn hear_titles(
        &mut self,
        number: u64,
        titles: Result<Vec<Title>, Trouble>,
    ) {
        if self.waits != Some(number) {
            return;
        }
        self.waits = None;
        match titles {
            Ok(titles) => self.found = Some(titles),
            Err(trouble) => self.wrong = Some(trouble.message),
        }
    }

    /// Sends it to the server under this number, or says what is missing.
    pub(crate) fn save(
        &mut self,
        number: u64,
        clock: &Clock,
    ) -> Option<Request> {
        if self.sending {
            return None;
        }
        let wanted = self.wanted(clock);
        self.wrong = wanted.as_ref().err().map(|why| (*why).to_owned());
        let body = serde_json::to_string(&wanted.ok()?).ok();
        (self.number, self.sending) = (number, true);
        let (method, path) = match self.id {
            None => (Method::Post, SHARES.to_owned()),
            Some(id) => (Method::Put, SHARE.replace("{id}", &id.to_string())),
        };
        Some(Request {
            ask: Ask::Share(number, About::Form),
            method,
            path,
            body,
        })
    }

    /// Whether an answer is about what was sent last.
    pub(crate) fn expects(&self, number: u64) -> bool {
        self.sending && self.number == number
    }

    /// The server does not take it, and says why.
    pub(crate) fn refused(&mut self, trouble: Trouble) {
        self.sending = false;
        self.wrong = Some(trouble.message);
    }

    /// The server has made an invitation.
    pub(crate) fn invited(&mut self, link: String) {
        self.sending = false;
        self.link = Some(link);
    }

    /// Whether it has an invitation that nobody may have yet, or gets one.
    pub(crate) fn has_link(&self) -> bool {
        self.link.is_some() || self.id.is_none() && self.sending
    }

    fn wanted(&self, clock: &Clock) -> Result<WantedShare, &'static str> {
        let text = |blank| self.text(blank).trim();
        let number = |blank| text(blank).parse::<u32>().ok();
        let number = |blank| number(blank).filter(|some| *some > 0);
        let (name, own_name) = (text(Blank::Name), text(Blank::OwnName));
        if name.is_empty() {
            return Err("Give it a name");
        }
        if own_name.is_empty() {
            return Err("Say what this server is called");
        }
        let streams = number(Blank::Streams);
        let streams = streams.ok_or("Allow at least one stream at once")?;
        let viewers = number(Blank::Viewers);
        if viewers.is_none() && !text(Blank::Viewers).is_empty() {
            return Err("Enter a number of people, or leave that empty");
        }
        let day = NaiveDate::parse_from_str(text(Blank::LastDay), "%Y-%m-%d");
        let ends_at = day.ok().and_then(|day| clock.end_of(day));
        if ends_at.is_none() && !text(Blank::LastDay).is_empty() {
            return Err(
                "Enter the last day like 2027-01-31, or leave it empty",
            );
        }
        let Written {
            libraries,
            collections,
            singles,
            ..
        } = &self.now;
        let has_whole = !libraries.is_empty() || !collections.is_empty();
        if !has_whole && !singles.iter().any(|(_, is_in)| *is_in) {
            return Err("Choose what to share");
        }
        let of = |series| {
            let all =
                singles.iter().filter(move |(one, _)| one.series == series);
            all.map(|(one, is_in)| (one.id, *is_in)).collect()
        };
        Ok(WantedShare {
            name: name.to_owned(),
            own_name: own_name.to_owned(),
            limits: Limits {
                streams,
                viewers,
                max_height: self.now.height,
                ends_at,
            },
            content: Content {
                libraries: libraries.iter().copied().collect(),
                collections: collections.iter().copied().collect(),
                films: of(false),
                series: of(true),
            },
        })
    }
}

impl Written {
    fn text(&self, blank: Blank) -> &str {
        self.texts.get(&blank).map_or("", String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    fn clock() -> Clock {
        Clock::new(sample::NOW, 60)
    }

    fn typed(draft: &mut Draft, texts: &[(Blank, &str)]) {
        for (blank, text) in texts {
            draft.edit(Edit::Text(*blank, (*text).into()));
        }
    }

    fn sent(request: &Request) -> WantedShare {
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
    }

    #[test]
    fn recording_libraries_are_never_offered_for_sharing() {
        let draft = Draft::new("attic");
        let mut all = sample::libraries();
        assert!(draft.libraries(Some(&all)).count() > 0);
        for library in &mut all.all {
            library.recordings = true;
        }
        assert_eq!(draft.libraries(Some(&all)).count(), 0);
    }

    #[test]
    fn a_share_says_what_it_needs() {
        let mut draft = Draft::new("attic");
        assert_eq!(draft.unsaved(), None);
        let films = sample::libraries().all[1].id;
        for (edit, wrong) in [
            (Edit::Find(String::new()), "Give it a name"),
            (
                Edit::Text(Blank::Name, "Ben".into()),
                "Choose what to share",
            ),
            (
                Edit::Text(Blank::Streams, "0".into()),
                "Allow at least one stream at once",
            ),
        ] {
            draft.edit(edit);
            assert_eq!(draft.save(1, &clock()), None);
            assert_eq!(draft.wrong.as_deref(), Some(wrong));
        }
        typed(
            &mut draft,
            &[(Blank::Streams, "1"), (Blank::LastDay, "soon")],
        );
        draft.edit(Edit::Library(films, true));
        assert_eq!(draft.save(1, &clock()), None);
        typed(&mut draft, &[(Blank::LastDay, "2027-01-31")]);
        let save = draft.save(1, &clock()).unwrap();
        assert_eq!((save.method, &*save.path), (Method::Post, SHARES));
        let wanted = sent(&save);
        assert_eq!((&*wanted.name, &*wanted.own_name), ("Ben", "attic"));
        assert_eq!(wanted.content.libraries, [films]);
        let ends = wanted.limits.ends_at.as_deref();
        assert_eq!(ends, Some("2027-01-31T23:00:00Z"), "midnight here");

        // The invitation is there for the only time, and nobody logs it.
        assert!(draft.has_link(), "it is on its way");
        draft.invited("ferrex://share/v1/c2VjcmV0".into());
        assert!(draft.has_link() && !format!("{draft:?}").contains("c2Vj"));
    }

    #[test]
    fn a_share_keeps_what_nobody_changes() {
        let (one, used) = (sample::shares().remove(0), sample::used());
        let mut draft = Draft::of(&one, &used, &clock());
        assert_eq!(draft.unsaved(), None);
        assert!(draft.asks().all(|asked| asked.blank != Blank::OwnName));
        let mut same = draft.clone();
        let save = same.save(1, &clock()).unwrap();
        assert_eq!(save.method, Method::Put);
        assert!(save.path.ends_with(&one.id.to_string()));
        let wanted = sent(&save);
        assert_eq!((wanted.limits, wanted.content), (one.limits, used.content));

        // What can be done with a title depends on its library.
        assert_eq!(draft.search(2), None, "nobody typed anything");
        draft.edit(Edit::Find("he & at".into()));
        let search = draft.search(2).unwrap();
        assert!(search.path.ends_with("?for=he%20%26%20at"));
        draft.hear_titles(1, Ok(Vec::new()));
        assert!(!draft.finds_nothing(), "that was about other words");
        draft.hear_titles(2, Ok(sample::shared_titles()));
        let words = |draft: &Draft| {
            let all = draft.found().map(|(_, word, _)| word);
            all.collect::<Vec<_>>()
        };
        // One could be in a collection that is shared.
        let either = "Share it, or leave it out";
        assert_eq!(words(&draft), ["Leave it out", either]);
        let [heat, heated]: [Title; 2] =
            sample::shared_titles().try_into().unwrap();
        draft.edit(Edit::Single(heat.clone(), false));
        draft.edit(Edit::Single(heated.clone(), true));
        draft.edit(Edit::Single(heated.clone(), false));
        assert_eq!(draft.found().count(), 0, "both are chosen");
        assert!(!draft.finds_nothing());
        let chosen = &draft.singles()[used.titles.len()..];
        assert_eq!(chosen, [(heat.clone(), false), (heated.clone(), false)]);
        draft.edit(Edit::Forget(heat.id));
        draft.edit(Edit::Forget(heated.id));
        assert_eq!(draft.unsaved(), None, "it is as it was");
        let all = sample::collections();
        draft.edit(Edit::Collection(all[0].id, false));
        assert_eq!(words(&draft), ["Leave it out", "Share it too"]);
        draft.edit(Edit::Collection(all[0].id, true));
        let chosen = draft.collections(&all).map(|(_, on)| on);
        assert_eq!(chosen.collect::<Vec<_>>(), [true, false]);
        draft.edit(Edit::Collection(all[1].id, true));
        let save = draft.save(3, &clock()).unwrap();
        let both = [all[0].id, all[1].id];
        assert_eq!(sent(&save).content.collections, both);
    }
}
