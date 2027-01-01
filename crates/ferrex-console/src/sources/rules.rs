//! What is taken from a source by itself, as somebody changes it, and what
//! that does.

use super::{
    About, Asks, languages,
    shown::{self, join, join_some, kind, number},
};
use crate::{
    Mood,
    ask::{Method, Request, Trouble},
    clock::{count, many},
    libraries::{self, Libraries},
    origins::{
        Language, Offer, PREVIEW, PREVIEW_TITLES, Part, Preview, RULES, Rule,
        Section, Side, Why,
    },
};
use ferrex_model::playback::names;
use serde::Serialize;
use std::collections::BTreeSet;
use uuid::Uuid;

/// The smallest pictures to choose from.
const HEIGHTS: [Option<i32>; 4] = [None, Some(720), Some(1080), Some(2160)];
/// So many titles come at once.
const PAGE: usize = 100;
/// So many languages are there to choose from at first.
const SPOKEN: usize = 6;
/// From so many sections on, somebody has to search them.
const MANY: usize = 9;
/// What stands there until somebody has chosen a library.
pub const CHOOSE: &str = "Choose a library";
/// The tick for everything, whatever comes later.
pub const ALL: &str = "All sections, also new ones";
/// The words above the sections of a source that nothing has come from yet.
pub const FIRST: (&str, &str) =
    ("What should come in?", "Nothing does until you choose");
/// What stands where its titles would be before somebody has chosen enough,
/// and when nothing in it is like that.
const AWAITS: &str = "As soon as you have chosen sections and a library, you \
                      see here what would come in.";
const NONE_FITS: &str = "Nothing in it fits this so far.";
/// What to know about its first rule.
pub const LATER: &str = "You can change this rule at any time, and choose \
                         single titles in the catalogue.";
/// What counts beside the rules.
pub const CHOSEN: (&str, &str) =
    ("What you chose yourself", "Counts more than any rule");
/// What a source can leave out.
pub const UNSURE: &str = "If it tells neither of the two";
/// What to do with that, and whether it comes in then.
pub const TAKES: [(bool, &str); 2] =
    [(false, "Leave it out"), (true, "Take it")];

/// A library that titles can go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Home {
    /// Its number.
    pub id: Uuid,
    /// What it is called.
    pub name: String,
    /// Whether it holds series instead of films.
    pub series: bool,
}

/// Every library that titles of a source can go to.
pub(super) fn homes(all: &Libraries) -> Vec<Home> {
    let fit = all.all.iter().filter(|one| !one.recordings);
    let home = |one: &libraries::Library| {
        let series = match one.kind {
            libraries::Kind::Films => false,
            libraries::Kind::Series => true,
            _ => return None,
        };
        Some(Home {
            id: one.id,
            name: one.name.clone(),
            series,
        })
    };
    fit.filter_map(home).collect()
}

/// Those for films, or for series.
pub(super) fn fitting(
    series: bool,
    homes: &[Home],
) -> impl Iterator<Item = &Home> {
    homes.iter().filter(move |one| one.series == series)
}

/// The only one of them, if there are no others to choose from.
pub(super) fn only(series: bool, homes: &[Home]) -> Option<Uuid> {
    let mut all = fitting(series, homes);
    let first = all.next()?;
    all.next().is_none().then_some(first.id)
}

/// A rule as somebody writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// Its place among those that count, unless it is a new one.
    was: Option<usize>,
    /// Whether somebody has written anything into a new one.
    touched: bool,
    /// Whether it is about series instead of films.
    pub series: bool,
    /// Where titles go that no library has yet.
    library: Option<Uuid>,
    /// Takes from every section, also from new ones.
    pub all: bool,
    /// The keys of the sections that somebody chose.
    sections: BTreeSet<String>,
    /// The words that a section has to have to be shown to choose from.
    pub find: String,
    /// The languages, or none for all.
    languages: BTreeSet<String>,
    /// The smallest picture.
    pub height: Option<i32>,
    /// Whether it takes what is for adults only.
    pub adult: bool,
    /// Whether it takes titles that the source says too little about.
    pub unsure: bool,
}

/// Something that changes a [`Draft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Whether it is about series. Only a new one can change that.
    Series(bool),
    /// Where titles go.
    Library(Uuid),
    /// Whether it takes from every section.
    All(bool),
    /// Whether it takes from this one.
    Section(String, bool),
    /// Looks for a section.
    Find(String),
    /// Whether it takes what is in this language.
    Language(String, bool),
    /// The smallest picture.
    Height(Option<i32>),
    /// Whether it takes what is for adults only.
    Adult(bool),
    /// Whether it takes titles that the source says too little about.
    Unsure(bool),
}

/// What somebody does about the rules of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Begins a new one.
    Add,
    /// Opens one by its place among them, or closes it.
    Look(Option<usize>),
    /// Takes one away.
    Remove(usize),
    /// Changes one.
    Edit(usize, Edit),
    /// Goes on to the first rule of a new source, for films or for series.
    Begin(bool),
    /// Shows every language to choose from, or only some.
    Languages(bool),
    /// Shows the titles that this happens to.
    Show(Part),
    /// Shows all of them, or only the first rows.
    Whole(bool),
    /// Shows more of them.
    More,
    /// Saves the rules.
    Save,
    /// Goes back to those that are saved.
    Discard,
}

/// What a source and this server have, as far as rules need it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ground<'a> {
    pub(super) sections: &'a [Section],
    pub(super) languages: &'a [Language],
    pub(super) homes: &'a [Home],
}

/// What rules do with the catalogue, as far as the server has told.
#[derive(Debug, Default)]
struct Foreseen {
    preview: Option<Preview>,
    /// The rules are others by now, or the catalogue is.
    is_old: bool,
    trouble: Option<String>,
}

/// The titles that one thing happens to.
#[derive(Debug, Default)]
struct Wall {
    /// What somebody chose to see.
    wanted: Option<Part>,
    /// Whether they see more than the first rows.
    is_whole: bool,
    /// What these are, and whether they are series.
    of: Option<(Part, bool)>,
    titles: Vec<Offer>,
    more: bool,
    /// The question that has no answer yet, and whether it is about the
    /// first of them.
    waits: Option<(u64, bool)>,
    /// They may be others by now.
    is_old: bool,
}

/// The rules of a source.
#[derive(Debug, Default)]
pub struct Rules {
    /// Those that count now.
    known: Option<Vec<Rule>>,
    /// The question about them that has no answer yet.
    waits: Option<u64>,
    trouble: Option<String>,
    drafts: Vec<Draft>,
    /// The one that somebody has opened.
    open: Option<usize>,
    /// Whether every language is there to choose from.
    pub spoken: bool,
    /// What those do that count, and what the drafts would do.
    now: Foreseen,
    then: Foreseen,
    /// The question about that, and whether it is about those that count.
    looks: Option<(u64, bool)>,
    wall: Wall,
    saves: Option<u64>,
    /// Whether that is only one more that says where titles go.
    adds: bool,
    wrong: Option<String>,
    /// Whether somebody can see what they do.
    pub(super) is_shown: bool,
}

/// A rule in the list of all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Law {
    /// Its place among them.
    pub place: usize,
    /// `New releases, 4K films and Drama`.
    pub name: String,
    /// `At least 1080p, spoken in German or English`.
    pub words: String,
    /// `508 films`, once somebody knows.
    pub count: Option<String>,
    /// `into Films`.
    pub into: String,
    /// Whether it is about series instead of films.
    pub series: bool,
    /// What is not applied yet about it.
    pub draft: Option<String>,
    /// Whether it is the one that the details are about.
    pub is_open: bool,
}

/// Something to choose, with how much there is of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The server's word for it.
    pub key: String,
    /// What to call it.
    pub name: String,
    /// How many titles, if somebody knows.
    pub count: Option<String>,
    /// Whether it is chosen.
    pub on: bool,
    /// Whether that is not applied yet.
    pub is_new: bool,
}

/// What is not applied yet about the parts of a rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notes {
    /// `Was Children`.
    pub library: Option<String>,
    /// `Drama added`.
    pub sections: Option<String>,
    /// `French added`.
    pub languages: Option<String>,
    /// `Was 720p`.
    pub height: Option<String>,
    /// `Was left out`.
    pub unsure: Option<String>,
    /// `Was off`.
    pub adult: Option<String>,
}

/// A rule to write in.
#[derive(Debug)]
pub struct Form<'a> {
    /// Its place among them.
    pub place: usize,
    /// What is written in it.
    pub draft: &'a Draft,
    /// `Rule for films`.
    pub title: String,
    /// Whether somebody can still choose films or series.
    pub has_kinds: bool,
    /// Where its titles can go.
    pub libraries: Vec<(Uuid, String)>,
    /// Where they go.
    pub library: Option<Uuid>,
    /// The sections that have the words that somebody typed.
    pub sections: Vec<Choice>,
    /// Whether there are so many that somebody has to search them.
    pub has_search: bool,
    /// Languages.
    pub languages: Vec<Choice>,
    /// How many more of them there are.
    pub more: usize,
    /// The smallest pictures.
    pub heights: Vec<(Option<i32>, String)>,
    /// What is not applied yet.
    pub notes: Notes,
}

/// What the bar below a page says about what somebody has changed on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    /// `2 changes not applied yet`.
    pub title: String,
    /// What they do, or what is missing.
    pub note: String,
    /// Whether something is missing.
    pub mood: Mood,
    /// Whether they can be applied.
    pub can_save: bool,
}

/// Something that happens to titles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Happens {
    /// What it is.
    pub part: Part,
    /// The word for it.
    pub name: &'static str,
    /// To how many.
    pub count: i64,
}

/// Something that keeps titles out.
#[derive(Debug, Clone, PartialEq)]
pub struct Reason {
    /// What it is, unless an administrator has left them out.
    pub why: Option<Why>,
    /// What to call it.
    pub name: String,
    /// How many.
    pub count: i64,
    /// How many that are of all that stay out, between 0 and 1.
    pub share: f64,
}

/// `1080p`, or that any will do.
fn size(height: Option<i32>) -> String {
    let height = height.and_then(|one| u32::try_from(one).ok());
    height.map_or_else(|| "Any".into(), names::size)
}

/// `Drama added`, or `2 added, 3 removed`.
fn changed(added: &[String], removed: &[String]) -> Option<String> {
    let are_few = added.len() + removed.len() <= 2;
    let say = |all: &[String], word| match (all.len(), are_few) {
        (0, _) => None,
        (_, true) => Some(format!("{} {word}", join(all, "and"))),
        (some, false) => Some(format!("{some} {word}")),
    };
    let all = [say(added, "added"), say(removed, "removed")];
    let all: Vec<_> = all.into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join(", "))
}

/// What has come to some words, and what has gone from them.
fn differ(
    now: &BTreeSet<String>,
    was: &BTreeSet<String>,
    name: impl Fn(&str) -> String,
) -> Option<String> {
    let added: Vec<_> = now.difference(was).map(|one| name(one)).collect();
    let removed: Vec<_> = was.difference(now).map(|one| name(one)).collect();
    changed(&added, &removed)
}

impl Draft {
    fn of(place: usize, rule: &Rule) -> Self {
        let sections = rule.sections.iter().flatten().cloned();
        let languages = rule.languages.iter().flatten().cloned();
        Self {
            was: Some(place),
            touched: false,
            series: rule.series,
            library: Some(rule.library),
            all: rule.sections.is_none(),
            sections: sections.collect(),
            find: String::new(),
            languages: languages.collect(),
            height: rule.min_height,
            adult: rule.adult,
            unsure: rule.unsure,
        }
    }

    fn new(series: bool) -> Self {
        Self {
            series,
            ..Self::default()
        }
    }

    /// Whether nobody has written anything into it yet.
    fn is_blank(&self) -> bool {
        self.was.is_none() && !self.touched
    }

    /// Whether it takes anything by itself.
    pub fn takes_some(&self) -> bool {
        self.all || !self.sections.is_empty()
    }

    /// Whether it asks for something that a source can leave out.
    pub fn asks_for_more(&self) -> bool {
        !self.languages.is_empty() || self.height.is_some()
    }

    /// `series`, or `films`.
    fn kind(&self) -> &'static str {
        if self.series { "series" } else { "films" }
    }

    /// Where its titles go: where somebody said, or to the only library that
    /// there is for them.
    fn library(&self, homes: &[Home]) -> Option<Uuid> {
        self.library.or_else(|| only(self.series, homes))
    }

    /// Those of the same kind.
    fn among<'a>(
        &self,
        all: &'a [Section],
    ) -> impl Iterator<Item = &'a Section> + use<'a> {
        let series = self.series;
        all.iter().filter(move |one| one.series == series)
    }

    fn edit(&mut self, edit: Edit, sections: &[Section]) {
        self.touched |= !matches!(edit, Edit::Find(_) | Edit::Series(_));
        let put = |set: &mut BTreeSet<String>, key: String, on: bool| {
            if on {
                set.insert(key)
            } else {
                set.remove(&key)
            }
        };
        match edit {
            Edit::Series(series) if self.was.is_none() => {
                *self = Self::new(series);
            }
            Edit::Series(_) => {}
            Edit::Library(library) => self.library = Some(library),
            Edit::All(all) => self.all = all,
            Edit::Section(key, on) => {
                if self.all {
                    // From now on, it is all of them but this one.
                    let all = self.among(sections);
                    self.sections = all.map(|one| one.key.clone()).collect();
                    self.all = false;
                }
                put(&mut self.sections, key, on);
            }
            Edit::Find(words) => self.find = words,
            Edit::Language(code, on) => {
                put(&mut self.languages, code, on);
            }
            Edit::Height(height) => self.height = height,
            Edit::Adult(adult) => self.adult = adult,
            Edit::Unsure(unsure) => self.unsure = unsure,
        }
    }

    /// What to send, or what is missing.
    fn rule(&self, homes: &[Home]) -> Result<Rule, String> {
        let library = self.library(homes).ok_or_else(|| {
            let has_some = fitting(self.series, homes).next().is_some();
            match has_some {
                true => {
                    format!("Choose the library that {} go to", self.kind())
                }
                false => format!("There is no library for {} yet", self.kind()),
            }
        })?;
        let sections = self.sections.iter().cloned().collect();
        let languages: Vec<_> = self.languages.iter().cloned().collect();
        Ok(Rule {
            series: self.series,
            library,
            sections: (!self.all).then_some(sections),
            languages: (!languages.is_empty()).then_some(languages),
            min_height: self.height,
            adult: self.adult,
            unsure: self.unsure,
        })
    }

    /// Which of its parts somebody has changed.
    fn changes(&self, rule: &Rule) -> [bool; 6] {
        let was = Self::of(0, rule);
        let has_others = !self.all && self.sections != was.sections;
        [
            self.library != was.library,
            self.all != was.all || has_others,
            self.languages != was.languages,
            self.height != was.height,
            self.adult != was.adult,
            self.unsure != was.unsure,
        ]
    }

    /// `New releases, 4K films and Drama`.
    fn name(&self, sections: &[Section]) -> String {
        if self.all {
            return "All sections".into();
        }
        let some = self.among(sections);
        let some = some.filter(|one| self.sections.contains(&one.key));
        let mut some: Vec<_> = some.map(|one| one.name.clone()).collect();
        let gone = self.sections.len().saturating_sub(some.len());
        if gone > 0 && !sections.is_empty() {
            let (one, more) =
                ("section that is gone", "sections that are gone");
            some.push(many(gone as u64, one, more));
        }
        match some.is_empty() {
            false => join_some(&some, "and"),
            true if self.was.is_none() => "A new rule".into(),
            true => "Only what you choose yourself".into(),
        }
    }

    /// `At least 1080p, spoken in German or English`.
    fn words(&self) -> String {
        if self.is_blank() {
            return "Choose what it takes".into();
        }
        if !self.takes_some() {
            return "Takes nothing by itself".into();
        }
        let picture = match self.height {
            Some(_) => format!("At least {}", size(self.height)),
            None => "Any picture".into(),
        };
        let spoken = match self.languages.is_empty() {
            true => "in any language".into(),
            false => format!("spoken in {}", languages::names(&self.languages)),
        };
        let adult = if self.adult { ", also for adults" } else { "" };
        format!("{picture}, {spoken}{adult}")
    }

    fn notes(&self, rule: &Rule, ground: Ground<'_>) -> Notes {
        let was = Self::of(0, rule);
        let [library, sections, spoken, height, adult, unsure] =
            self.changes(rule);
        let home = ground.homes.iter().find(|one| one.id == rule.library);
        let home = home.map_or("another library", |one| one.name.as_str());
        let section = |key: &str| {
            let mut all = self.among(ground.sections);
            let one = all.find(|one| one.key == key);
            one.map_or_else(|| "One".into(), |one| one.name.clone())
        };
        let sections = sections.then(|| match (self.all, was.all) {
            (true, _) => Some("Were only some".into()),
            (_, true) => Some("Were all".into()),
            _ => differ(&self.sections, &was.sections, section),
        });
        let spoken = spoken.then(|| match was.languages.is_empty() {
            true => Some("Were all".into()),
            false => differ(&self.languages, &was.languages, languages::name),
        });
        let was_taken = if was.unsure {
            "Was taken"
        } else {
            "Was left out"
        };
        let was_on = if was.adult { "Was on" } else { "Was off" };
        Notes {
            library: library.then(|| format!("Was {home}")),
            sections: sections.flatten(),
            languages: spoken.flatten(),
            height: height.then(|| match was.height {
                Some(_) => format!("Was {}", size(was.height)),
                None => "Was any".into(),
            }),
            unsure: unsure.then(|| was_taken.into()),
            adult: adult.then(|| was_on.into()),
        }
    }

    /// The sections with the words that somebody typed.
    fn sections(&self, all: &[Section], was: Option<&Self>) -> Vec<Choice> {
        let find = self.find.trim().to_lowercase();
        let all = self.among(all);
        let all = all.filter(|one| one.name.to_lowercase().contains(&find));
        let has =
            |rule: &Self, key: &str| rule.all || rule.sections.contains(key);
        let choice = |one: &Section| {
            let on = has(self, &one.key);
            Choice {
                key: one.key.clone(),
                name: one.name.clone(),
                count: Some(count(number(one.titles))),
                on,
                is_new: was.is_some_and(|was| has(was, &one.key) != on),
            }
        };
        all.map(choice).collect()
    }

    /// Languages to choose from, and how many more there are.
    fn languages(
        &self,
        known: &[Language],
        was: Option<&Self>,
        all: bool,
    ) -> (Vec<Choice>, usize) {
        let known = known.iter().filter(|one| one.series == self.series);
        let known = known.map(|one| (one.code.as_str(), Some(one.titles)));
        let mut known: Vec<(&str, Option<i64>)> = known.collect();
        if known.is_empty() {
            let usual = languages::USUAL.iter();
            known = usual.map(|code| (*code, None)).collect();
        }
        for code in self.languages.iter().map(String::as_str) {
            if !known.iter().any(|(one, _)| *one == code) {
                known.push((code, None));
            }
        }
        let long = known.len();
        let some = known.into_iter().enumerate();
        let some = some.filter(|(place, (code, _))| {
            all || *place < SPOKEN || self.languages.contains(*code)
        });
        let some = some.map(|(_, (code, titles))| {
            let on = self.languages.contains(code);
            Choice {
                key: code.to_owned(),
                name: languages::name(code),
                count: titles.map(|some| count(number(some))),
                on,
                is_new: was
                    .is_some_and(|was| was.languages.contains(code) != on),
            }
        });
        let some: Vec<_> = some.collect();
        let more = long - some.len();
        (some, more)
    }

    /// The smallest pictures to choose from. One that was set elsewhere is
    /// among them.
    fn heights(&self) -> Vec<(Option<i32>, String)> {
        let mut all = HEIGHTS.to_vec();
        if !all.contains(&self.height) {
            all.push(self.height);
            all.sort_unstable();
        }
        all.into_iter().map(|one| (one, size(one))).collect()
    }
}

/// The heading above what is about films, or about series.
pub fn heading(series: bool) -> &'static str {
    if series { "Series" } else { "Films" }
}

fn json(what: &impl Serialize) -> Option<String> {
    serde_json::to_string(what).ok()
}

/// The word for one, or for several.
fn word<'a>(some: i64, one: &'a str, more: &'a str) -> &'a str {
    if some == 1 { one } else { more }
}

impl Part {
    /// The word for it while somebody changes the rules, and once they count.
    fn title(self, is_changed: bool) -> &'static str {
        match (self, is_changed) {
            (Self::Comes, true) => "Come in",
            (Self::Leaves, true) => "Leave",
            (Self::Stays, true) => "Stay",
            (Self::Comes, false) => "On their way",
            (Self::Leaves, false) => "Leave soon",
            (Self::Stays, false) => "In your libraries",
            (Self::Unclear, _) => "Need a decision",
        }
    }

    /// Its name in addresses.
    fn name(self) -> &'static str {
        match self {
            Self::Comes => "comes",
            Self::Leaves => "leaves",
            Self::Stays => "stays",
            Self::Unclear => "unclear",
        }
    }

    fn of(self, side: &Side) -> i64 {
        match self {
            Self::Comes => side.comes,
            Self::Leaves => side.leaves,
            Self::Stays => side.stays,
            Self::Unclear => side.unclear,
        }
    }
}

/// What rules do with films, or with series.
fn side(preview: &Preview, series: bool) -> Option<&Side> {
    match series {
        true => preview.series.as_ref(),
        false => preview.films.as_ref(),
    }
}

/// How many that are of both, and the words for it: `214 films`, or `226
/// titles` if there are series among them.
fn both(preview: &Preview, count: impl Fn(&Side) -> i64) -> (i64, String) {
    let some = |series| side(preview, series).map_or(0, &count);
    let (films, series) = (some(false), some(true));
    let words = match (films, series) {
        (_, 0) => kind(films, false),
        (0, _) => kind(series, true),
        _ => shown::titles(films + series),
    };
    (films + series, words)
}

impl Rules {
    /// Whether the server has told them.
    pub fn is_known(&self) -> bool {
        self.known.is_some()
    }

    /// Why it has not.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref().filter(|_| self.known.is_none())
    }

    /// Whether none counts yet.
    pub(super) fn is_empty(&self) -> bool {
        self.known.as_ref().is_some_and(Vec::is_empty)
    }

    /// Whether they are on their way to the server.
    pub fn is_saving(&self) -> bool {
        self.saves.is_some()
    }

    /// The number of the question that saves them.
    pub(super) fn saving(&self) -> Option<u64> {
        self.saves
    }

    /// Whether nobody knows yet what they do as they are written now.
    pub fn is_looking(&self) -> bool {
        let is_old = match self.is_changed() {
            true => self.then.is_old,
            false => self.now.is_old,
        };
        is_old || self.looks.is_some()
    }

    /// The rule as it counts now, unless it is a new one.
    fn before(&self, draft: &Draft) -> Option<&Rule> {
        self.known.as_ref()?.get(draft.was?)
    }

    /// How many changes of this one are not applied yet.
    fn changes_of(&self, draft: &Draft) -> usize {
        match self.before(draft) {
            Some(rule) => {
                let all = draft.changes(rule).into_iter();
                all.filter(|changed| *changed).count()
            }
            None => usize::from(draft.touched),
        }
    }

    /// How many are not applied yet, of all of them.
    fn changes(&self) -> usize {
        let known = self.known.as_ref().map_or(0, Vec::len);
        let removed = (0..known).filter(|place| {
            !self.drafts.iter().any(|one| one.was == Some(*place))
        });
        let changed = self.drafts.iter().map(|one| self.changes_of(one));
        removed.count() + changed.sum::<usize>()
    }

    /// Whether they are others than those that count now.
    pub fn is_changed(&self) -> bool {
        self.changes() > 0
    }

    /// Whether one of those that count says where films go, or series.
    pub(super) fn has_library(&self, series: bool) -> bool {
        let known = self.known.as_ref();
        known.is_none_or(|all| all.iter().any(|one| one.series == series))
    }

    /// Saves one more that only says where titles go that somebody chooses.
    /// What somebody writes here waits.
    pub(super) fn add_library(
        &mut self,
        series: bool,
        library: Uuid,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        let mut all = self.known.clone().filter(|_| !self.is_saving())?;
        self.adds = true;
        all.push(Rule {
            series,
            library,
            sections: Some(Vec::new()),
            languages: None,
            min_height: None,
            adult: false,
            unsure: false,
        });
        Some(self.send(&all, asks))
    }

    fn send(&mut self, rules: &[Rule], asks: &mut Asks<'_>) -> Request {
        let body = json(&rules);
        let asked = asks.send(About::NewRules, Method::Put, RULES, body);
        self.saves = Some(asked.0);
        asked.1
    }

    /// What one of those is called that count, by its place among them.
    pub(super) fn name(
        &self,
        place: usize,
        sections: &[Section],
    ) -> Option<String> {
        let rule = self.known.as_ref()?.get(place)?;
        Some(Draft::of(place, rule).name(sections))
    }

    /// What they do as they are written, as far as anybody knows.
    fn current(&self) -> Option<&Preview> {
        let then = self.then.preview.as_ref().filter(|_| self.is_changed());
        then.or(self.now.preview.as_ref())
    }

    /// Why nobody knows that.
    pub fn blind(&self) -> Option<&str> {
        let of = match self.is_changed() {
            true => &self.then,
            false => &self.now,
        };
        of.trouble.as_deref()
    }

    /// How many titles each of them brings, as far as anybody knows.
    fn counts(&self) -> Vec<Option<i64>> {
        let is_sent = |draft: &&Draft| !draft.is_blank();
        let sent = self.drafts.iter().filter(is_sent).count();
        let then = self.then.preview.as_ref();
        let then =
            then.filter(|all| self.is_changed() && all.rules.len() == sent);
        let now = self.now.preview.as_ref();
        // Only those that somebody has written have a place in an answer.
        let mut place = 0..sent;
        let count = |draft: &Draft| {
            let at = is_sent(&draft).then(|| place.next()).flatten();
            let some = match then {
                Some(then) => then.rules.get(at?),
                None => now?.rules.get(draft.was?),
            };
            some.copied().filter(|_| draft.takes_some())
        };
        self.drafts.iter().map(count).collect()
    }

    /// `They bring 691 titles`.
    pub fn brings(&self) -> String {
        if self.drafts.iter().all(Draft::is_blank) {
            return "Nothing comes in by itself".into();
        }
        let Some(all) = self.current() else {
            return String::new();
        };
        let sum = self.counts().into_iter().flatten().sum();
        let words = match self.has_both() {
            // An older server tells less.
            _ if all.films.is_none() => shown::titles(all.taken),
            true => shown::titles(sum),
            false => kind(sum, self.has_series()),
        };
        match self.drafts.len() {
            1 => format!("It brings {words}"),
            _ => format!("They bring {words}"),
        }
    }

    /// What they do in a sentence, for an older server that tells no more.
    pub fn sentence(&self) -> Option<String> {
        let all = self.current()?;
        all.films.is_none().then(|| all.say())
    }

    /// Every rule as it is written now.
    pub(super) fn laws(&self, ground: Ground<'_>) -> Vec<Law> {
        let open = self.open();
        let all = self.drafts.iter().zip(self.counts()).enumerate();
        let all = all.map(|(place, (draft, some))| {
            let home = draft.library(ground.homes);
            let into = ground.homes.iter().find(|one| Some(one.id) == home);
            Law {
                place,
                name: draft.name(ground.sections),
                words: draft.words(),
                count: some.map(|some| kind(some, draft.series)),
                into: match (into, home) {
                    (Some(home), _) => format!("into {}", home.name),
                    (None, Some(_)) => "into another library".into(),
                    (None, None) => "into no library yet".into(),
                },
                series: draft.series,
                draft: match (draft.was, self.changes_of(draft)) {
                    (_, 0) => None,
                    (None, _) => Some("Not applied yet".into()),
                    (_, some) => {
                        let some = many(some as u64, "change", "changes");
                        Some(format!("{some} not applied yet"))
                    }
                },
                is_open: open == Some(place),
            }
        });
        all.collect()
    }

    /// What somebody decided about single titles: `8 films`, and `14 left
    /// out`.
    pub fn picks(&self) -> Option<(String, Option<String>)> {
        let all = self.now.preview.as_ref()?;
        let (taken, words) = both(all, |side| side.picked);
        let (out, _) = both(all, |side| side.left_out);
        let left =
            (out > 0).then(|| format!("{} left out", count(number(out))));
        (taken + out > 0).then_some((words, left))
    }

    /// The rule that the details are about. Until somebody opens one, it is
    /// the first.
    fn open(&self) -> Option<usize> {
        let first = (!self.drafts.is_empty()).then_some(0);
        self.open.filter(|at| *at < self.drafts.len()).or(first)
    }

    fn open_draft(&self) -> Option<&Draft> {
        self.drafts.get(self.open()?)
    }

    /// Whether somebody has opened it.
    pub fn is_opened(&self) -> bool {
        self.open.is_some()
    }

    /// Whether it is about series, and not about films.
    pub fn has_series(&self) -> bool {
        self.open_draft().is_some_and(|one| one.series)
    }

    /// Whether some are for films and some for series.
    pub fn has_both(&self) -> bool {
        let series = self.drafts.iter().filter(|one| one.series).count();
        series > 0 && series < self.drafts.len()
    }

    /// The open one, to write in.
    pub(super) fn form(
        &self,
        ground: Ground<'_>,
        has_both: bool,
    ) -> Option<Form<'_>> {
        let (place, draft) = (self.open()?, self.open_draft()?);
        let rule = self.before(draft);
        let was = rule.map(|rule| Draft::of(place, rule));
        let was = was.as_ref();
        let homes = fitting(draft.series, ground.homes);
        let mut homes: Vec<_> =
            homes.map(|one| (one.id, one.name.clone())).collect();
        let library = draft.library(ground.homes);
        if let Some(other) = library
            && !homes.iter().any(|(id, _)| *id == other)
        {
            homes.push((other, "A library that you may not see".into()));
        }
        let (languages, more) =
            draft.languages(ground.languages, was, self.spoken);
        let notes = rule.map(|rule| draft.notes(rule, ground));
        Some(Form {
            place,
            draft,
            title: match rule {
                Some(_) => format!("Rule for {}", draft.kind()),
                None => format!("New rule for {}", draft.kind()),
            },
            has_kinds: has_both && rule.is_none(),
            libraries: homes,
            library,
            sections: draft.sections(ground.sections, was),
            has_search: draft.among(ground.sections).count() >= MANY,
            languages,
            more,
            heights: draft.heights(),
            notes: notes.unwrap_or_default(),
        })
    }

    /// The words above what happens to titles.
    pub fn foresees(&self) -> &'static str {
        match self.is_changed() {
            true => "What your changes do",
            false => "What they do now",
        }
    }

    /// Nobody looks at one of them alone any more.
    pub(crate) fn shut(&mut self) {
        self.tidy();
        self.open = None;
    }

    /// What happens to titles of the kind of the open rule.
    pub fn happens(&self) -> Vec<Happens> {
        let is_changed = self.is_changed();
        let side = self.current().and_then(|all| side(all, self.has_series()));
        let Some(side) = side else {
            return Vec::new();
        };
        let all = match is_changed {
            true => [Part::Comes, Part::Leaves, Part::Stays, Part::Unclear],
            false => [Part::Stays, Part::Comes, Part::Leaves, Part::Unclear],
        };
        let all = all.into_iter().map(|part| Happens {
            part,
            name: part.title(is_changed),
            count: part.of(side),
        });
        // Those that count bring a few in and out only now and then.
        let has_some = |one: &Happens| one.count > 0 || one.part == Part::Stays;
        all.filter(|one| is_changed || has_some(one)).collect()
    }

    /// The one of these that somebody sees the titles of.
    pub fn part(&self) -> Option<Part> {
        let all = self.happens();
        let some = || all.iter().filter(|one| one.count > 0);
        let wanted = self.wall.wanted;
        let wanted = some().find(|one| Some(one.part) == wanted);
        wanted.or(some().next()).map(|one| one.part)
    }

    /// The titles that it happens to.
    pub fn titles(&self) -> &[Offer] {
        &self.wall.titles
    }

    /// Whether more than the first rows of them are to be seen.
    pub fn is_whole(&self) -> bool {
        self.wall.is_whole
    }

    /// Whether there are more to ask for.
    pub fn has_more(&self) -> bool {
        self.wall.more
    }

    /// `11,705 films now`: how many stay out, and why.
    pub fn out(&self) -> Option<(String, Vec<Reason>)> {
        let series = self.has_series();
        let side = side(self.now.preview.as_ref()?, series)?;
        let sum = side.left_out + side.out.iter().map(|(_, n)| n).sum::<i64>();
        let reason = |why: Option<Why>, name: &str, count| Reason {
            why,
            name: name.to_owned(),
            count,
            share: count as f64 / sum.max(1) as f64,
        };
        let all = side.out.iter();
        let all =
            all.map(|(why, some)| reason(Some(*why), why.title(series), *some));
        let left = reason(None, "You left it out", side.left_out);
        let mut all: Vec<_> = all.chain([left]).collect();
        all.retain(|one| one.count > 0);
        all.sort_by_key(|one| -one.count);
        (sum > 0).then(|| (format!("{} now", kind(sum, series)), all))
    }

    /// `214 films come in and 31 leave`, as far as anybody knows.
    pub fn effect(&self) -> Option<String> {
        let all = self.then.preview.as_ref()?;
        all.films.as_ref()?;
        let (comes, come) = both(all, |side| side.comes);
        let (leaves, leave) = both(all, |side| side.leaves);
        let enter = word(comes, "comes in", "come in");
        let go = word(leaves, "leaves", "leave");
        Some(match (comes, leaves) {
            (0, 0) => "Nothing comes in, and nothing leaves".into(),
            (_, 0) => format!("{come} {enter}"),
            (0, _) => format!("{leave} {go}"),
            _ => {
                format!("{come} {enter} and {} {go}", count(number(leaves)))
            }
        })
    }

    /// What the bar below the page says, once somebody has changed something.
    pub(super) fn bar(&self, homes: &[Home]) -> Option<Bar> {
        let changes = self.changes();
        let missing = self.written(homes).err();
        let quiet = |words: String| (words, Mood::Quiet);
        let (note, mood) = match self.wrong.as_ref().or(missing.as_ref()) {
            Some(wrong) => (format!("{wrong}."), Mood::Wrong),
            None if self.is_looking() => {
                quiet("Looking what they do\u{2026}".into())
            }
            None => {
                let effect = self.effect().map(|one| format!("{one}."));
                let effect = effect.or_else(|| self.sentence());
                let soon = "Titles come and go soon after that.";
                quiet(effect.unwrap_or_else(|| soon.into()))
            }
        };
        let title = many(changes as u64, "change", "changes");
        (changes > 0).then(|| Bar {
            title: format!("{title} not applied yet"),
            note,
            mood,
            can_save: missing.is_none() && !self.is_looking(),
        })
    }

    /// The same below a new source whose first rule somebody writes.
    pub(super) fn first(&self, homes: &[Home]) -> Bar {
        let draft = self.open_draft().filter(|one| one.takes_some());
        let Some((draft, bar)) = draft.zip(self.bar(homes)) else {
            return Bar {
                title: "Nothing is chosen yet".into(),
                note: "Nothing comes in until you choose.".into(),
                mood: Mood::Quiet,
                can_save: false,
            };
        };
        let title = match draft.all {
            true => "All sections are chosen".into(),
            false => {
                let some = draft.sections.len() as u64;
                format!("{} chosen", many(some, "section", "sections"))
            }
        };
        let home = draft.library(homes);
        let home = homes.iter().find(|one| Some(one.id) == home);
        let home = home.filter(|_| bar.can_save);
        let note = match home.zip(self.would_come()) {
            Some((home, some)) => {
                format!("{some} would come into {} so far.", home.name)
            }
            None => bar.note,
        };
        Bar {
            title,
            note,
            mood: bar.mood,
            can_save: bar.can_save,
        }
    }

    /// How many titles would come in with the first rule of a new source.
    fn coming(&self) -> Option<i64> {
        let all = self.then.preview.as_ref().filter(|_| self.is_changed())?;
        let side = side(all, self.has_series())?;
        Some(side.comes + side.stays + side.unclear)
    }

    /// The same in words.
    pub fn would_come(&self) -> Option<String> {
        Some(kind(self.coming()?, self.has_series()))
    }

    /// What to say instead of those titles, if there are none.
    pub(super) fn awaits(&self, homes: &[Home]) -> Option<&'static str> {
        let draft = self.open_draft().filter(|one| one.takes_some());
        if draft.is_none() || self.written(homes).is_err() {
            return Some(AWAITS);
        }
        let is_none = self.coming() == Some(0) && !self.is_looking();
        (is_none && self.wall.titles.is_empty()).then_some(NONE_FITS)
    }

    /// Forgets what somebody changed.
    pub(crate) fn discard(&mut self) {
        let known = self.known.iter().flatten().enumerate();
        self.drafts = known.map(|(at, rule)| Draft::of(at, rule)).collect();
        self.open = self.open.filter(|at| *at < self.drafts.len());
        self.then = Foreseen::default();
        self.wrong = None;
        self.wall.is_old = true;
    }

    /// Takes those away that nobody has written anything into.
    pub(super) fn tidy(&mut self) {
        let open = self.open.and_then(|at| self.drafts.get(at).cloned());
        self.drafts.retain(|one| !one.is_blank());
        self.open = open
            .and_then(|open| self.drafts.iter().position(|one| *one == open));
    }

    /// Opens the first rule of a new source, for films or for series.
    pub(super) fn begin(&mut self, series: bool) {
        if !self.is_known() {
            return;
        }
        let at = self.drafts.iter().position(|one| one.series == series);
        if at.is_none() {
            self.drafts.push(Draft::new(series));
        }
        self.open = at.or(Some(self.drafts.len() - 1));
    }

    /// The catalogue is another one by now.
    pub(super) fn turn_old(&mut self) {
        self.now.is_old = true;
        self.then.is_old = true;
    }

    /// Asks which ones there are, unless somebody changes them.
    pub(super) fn ask(&mut self, asks: &mut Asks<'_>) -> Option<Request> {
        if self.is_saving() || self.is_changed() {
            return None;
        }
        let (number, request) = asks.get(About::Rules, RULES);
        self.waits = Some(number);
        self.trouble = None;
        Some(request)
    }

    /// Asks what nobody knows yet and somebody can see: what they do, and
    /// which titles that happens to.
    pub(super) fn look(
        &mut self,
        ground: Ground<'_>,
        asks: &mut Asks<'_>,
    ) -> Vec<Request> {
        if !self.is_shown || !self.is_known() {
            return Vec::new();
        }
        let effect = self.ask_effect(ground.homes, asks);
        let titles = self.ask_titles(ground.homes, asks);
        effect.into_iter().chain(titles).collect()
    }

    fn ask_effect(
        &mut self,
        homes: &[Home],
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        // They go one after the other, however fast somebody is.
        if self.looks.is_some() {
            return None;
        }
        let is_now = self.now.is_old;
        let rules = if is_now {
            self.known.clone()?
        } else if self.then.is_old && self.is_changed() {
            self.written(homes).ok()?
        } else {
            return None;
        };
        let body = json(&rules);
        let asked = asks.send(About::Preview, Method::Post, PREVIEW, body);
        self.looks = Some((asked.0, is_now));
        let of = if is_now {
            &mut self.now
        } else {
            &mut self.then
        };
        of.is_old = false;
        Some(asked.1)
    }

    /// Asks for titles that something happens to, from the first.
    fn ask_titles(
        &mut self,
        homes: &[Home],
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        // What they do comes first, and says how many there are.
        if self.is_looking() {
            return None;
        }
        let Some(part) = self.part() else {
            self.wall.titles.clear();
            (self.wall.of, self.wall.more) = (None, false);
            return None;
        };
        let of = Some((part, self.has_series()));
        if self.wall.of == of && !self.wall.is_old {
            return None;
        }
        (self.wall.of, self.wall.is_old) = (of, false);
        self.ask_page(None, homes, asks)
    }

    fn ask_page(
        &mut self,
        after: Option<Uuid>,
        homes: &[Home],
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        let (part, series) = self.wall.of?;
        let rules = match self.is_changed() {
            true => self.written(homes).ok()?,
            false => self.known.clone()?,
        };
        let part = part.name();
        let mut path = format!("{PREVIEW_TITLES}?part={part}&series={series}");
        if let Some(after) = after {
            path += &format!("&after={after}");
        }
        let body = json(&rules);
        let asked = asks.send(About::Foreseen, Method::Post, &path, body);
        self.wall.waits = Some((asked.0, after.is_none()));
        Some(asked.1)
    }

    /// They are others than a moment ago, so nobody knows what they do.
    fn change(&mut self) {
        self.then.is_old = true;
        self.wall.is_old = true;
        self.wrong = None;
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        ground: Ground<'_>,
        asks: &mut Asks<'_>,
    ) -> Vec<Request> {
        if self.is_saving() || !self.is_known() {
            return Vec::new();
        }
        match action {
            Action::Add => {
                let series = self.has_series();
                self.tidy();
                self.drafts.push(Draft::new(series));
                self.open = Some(self.drafts.len() - 1);
            }
            Action::Look(at) => {
                self.open = at.filter(|at| *at < self.drafts.len());
            }
            Action::Begin(series) => {
                self.tidy();
                self.begin(series);
            }
            Action::Remove(at) if at < self.drafts.len() => {
                self.drafts.remove(at);
                self.open = None;
                self.change();
            }
            Action::Remove(_) => {}
            Action::Edit(at, edit) => {
                let is_change = !matches!(edit, Edit::Find(_));
                if let Some(draft) = self.drafts.get_mut(at) {
                    draft.edit(edit, ground.sections);
                }
                if is_change {
                    self.change();
                }
            }
            Action::Languages(all) => self.spoken = all,
            Action::Show(part) => self.wall.wanted = Some(part),
            Action::Whole(all) => self.wall.is_whole = all,
            Action::More => {
                let last = self.wall.titles.last().map(|one| one.id);
                let can = self.wall.more && self.wall.waits.is_none();
                if let Some(last) = last.filter(|_| can) {
                    let page = self.ask_page(Some(last), ground.homes, asks);
                    return page.into_iter().collect();
                }
            }
            Action::Save => {
                let can = self.bar(ground.homes).is_some_and(|b| b.can_save);
                let rules = self.written(ground.homes).ok().filter(|_| can);
                let save = rules.map(|rules| self.send(&rules, asks));
                return save.into_iter().collect();
            }
            Action::Discard => self.discard(),
        }
        self.look(ground, asks)
    }

    /// What to send, or what is missing. Those that nobody has written
    /// anything into are left out.
    fn written(&self, homes: &[Home]) -> Result<Vec<Rule>, String> {
        let all = self.drafts.iter().filter(|one| !one.is_blank());
        all.map(|one| one.rule(homes)).collect()
    }

    pub(super) fn hear(
        &mut self,
        number: u64,
        rules: Result<Vec<Rule>, Trouble>,
    ) {
        if self.waits != Some(number) {
            return;
        }
        self.waits = None;
        match rules {
            Ok(rules) if self.known.as_ref() == Some(&rules) => {}
            Ok(rules) => {
                // Whoever changes them already goes on with that.
                let goes_on = self.is_changed();
                self.known = Some(rules);
                self.now.is_old = true;
                if !goes_on {
                    self.discard();
                }
            }
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }

    /// Takes in what rules do.
    pub(super) fn foresee(
        &mut self,
        number: u64,
        preview: Result<Preview, Trouble>,
    ) {
        let asked = self.looks.filter(|(asked, _)| *asked == number);
        let Some((_, is_now)) = asked else {
            return;
        };
        self.looks = None;
        self.wall.is_old = true;
        let of = if is_now {
            &mut self.now
        } else {
            &mut self.then
        };
        (of.preview, of.trouble) = match preview {
            Ok(preview) => (Some(preview), None),
            Err(trouble) => (None, Some(trouble.message)),
        };
    }

    /// Takes in titles that something happens to.
    pub(super) fn hear_titles(
        &mut self,
        number: u64,
        titles: Result<Vec<Offer>, Trouble>,
    ) {
        let asked = self.wall.waits.filter(|(asked, _)| *asked == number);
        let Some((_, is_first)) = asked else {
            return;
        };
        self.wall.waits = None;
        // An older server has no such list, and its numbers say enough.
        let titles = titles.unwrap_or_default();
        self.wall.more = titles.len() >= PAGE;
        if is_first {
            self.wall.titles.clear();
        }
        self.wall.titles.extend(titles);
    }

    /// The server has taken others, or not. Returns whether the page is still
    /// about them, and whether that was one more that nobody wrote here.
    pub(super) fn saved(
        &mut self,
        number: u64,
        rules: Result<Vec<Rule>, Trouble>,
    ) -> (bool, bool) {
        let is_here = self.saves == Some(number);
        let is_extra = std::mem::take(&mut self.adds);
        if is_here {
            self.saves = None;
        }
        match rules {
            Ok(rules) if is_extra => {
                // It stands behind all others, so those keep their places.
                let last = rules.iter().enumerate().next_back();
                let last = last.map(|(at, rule)| Draft::of(at, rule));
                self.drafts.extend(last);
                self.known = Some(rules);
                self.turn_old();
            }
            Ok(rules) => {
                self.known = Some(rules);
                // What was foreseen is how it is from now on.
                let then = std::mem::take(&mut self.then);
                self.now.preview = then.preview.or(self.now.preview.take());
                self.now.is_old = true;
                self.discard();
            }
            Err(trouble) if is_here && !is_extra => {
                self.wrong = Some(trouble.message);
            }
            Err(_) => {}
        }
        (is_here, is_extra)
    }
}
