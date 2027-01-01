//! What somebody wants to share with a friend's server, as they write it.

use super::{
    About,
    shown::{self, verb},
};
use crate::{
    Mood,
    ask::{Ask, Method, Request, Trouble},
    capital,
    clock::{Clock, count},
    libraries::size,
    shares::{
        Collection, Content, Limits, Plan, SHARE, SHARES, Seen, Share, TITLES,
        Title, Use, WantedShare,
    },
    sources::{
        rules::Bar,
        shown::{films, kind, number, series, titles},
    },
};
use chrono::{NaiveDate, TimeDelta};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// A field to fill in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Blank {
    /// Who it is for.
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
    /// What the number counts, behind the field.
    pub unit: &'static str,
}

/// Who it is for.
pub const WHO: Asked = Asked {
    blank: Blank::Name,
    name: "For",
    example: "A name you know them by",
    help: "",
    unit: "",
};
/// How many streams may run at once.
pub const STREAMS: Asked = Asked {
    blank: Blank::Streams,
    name: "Streams at once",
    example: "",
    help: "All of them together. Your files go out over your connection as \
           they are.",
    unit: "",
};
/// How many people may watch.
pub const PEOPLE: Asked = Asked {
    blank: Blank::Viewers,
    name: "People",
    example: "Any number",
    help: "",
    unit: "at most",
};
/// The last day, if there is one.
pub const LAST_DAY: Asked = Asked {
    blank: Blank::LastDay,
    name: "Last day",
    example: "2027-01-31",
    help: "Year, month and day, such as 2027-01-31",
    unit: "",
};
/// What this server is called there. It keeps that name.
pub const OWN_NAME: Asked = Asked {
    blank: Blank::OwnName,
    name: "Name of this server",
    example: "",
    help: "They see it in the invitation",
    unit: "",
};
/// The words above the largest picture to choose.
pub const PICTURE: &str = "Picture";
/// The words above how long it lasts, and the two ways for that.
pub const UNTIL: &str = "Until";
/// Whether it ends by itself.
pub const ENDS: [(bool, &str); 2] = [(false, "You end it"), (true, "A day")];
/// What stands in the search for single titles.
pub const SINGLE: &str = "Add or leave out a title";
/// What to say if no title has the words that somebody typed.
pub const NOTHING: &str = "Nothing here has these words in its name.";

/// The largest pictures to choose from.
const HEIGHTS: [Option<u32>; 3] = [None, Some(1_080), Some(720)];
/// So many days are in a month, until somebody says it better.
const MONTH: i64 = 30;

/// Something that changes a [`Draft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Something was typed into a field.
    Text(Blank, String),
    /// The largest picture.
    Height(Option<u32>),
    /// Whether it ends on a day.
    Ends(bool),
    /// Whether a whole library is in it.
    Library(Uuid, bool),
    /// Whether a collection is in it.
    Collection(Uuid, bool),
    /// Something was typed into the search for a title.
    Find(String),
    /// Puts a title in it or leaves it out, whatever the libraries and the
    /// collections say.
    Single(Title, bool),
}

/// A library that can be shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shelf {
    pub(super) id: Uuid,
    pub(super) name: String,
    pub(super) series: bool,
    /// How many titles have a file here, how many only play from elsewhere,
    /// and what the files take. An older server does not tell.
    pub(super) told: Option<[i64; 3]>,
}

/// What this server has to share, as far as anybody knows.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ground<'a> {
    pub(super) shelves: &'a [Shelf],
    pub(super) collections: &'a [Collection],
}

impl Ground<'_> {
    fn name(&self, library: Uuid) -> &str {
        let shelf = self.shelves.iter().find(|one| one.id == library);
        shelf.map_or("another library", |one| one.name.as_str())
    }
}

/// Something that somebody can share, or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Give<K> {
    /// What it is.
    pub key: K,
    /// What it is called.
    pub name: String,
    /// How much it is, or where it is.
    pub note: String,
    /// How large it is, or its year.
    pub aside: String,
    /// Whether it is about series instead of films.
    pub series: bool,
    /// Whether it is shared.
    pub on: bool,
    /// Whether that is not saved yet.
    pub is_new: bool,
    /// Where its poster is, if it is a single title.
    pub poster: Option<String>,
}

/// What is written so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Written {
    texts: BTreeMap<Blank, String>,
    height: Option<u32>,
    ends: bool,
    libraries: BTreeSet<Uuid>,
    collections: BTreeSet<Uuid>,
    singles: Vec<(Title, bool)>,
}

/// `2 of 4`, or `None of 4`: how many of them are shared.
pub fn chosen<K>(all: &[Give<K>]) -> String {
    let on = all.iter().filter(|one| one.on).count();
    match (on, all.len()) {
        (_, 0) => String::new(),
        (0, all) => format!("None of {all}"),
        (on, all) => format!("{on} of {all}"),
    }
}

/// A share as somebody writes it, a new one or one that is there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// The share, unless it is a new one.
    pub id: Option<Uuid>,
    /// The one whose place it takes, because nobody has its invitation.
    pub(crate) instead: Option<Uuid>,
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
}

impl Draft {
    /// A new one. Nobody has typed what this server is called.
    pub(crate) fn new(own_name: &str) -> Self {
        let mut now = Written::default();
        now.texts.insert(Blank::OwnName, own_name.to_owned());
        now.texts.insert(Blank::Streams, "2".into());
        now.texts.insert(Blank::Viewers, "5".into());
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
        let viewers = limits.viewers.map(|some| some.to_string());
        let last_day = day.map(|day| day.to_string());
        let texts = BTreeMap::from([
            (Blank::Name, share.name.clone()),
            (Blank::OwnName, share.own_name.clone()),
            (Blank::Streams, limits.streams.to_string()),
            (Blank::Viewers, viewers.unwrap_or_default()),
            (Blank::LastDay, last_day.unwrap_or_default()),
        ]);
        let singles = used.singles();
        let now = Written {
            texts,
            height: limits.max_height,
            ends: day.is_some(),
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

    /// A new one that allows the same as another that is over, or that
    /// nobody can use.
    pub(crate) fn again(share: &Share, used: &Use, clock: &Clock) -> Self {
        let mut draft = Self::of(share, used, clock);
        let day = share.limits.ends_at.as_ref();
        let day = day.and_then(|at| clock.day_until(at));
        if day.is_some_and(|day| day < clock.today()) {
            draft.now.texts.remove(&Blank::LastDay);
            draft.now.ends = false;
        }
        Self {
            id: None,
            instead: (!share.is_over()).then_some(share.id),
            began: draft.now.clone(),
            ..draft
        }
    }

    /// The name that somebody typed, if they have.
    fn name(&self) -> Option<&str> {
        Some(self.text(Blank::Name).trim()).filter(|one| !one.is_empty())
    }

    /// The words above it, and the line below them.
    pub fn title(&self) -> (String, &'static str) {
        let title = match self.id {
            Some(_) => {
                let name = self.began.text(Blank::Name);
                format!("What {name} {}", verb(name, "gets", "get"))
            }
            None => "Share with a friend".into(),
        };
        let note = "They play your own files from here. You can end it at any \
                    time.";
        (title, note)
    }

    /// `What Dana sees`.
    pub fn sees(&self) -> String {
        match self.name() {
            Some(name) => {
                format!("What {name} {}", verb(name, "sees", "see"))
            }
            None => "What they see".into(),
        }
    }

    /// The words on the button that saves it.
    pub fn saves(&self) -> &'static str {
        match self.id {
            Some(_) => "Save",
            None => "Make the invitation",
        }
    }

    /// Whether somebody still has to send an invitation.
    pub fn is_new(&self) -> bool {
        self.id.is_none()
    }

    /// What stands in a field.
    pub fn text(&self, blank: Blank) -> &str {
        self.now.text(blank)
    }

    /// The largest pictures to choose from.
    pub fn heights(&self) -> Vec<(Option<u32>, String)> {
        let mut all = HEIGHTS.to_vec();
        if !all.contains(&self.now.height) {
            all.push(self.now.height);
            all[1..].sort_unstable_by(|one, other| other.cmp(one));
        }
        let all = all.into_iter();
        all.map(|one| (one, shown::height(one))).collect()
    }

    /// The largest picture that is chosen.
    pub fn height(&self) -> Option<u32> {
        self.now.height
    }

    /// Whether it ends on a day.
    pub fn ends(&self) -> bool {
        self.now.ends
    }

    /// The libraries to choose from.
    pub(super) fn libraries(&self, ground: Ground<'_>) -> Vec<Give<Uuid>> {
        let has = |all: &BTreeSet<Uuid>, id| all.contains(&id);
        let give = |one: &Shelf| {
            let on = has(&self.now.libraries, one.id);
            let note = one.told.map(|[some, others, _]| {
                let mut note = kind(some, one.series);
                if others > 0 {
                    let are = if others == 1 { "is" } else { "are" };
                    let others = count(number(others));
                    note += &format!(
                        ". {others} more {are} from your sources and stay here"
                    );
                }
                note
            });
            let bytes = one.told.map_or(0, |[_, _, bytes]| bytes);
            Give {
                key: one.id,
                name: one.name.clone(),
                note: note.unwrap_or_default(),
                aside: match bytes {
                    0 => String::new(),
                    bytes => size(bytes.unsigned_abs()),
                },
                series: one.series,
                on,
                is_new: on != has(&self.began.libraries, one.id),
                poster: None,
            }
        };
        ground.shelves.iter().map(give).collect()
    }

    /// The collections to choose from, and what each adds to the libraries.
    pub(super) fn collections(&self, ground: Ground<'_>) -> Vec<Give<Uuid>> {
        let has = |all: &BTreeSet<Uuid>, id| all.contains(&id);
        let give = |one: &Collection| {
            let all = one.libraries.iter().copied();
            let (in_it, apart): (Vec<_>, Vec<_>) =
                all.partition(|(id, _)| has(&self.now.libraries, *id));
            let sum = |some: &[(Uuid, i64)]| -> i64 {
                some.iter().map(|(_, titles)| titles).sum()
            };
            let (inside, more) = (sum(&in_it), sum(&apart));
            let mut note = titles(one.titles);
            let own = inside + more;
            if let [(library, some)] = apart[..]
                && inside > 0
            {
                let (some, library) = (number(some), ground.name(library));
                note += &format!(", {} of them in {library}", count(some));
            } else if own > 0 && own < one.titles {
                let some = count(number(one.titles - own));
                note += &format!(", {some} of them from your sources");
            }
            let aside = match (&in_it[..], more) {
                ([], 0) => String::new(),
                ([(library, _)], 0) => {
                    format!("All in {}", ground.name(*library))
                }
                (_, 0) => "All shared already".into(),
                (_, more) => format!("{} more", count(number(more))),
            };
            let on = has(&self.now.collections, one.id);
            Give {
                key: one.id,
                name: one.title.clone(),
                note,
                aside,
                series: false,
                on,
                is_new: on != has(&self.began.collections, one.id),
                poster: None,
            }
        };
        ground.collections.iter().map(give).collect()
    }

    fn single(
        &self,
        title: &Title,
        on: bool,
        note: String,
        is_new: bool,
    ) -> Give<Title> {
        Give {
            key: title.clone(),
            name: title.title.clone(),
            note,
            aside: title.year.map(|year| year.to_string()).unwrap_or_default(),
            series: title.series,
            on,
            is_new,
            poster: title.poster.clone(),
        }
    }

    /// A title that somebody has decided about.
    fn decided(
        &self,
        ground: Ground<'_>,
        title: &Title,
        on: bool,
    ) -> Give<Title> {
        let library = ground.name(title.library);
        let is_shared = self.now.libraries.contains(&title.library);
        let note = match (on, is_shared) {
            (true, true) => format!("In {library}"),
            (true, false) => format!("Added, from {library}"),
            (false, true) => format!("Left out of {library}"),
            (false, false) => format!("Not added, from {library}"),
        };
        let was = self.began.singles.iter();
        let was = was.filter(|(one, _)| one.id == title.id);
        let was = was.map(|(_, on)| *on).next();
        self.single(title, on, note, was != Some(on))
    }

    /// How many single titles somebody has decided about, if any.
    pub fn decides(&self) -> String {
        match self.now.singles.len() {
            0 => String::new(),
            some => some.to_string(),
        }
    }

    /// Single titles that somebody has decided about, apart from those that
    /// were found.
    pub(super) fn singles(&self, ground: Ground<'_>) -> Vec<Give<Title>> {
        let found = self.found.as_deref().unwrap_or_default();
        let rest =
            self.now.singles.iter().filter(|(title, _)| {
                !found.iter().any(|one| one.id == title.id)
            });
        rest.map(|(title, on)| self.decided(ground, title, *on))
            .collect()
    }

    /// What stands in the search for a title.
    pub fn find(&self) -> &str {
        &self.find
    }

    /// Whether titles are on their way.
    pub fn is_searching(&self) -> bool {
        self.waits.is_some()
    }

    /// What was found, once somebody has searched. A title stays in its place
    /// when somebody decides about it.
    pub(super) fn found(&self, ground: Ground<'_>) -> Option<Vec<Give<Title>>> {
        let give = |title: &Title| {
            let mut singles = self.now.singles.iter();
            if let Some((_, on)) = singles.find(|(one, _)| one.id == title.id) {
                return self.decided(ground, title, *on);
            }
            let on = self.now.libraries.contains(&title.library);
            let note = format!("In {}", ground.name(title.library));
            self.single(title, on, note, false)
        };
        Some(self.found.as_ref()?.iter().map(give).collect())
    }

    /// What decides about the titles that others see.
    pub(crate) fn plan(&self) -> Plan {
        Plan {
            content: self.now.content(),
            max_height: self.now.height,
        }
    }

    /// Whether somebody has changed anything.
    pub fn is_changed(&self) -> bool {
        let Written { height, ends, .. } = self.now;
        let text = |all: &Written, blank| all.text(blank).trim().to_owned();
        let blanks = [
            Blank::Name,
            Blank::OwnName,
            Blank::Streams,
            Blank::Viewers,
            Blank::LastDay,
        ];
        let mut blanks = blanks.into_iter();
        height != self.began.height
            || ends != self.began.ends
            || self.now.content() != self.began.content()
            || blanks.any(|one| text(&self.now, one) != text(&self.began, one))
    }

    /// What nobody has saved yet, if anything was typed or chosen.
    pub(crate) fn unsaved(&self) -> Option<String> {
        self.is_changed().then(|| match self.id {
            Some(_) => {
                let name = self.began.text(Blank::Name);
                format!("What you changed about {name}")
            }
            None => "The new share".into(),
        })
    }

    /// `1,298 titles for Dana`, and what that is.
    pub(super) fn sum(&self, seen: &Seen) -> (String, String) {
        let all = seen.films + seen.series;
        if all == 0 {
            let words = "Choose libraries, collections or single titles.";
            return ("Nothing is chosen yet".into(), words.into());
        }
        let name = self.name().unwrap_or("your friend");
        let mut says = match (seen.films, seen.series) {
            (some, 0) => films(some),
            (0, some) => series(some),
            (some, more) => format!("{} and {}", films(some), series(more)),
        };
        if self.now.height.is_some() {
            says += &format!(", up to {}", shown::height(self.now.height));
        }
        let streams = self.text(Blank::Streams).trim().parse::<u32>();
        match streams {
            Ok(1) => says += ", on one screen at a time",
            Ok(some) => says += &format!(", on {some} screens at once"),
            Err(_) => {}
        }
        let text = format!(
            "{says}. {} {} who may watch over there. Your files stay here.",
            capital(name),
            verb(name, "decides", "decide"),
        );
        (format!("{} for {name}", titles(all)), text)
    }

    /// What the bar below it says.
    pub(super) fn bar(&self, seen: Option<&Seen>) -> Bar {
        let name = self.name();
        let (title, note) = match (self.id, self.is_changed()) {
            (None, _) => (
                match name {
                    Some(name) => {
                        let gets = verb(name, "gets", "get");
                        format!("Next, {name} {gets} a link")
                    }
                    None => "Next, your friend gets a link".into(),
                },
                "It works once, within 7 days.".into(),
            ),
            (Some(_), false) => {
                ("Nothing is changed yet".into(), String::new())
            }
            (Some(_), true) => {
                let then = seen.map(|seen| {
                    let all = titles(seen.films + seen.series);
                    let name = name.unwrap_or("Your friend");
                    format!("{name} can play {all} after that.")
                });
                ("Not saved yet".into(), then.unwrap_or_default())
            }
        };
        let wrong = self.wrong.as_ref().map(|wrong| format!("{wrong}."));
        let is_wrong = wrong.is_some();
        Bar {
            title,
            note: wrong.unwrap_or(note),
            mood: if is_wrong { Mood::Wrong } else { Mood::Quiet },
            can_save: !self.sending && (self.is_new() || self.is_changed()),
        }
    }

    /// One more or fewer, in a field that takes a number. Without one,
    /// nobody is counted, but at least one stream has to run.
    pub fn step(&self, blank: Blank, by: i32) -> Edit {
        let now = self.text(blank).trim().parse::<i64>().unwrap_or_default();
        let least = i64::from(blank == Blank::Streams);
        let text = match now.saturating_add(by.into()).max(least) {
            0 => String::new(),
            some => some.to_string(),
        };
        Edit::Text(blank, text)
    }

    /// Takes in what somebody typed or chose. While it is being saved it
    /// takes nothing, because the form closes after that.
    pub(crate) fn edit(&mut self, edit: Edit, clock: &Clock) {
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
        match edit {
            Edit::Text(blank, text) => {
                self.now.texts.insert(blank, text);
            }
            Edit::Height(height) => self.now.height = height,
            Edit::Ends(ends) => {
                self.now.ends = ends;
                if ends && self.text(Blank::LastDay).is_empty() {
                    let day = clock.today() + TimeDelta::days(MONTH);
                    self.now.texts.insert(Blank::LastDay, day.to_string());
                }
            }
            Edit::Library(id, on) => put(&mut self.now.libraries, id, on),
            Edit::Collection(id, on) => {
                put(&mut self.now.collections, id, on);
            }
            Edit::Find(words) => {
                if words.trim().is_empty() {
                    (self.found, self.waits) = (None, None);
                }
                self.find = words;
            }
            Edit::Single(title, on) => {
                let singles = &mut self.now.singles;
                let mut all = singles.iter_mut();
                match all.find(|(one, _)| one.id == title.id) {
                    Some(known) => known.1 = on,
                    None => singles.push((title, on)),
                }
            }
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

    /// Puts what was saved in place of how the share was before that.
    pub(super) fn put_into(
        &self,
        share: &mut Share,
        used: &mut Use,
        clock: &Clock,
    ) {
        let Ok(WantedShare {
            name,
            limits,
            content,
            ..
        }) = self.wanted(clock)
        else {
            return;
        };
        (share.name, share.limits, used.content) = (name, limits, content);
        for (title, _) in &self.now.singles {
            if !used.titles.iter().any(|one| one.id == title.id) {
                used.titles.push(title.clone());
            }
        }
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

    fn wanted(&self, clock: &Clock) -> Result<WantedShare, &'static str> {
        let text = |blank| self.text(blank).trim();
        let number = |blank| text(blank).parse::<u32>().ok();
        let number = |blank| number(blank).filter(|some| *some > 0);
        let name = self.name().ok_or("Say who it is for")?;
        let own_name = text(Blank::OwnName);
        if own_name.is_empty() {
            return Err("Say what this server is called");
        }
        let content = self.now.content();
        let singles = content.films.iter().chain(&content.series);
        let has_whole =
            !content.libraries.is_empty() || !content.collections.is_empty();
        if !has_whole && !singles.into_iter().any(|(_, is_in)| *is_in) {
            return Err("Choose what to share");
        }
        let streams = number(Blank::Streams);
        let streams = streams.ok_or("Allow at least one stream at once")?;
        let viewers = number(Blank::Viewers);
        if viewers.is_none() && !text(Blank::Viewers).is_empty() {
            return Err("Enter a number of people, or leave that empty");
        }
        let day = NaiveDate::parse_from_str(text(Blank::LastDay), "%Y-%m-%d");
        let ends_at = day.ok().filter(|_| self.now.ends);
        let ends_at = ends_at.and_then(|day| clock.end_of(day));
        if ends_at.is_none() && self.now.ends {
            return Err("Enter the last day like 2027-01-31");
        }
        Ok(WantedShare {
            name: name.to_owned(),
            own_name: own_name.to_owned(),
            limits: Limits {
                streams,
                viewers,
                max_height: self.now.height,
                ends_at,
            },
            content,
        })
    }
}

impl Written {
    fn text(&self, blank: Blank) -> &str {
        self.texts.get(&blank).map_or("", String::as_str)
    }

    /// What is in it. A single title that the libraries already decide about
    /// in the same way is left to them.
    fn content(&self) -> Content {
        let counts = |(title, on): &&(Title, bool)| {
            match (on, self.libraries.contains(&title.library)) {
                (true, is_shared) => !is_shared,
                (false, true) => true,
                // It could be in one of the collections.
                (false, false) => !self.collections.is_empty(),
            }
        };
        let of = |series| {
            let all = self.singles.iter().filter(counts);
            let all = all.filter(move |(one, _)| one.series == series);
            let mut all: Vec<_> = all.map(|(one, on)| (one.id, *on)).collect();
            all.sort_unstable();
            all
        };
        Content {
            libraries: self.libraries.iter().copied().collect(),
            collections: self.collections.iter().copied().collect(),
            films: of(false),
            series: of(true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sample, sharing::SharingDesk};

    fn clock() -> Clock {
        Clock::new(sample::NOW, 60)
    }

    fn typed(draft: &mut Draft, texts: &[(Blank, &str)]) {
        for (blank, text) in texts {
            draft.edit(Edit::Text(*blank, (*text).into()), &clock());
        }
    }

    fn sent(request: &Request) -> WantedShare {
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
    }

    /// A desk that knows what this server has.
    fn desk() -> SharingDesk {
        let mut desk = SharingDesk::default();
        desk.hear_choices(Ok(sample::choices()));
        desk.hear_collections(sample::collections());
        desk
    }

    #[test]
    fn a_share_says_what_it_needs() {
        let mut draft = Draft::new("attic");
        assert_eq!(draft.unsaved(), None);
        let films = sample::choices()[0].library;
        for (edit, wrong) in [
            (Edit::Find(String::new()), "Say who it is for"),
            (
                Edit::Text(Blank::Name, "Ben".into()),
                "Choose what to share",
            ),
            (
                Edit::Library(films, true),
                "Allow at least one stream at once",
            ),
        ] {
            if matches!(edit, Edit::Library(..)) {
                typed(&mut draft, &[(Blank::Streams, "0")]);
            }
            draft.edit(edit, &clock());
            assert_eq!(draft.save(1, &clock()), None);
            assert_eq!(draft.wrong.as_deref(), Some(wrong));
        }
        typed(&mut draft, &[(Blank::Streams, "1")]);
        draft.edit(Edit::Ends(true), &clock());
        assert_eq!(draft.text(Blank::LastDay), "2027-01-24", "in a month");
        typed(&mut draft, &[(Blank::LastDay, "soon")]);
        assert_eq!(draft.save(1, &clock()), None);
        typed(&mut draft, &[(Blank::LastDay, "2027-01-31")]);
        let save = draft.save(1, &clock()).unwrap();
        assert_eq!((save.method, &*save.path), (Method::Post, SHARES));
        let wanted = sent(&save);
        assert_eq!((&*wanted.name, &*wanted.own_name), ("Ben", "attic"));
        assert_eq!(wanted.content.libraries, [films]);
        assert_eq!(wanted.limits.viewers, Some(5));
        let ends = wanted.limits.ends_at.as_deref();
        assert_eq!(ends, Some("2027-01-31T23:00:00Z"), "midnight here");
        draft.edit(Edit::Ends(false), &clock());
        assert!(draft.ends(), "it is on its way");
    }

    #[test]
    fn a_share_keeps_what_nobody_changes() {
        let (one, used) = (sample::shares().remove(0), sample::used());
        let mut draft = Draft::of(&one, &used, &clock());
        assert_eq!(draft.unsaved(), None);
        let mut same = draft.clone();
        let save = same.save(1, &clock()).unwrap();
        assert_eq!(save.method, Method::Put);
        assert!(save.path.ends_with(&one.id.to_string()));
        let wanted = sent(&save);
        assert_eq!((wanted.limits, wanted.content), (one.limits, used.content));
        typed(&mut draft, &[(Blank::Streams, "3")]);
        assert!(draft.unsaved().is_some() && draft.bar(None).can_save);
        typed(&mut draft, &[(Blank::Streams, " 2")]);
        assert_eq!(draft.unsaved(), None, "it is as it was");
        assert!(!draft.bar(None).can_save);
    }

    #[test]
    fn another_invitation_allows_what_the_last_one_did() {
        let (mut one, used) = (sample::shares().remove(0), sample::used());
        one.limits.ends_at = Some("2027-01-31T23:00:00Z".into());
        let draft = Draft::again(&one, &used, &clock());
        assert!(draft.is_new() && draft.ends());
        assert_eq!(draft.text(Blank::LastDay), "2027-01-31");
        // With a day that has passed, nobody would get in.
        one.limits.ends_at = Some("2026-11-30T23:00:00Z".into());
        let draft = Draft::again(&one, &used, &clock());
        assert!(!draft.ends() && draft.text(Blank::LastDay).is_empty());
    }

    #[test]
    fn a_single_title_counts_more_than_its_library() {
        let desk = desk();
        let [films, _, children, _] = [0, 1, 2, 3].map(|at| {
            let choices = sample::choices();
            choices[at].library
        });
        let mut draft = Draft::new("attic");
        draft.edit(Edit::Library(films, true), &clock());
        assert_eq!(draft.search(2), None, "nobody typed anything");
        draft.edit(Edit::Find("he & at".into()), &clock());
        let search = draft.search(2).unwrap();
        assert!(search.path.ends_with("?for=he%20%26%20at"));
        draft.hear_titles(1, Ok(Vec::new()));
        assert!(draft.found.is_none(), "that was about other words");
        let found = |id: u128, title: &str, library| Title {
            id: Uuid::from_u128(id),
            series: false,
            title: title.into(),
            year: Some(1995),
            library,
            poster: None,
        };
        let heat = found(1, "Heat", films);
        let coraline = found(2, "Coraline", children);
        let all = vec![heat.clone(), coraline.clone()];
        draft.hear_titles(2, Ok(all));
        let found = |draft: &Draft| {
            let all = desk.found(draft).unwrap().into_iter();
            all.map(|one| (one.on, one.note)).collect::<Vec<_>>()
        };
        let is = |on, note: &str| (on, note.to_owned());
        let all = [is(true, "In Films"), is(false, "In Children")];
        assert_eq!(found(&draft), all);
        assert_eq!(draft.decides(), "");
        draft.edit(Edit::Single(heat.clone(), false), &clock());
        draft.edit(Edit::Single(coraline.clone(), true), &clock());
        // Nothing jumps away below the pointer of whoever decides.
        let all = [
            is(false, "Left out of Films"),
            is(true, "Added, from Children"),
        ];
        assert_eq!(found(&draft), all);
        assert_eq!(draft.decides(), "2");
        assert!(
            desk.singles(&draft).is_empty(),
            "each one stands there once"
        );
        draft.edit(Edit::Find(String::new()), &clock());
        assert_eq!(desk.found(&draft), None);
        let singles = |draft: &Draft| {
            let all = desk.singles(draft).into_iter();
            all.map(|one| one.note).collect::<Vec<_>>()
        };
        let notes = ["Left out of Films", "Added, from Children"];
        assert_eq!(singles(&draft), notes);
        let content = draft.plan().content;
        let ids = [(heat.id, false), (coraline.id, true)];
        assert_eq!(content.films, ids);

        // Whoever takes that back leaves it to the libraries again.
        draft.edit(Edit::Single(heat, true), &clock());
        draft.edit(Edit::Single(coraline, false), &clock());
        assert_eq!(singles(&draft), ["In Films", "Not added, from Children"]);
        assert!(draft.plan().content.films.is_empty());
        let some = sample::collections()[0].id;
        draft.edit(Edit::Collection(some, true), &clock());
        assert_eq!(draft.plan().content.films, [(ids[1].0, false)]);
    }

    #[test]
    fn a_collection_says_what_it_adds() {
        let desk = desk();
        let mut draft = Draft::new("attic");
        let films = sample::choices()[0].library;
        let says = |draft: &Draft| {
            let all = desk.to_collect(draft).into_iter();
            all.map(|one| (one.note, one.aside)).collect::<Vec<_>>()
        };
        let is = |note: &str, aside: &str| (note.to_owned(), aside.to_owned());
        assert_eq!(says(&draft)[0], is("24 titles", "24 more"));
        draft.edit(Edit::Library(films, true), &clock());
        let all = says(&draft);
        assert_eq!(all[0], is("24 titles, 6 of them in Children", "6 more"));
        assert_eq!(all[1], is("11 titles", "All in Films"));
        let libraries = desk.to_give(&draft);
        let note = "1,204 films. 549 more are from your sources and stay here";
        assert_eq!(libraries[0].note, note);
        assert!(libraries[0].on && libraries[0].is_new && !libraries[1].on);
    }

    #[test]
    fn a_share_says_what_comes_of_it() {
        let mut draft = Draft::new("attic");
        let seen = |films, series| Seen {
            films,
            series,
            titles: Vec::new(),
        };
        assert_eq!(draft.sum(&seen(0, 0)).0, "Nothing is chosen yet");
        typed(&mut draft, &[(Blank::Name, "Dana")]);
        draft.edit(Edit::Height(Some(1_080)), &clock());
        let (title, text) = draft.sum(&seen(1_211, 87));
        assert_eq!(title, "1,298 titles for Dana");
        let says = "1,211 films and 87 series, up to 1080p, on 2 screens at \
                    once. Dana decides who may watch over there. Your files \
                    stay here.";
        assert_eq!(text, says);
        assert_eq!(draft.bar(None).title, "Next, Dana gets a link");
        assert_eq!(draft.sees(), "What Dana sees");
    }
}
