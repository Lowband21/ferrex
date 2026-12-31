//! What is taken from a source by itself, as somebody changes it.

use super::{About, Asks};
use crate::{
    ask::{Method, Request, Trouble},
    clock::{count, many},
    libraries::{self, Libraries},
    origins::{PREVIEW, Preview, RULES, Rule, Section},
};
use ferrex_model::playback::names;
use serde::Serialize;
use std::collections::BTreeSet;
use uuid::Uuid;

/// The smallest pictures to choose from.
const HEIGHTS: [Option<i32>; 4] = [None, Some(720), Some(1080), Some(2160)];

/// What a part of a rule is called, and what it means.
pub type Words = (&'static str, &'static str);
/// Where titles go.
pub const LIBRARY: Words = (
    "New titles go to",
    "A title that one of your libraries has already gets another source \
     there instead",
);
/// What stands there until somebody has chosen one.
pub const CHOOSE: &str = "Choose a library";
/// Which titles it takes. [`Extent::help`] says what each choice means.
pub const SECTIONS: &str = "Sections";
/// Languages.
pub const LANGUAGES: Words = (
    "Languages",
    "As the source writes them, such as en, de. Leave it empty for all",
);
/// The smallest picture.
pub const HEIGHT: Words =
    ("Smallest picture", "Titles with a smaller one stay out");
/// What is for adults only.
pub const ADULT: Words = (
    "Titles for adults",
    "Takes what the source marks as meant for adults only",
);
/// What the source says too little about.
pub const UNSURE: Words = (
    "Titles that say too little",
    "Takes them although the source does not tell their language or picture",
);
/// What to say where rules would be, while there are none of a kind.
pub const NONE: &str =
    "No rule, so nothing is taken, not even what you pick in the catalogue";

/// Which titles a rule takes by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Extent {
    /// Those of every section.
    All,
    /// Those of some sections.
    #[default]
    Some,
    /// None. It only says where those go that somebody picks.
    Picked,
}

impl Extent {
    /// Those to choose from.
    pub const ALL: [Self; 3] = [Self::All, Self::Some, Self::Picked];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Some => "Some",
            Self::Picked => "Only what I pick",
        }
    }

    /// What it means, in a sentence.
    pub fn help(self) -> &'static str {
        match self {
            Self::All => "Takes from all of them, also from new ones",
            Self::Some => "Takes only from those that you choose",
            Self::Picked => {
                "Takes nothing by itself. Titles that you take one by one in \
                 the catalogue go to this library"
            }
        }
    }
}

/// A rule as somebody writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// Whether it is about series instead of films.
    pub series: bool,
    /// Where titles go that no library has yet.
    pub library: Option<Uuid>,
    /// Which titles it takes.
    pub extent: Extent,
    /// The keys of the sections that somebody chose.
    pub sections: BTreeSet<String>,
    /// The words that a section has to have to be shown to choose from.
    pub find: String,
    /// Languages as somebody types them.
    pub languages: String,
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
    /// Where titles go.
    Library(Uuid),
    /// Which titles it takes.
    Extent(Extent),
    /// Whether it takes from a section.
    Section(String, bool),
    /// Looks for a section.
    Find(String),
    /// Languages.
    Languages(String),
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
    /// Begins a new one for films, or for series.
    Add(bool),
    /// Takes one away, by its place among them.
    Remove(usize),
    /// Changes one.
    Edit(usize, Edit),
    /// Finds out what they would take.
    Preview,
    /// Saves them.
    Save,
    /// Goes back to those that are saved.
    Discard,
}

/// What the bar below the rules says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// Whether anything is changed.
    pub title: &'static str,
    /// What comes next.
    pub next: &'static str,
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
    /// What they would take as they are written now.
    preview: Option<Preview>,
    looks: Option<u64>,
    saves: Option<u64>,
    wrong: Option<String>,
}

impl Draft {
    fn of(rule: &Rule) -> Self {
        let extent = match rule.sections.as_deref() {
            None => Extent::All,
            Some([]) => Extent::Picked,
            Some(_) => Extent::Some,
        };
        let sections = rule.sections.iter().flatten().cloned();
        let languages = rule.languages.as_deref().unwrap_or_default();
        Self {
            series: rule.series,
            library: Some(rule.library),
            extent,
            sections: sections.collect(),
            find: String::new(),
            languages: languages.join(", "),
            height: rule.min_height,
            adult: rule.adult,
            unsure: rule.unsure,
        }
    }

    /// A new one. If there is only one library for it, titles go there.
    fn new(series: bool, libraries: Option<&Libraries>) -> Self {
        let mut fit = fitting(series, libraries).map(|one| one.id);
        let first = fit.next();
        Self {
            series,
            library: first.filter(|_| fit.next().is_none()),
            ..Self::default()
        }
    }

    /// Whether it says the same as another one, whatever somebody looks for
    /// in them.
    fn is_like(&self, other: &Self) -> bool {
        let mine = Self {
            find: other.find.clone(),
            ..self.clone()
        };
        mine == *other
    }

    fn edit(&mut self, edit: Edit) {
        match edit {
            Edit::Library(library) => self.library = Some(library),
            Edit::Extent(extent) => self.extent = extent,
            Edit::Section(key, true) => {
                self.sections.insert(key);
            }
            Edit::Section(key, false) => {
                self.sections.remove(&key);
            }
            Edit::Find(words) => self.find = words,
            Edit::Languages(text) => self.languages = text,
            Edit::Height(height) => self.height = height,
            Edit::Adult(adult) => self.adult = adult,
            Edit::Unsure(unsure) => self.unsure = unsure,
        }
    }

    /// Where its titles can go, by name.
    pub fn libraries(&self, all: Option<&Libraries>) -> Vec<(Uuid, String)> {
        let fit = fitting(self.series, all);
        let mut fit: Vec<_> =
            fit.map(|one| (one.id, one.name.clone())).collect();
        let is_known = |id: &Uuid| fit.iter().any(|(one, _)| one == id);
        if let Some(other) = self.library.filter(|id| !is_known(id)) {
            fit.push((other, "A library that you may not see".into()));
        }
        fit
    }

    /// The smallest pictures to choose from. One that was set elsewhere is
    /// among them.
    pub fn heights(&self) -> Vec<(Option<i32>, String)> {
        let mut all = HEIGHTS.to_vec();
        if !all.contains(&self.height) {
            all.push(self.height);
            all.sort_unstable();
        }
        let name = |height: Option<i32>| {
            let height = height.and_then(|one| u32::try_from(one).ok());
            height.map_or_else(|| "Any".into(), names::size)
        };
        all.into_iter().map(|one| (one, name(one))).collect()
    }

    /// Whether it asks for something that a source can leave out.
    pub fn asks_for_more(&self) -> bool {
        !self.languages.trim().is_empty() || self.height.is_some()
    }

    /// Those of some sections to choose from, each with whether it is chosen.
    pub fn choices<'a>(
        &'a self,
        all: impl Iterator<Item = &'a Section>,
    ) -> impl Iterator<Item = (&'a Section, bool)> {
        let find = self.find.trim().to_lowercase();
        let fits =
            move |one: &&Section| one.name.to_lowercase().contains(&find);
        all.filter(fits)
            .map(|one| (one, self.sections.contains(&one.key)))
    }

    /// `2 of 5 sections are chosen`.
    pub fn chosen(&self, all: usize) -> String {
        let (some, all) = (self.sections.len() as u64, all as u64);
        let all = many(all, "section is", "sections are");
        format!("{} of {all} chosen", count(some))
    }

    /// What it is about.
    pub fn kind(&self) -> &'static str {
        if self.series { "series" } else { "films" }
    }

    /// What to send, or what is wrong with it.
    fn rule(&self) -> Result<Rule, String> {
        let wrong = |what| Err(format!("A rule for {} {what}", self.kind()));
        let Some(library) = self.library else {
            return wrong("needs a library");
        };
        let nothing_more = Rule {
            series: self.series,
            library,
            sections: Some(Vec::new()),
            languages: None,
            min_height: None,
            adult: false,
            unsure: false,
        };
        let sections: Vec<_> = self.sections.iter().cloned().collect();
        let sections = match self.extent {
            Extent::Picked => return Ok(nothing_more),
            Extent::All => None,
            Extent::Some if sections.is_empty() => {
                return wrong("needs at least one section");
            }
            Extent::Some => Some(sections),
        };
        let languages = self.languages.split([',', ';', ' ']);
        let languages = languages.filter(|one| !one.is_empty());
        let languages: Vec<_> = languages.map(str::to_lowercase).collect();
        let is_short = |one: &String| {
            let letters = one.bytes().all(|letter| letter.is_ascii_lowercase());
            letters && (2..=3).contains(&one.len())
        };
        if !languages.iter().all(is_short) {
            return wrong("needs short names of languages, such as en or de");
        }
        Ok(Rule {
            sections,
            languages: (!languages.is_empty()).then_some(languages),
            min_height: self.height,
            adult: self.adult,
            unsure: self.unsure,
            ..nothing_more
        })
    }
}

/// The heading above the rules for films, or for series.
pub fn heading(series: bool) -> &'static str {
    if series { "Series" } else { "Films" }
}

/// Libraries for films, or for series.
fn fitting(
    series: bool,
    all: Option<&Libraries>,
) -> impl Iterator<Item = &libraries::Library> {
    let kind = match series {
        true => libraries::Kind::Series,
        false => libraries::Kind::Films,
    };
    let all = all.into_iter().flat_map(|known| &known.all);
    all.filter(move |one| !one.recordings && one.kind == kind)
}

fn json(what: &impl Serialize) -> Option<String> {
    serde_json::to_string(what).ok()
}

impl Rules {
    /// Whether the server has told them.
    pub fn is_known(&self) -> bool {
        self.known.is_some()
    }

    /// Why it has not.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref()
    }

    /// Those for films or for series as they are written now, each with its
    /// place among all.
    pub fn of(&self, series: bool) -> impl Iterator<Item = (usize, &Draft)> {
        let all = self.drafts.iter().enumerate();
        all.filter(move |(_, one)| one.series == series)
    }

    /// What they would take, once somebody has asked, and what happens to
    /// the rest.
    pub fn preview(&self) -> Option<String> {
        let mut said = self.preview.as_ref()?.say();
        // Before the first rule, nothing is there that could leave.
        if self.known.iter().flatten().next().is_some() {
            said += " What no rule takes any more leaves your libraries, and \
                     what people watched stays.";
        }
        Some(said)
    }

    /// Whether somebody is about to hear that.
    pub fn is_looking(&self) -> bool {
        self.looks.is_some()
    }

    /// Whether they are on their way to the server.
    pub fn is_saving(&self) -> bool {
        self.saves.is_some()
    }

    /// Whether they are others than those that count now.
    pub fn is_changed(&self) -> bool {
        let known = self.known.iter().flatten().map(Draft::of);
        let known: Vec<_> = known.collect();
        let mut pairs = known.iter().zip(&self.drafts);
        known.len() != self.drafts.len()
            || !pairs.all(|(was, now)| was.is_like(now))
    }

    /// Whether somebody still has to look at what they would take, before
    /// they can be saved.
    pub fn needs_a_look(&self) -> bool {
        self.is_changed() && self.preview.is_none()
    }

    /// Why they cannot be looked at or saved as they are.
    pub fn wrong(&self) -> Option<String> {
        self.wrong.as_ref().map(|wrong| format!("{wrong}."))
    }

    /// What the bar below them says.
    pub fn bar(&self) -> Bar {
        let (title, next) = match (self.is_changed(), &self.preview) {
            (false, _) => ("Nothing to save", "These rules count now."),
            (true, None) => {
                ("Not saved yet", "Look first at what they would take.")
            }
            (true, Some(_)) => {
                ("Not saved yet", "Titles come and go soon after that.")
            }
        };
        Bar { title, next }
    }

    /// Whether one of those that count now says where films go, or series.
    pub(super) fn has_library(&self, series: bool) -> bool {
        let known = self.known.as_ref();
        known.is_none_or(|all| all.iter().any(|one| one.series == series))
    }

    /// Forgets what somebody changed.
    pub(crate) fn discard(&mut self) {
        let known = self.known.iter().flatten();
        self.drafts = known.map(Draft::of).collect();
        self.change();
        self.saves = None;
    }

    /// What they would take is no longer what somebody has seen.
    fn change(&mut self) {
        self.preview = None;
        self.looks = None;
        self.wrong = None;
    }

    pub(super) fn ask(&mut self, asks: &mut Asks<'_>) -> Request {
        let (number, request) = asks.get(About::Rules, RULES);
        self.waits = Some(number);
        self.trouble = None;
        request
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        libraries: Option<&Libraries>,
        asks: &mut Asks<'_>,
    ) -> Option<Request> {
        if self.is_saving() || !self.is_known() {
            return None;
        }
        match action {
            Action::Add(series) => {
                self.drafts.push(Draft::new(series, libraries));
                self.change();
            }
            Action::Remove(at) if at < self.drafts.len() => {
                self.drafts.remove(at);
                self.change();
            }
            Action::Remove(_) => {}
            Action::Edit(at, Edit::Find(words)) => {
                let draft = self.drafts.get_mut(at)?;
                draft.edit(Edit::Find(words));
            }
            Action::Edit(at, edit) => {
                self.drafts.get_mut(at)?.edit(edit);
                self.change();
            }
            Action::Preview if self.is_looking() => {}
            Action::Preview => {
                let rules = self.written()?;
                let (about, body) = (About::Preview, json(&rules));
                let asked = asks.send(about, Method::Post, PREVIEW, body);
                self.looks = Some(asked.0);
                return Some(asked.1);
            }
            Action::Save if self.needs_a_look() || !self.is_changed() => {}
            Action::Save => {
                let rules = self.written()?;
                let (about, body) = (About::NewRules, json(&rules));
                let asked = asks.send(about, Method::Put, RULES, body);
                self.saves = Some(asked.0);
                return Some(asked.1);
            }
            Action::Discard => self.discard(),
        }
        None
    }

    /// All of them to send, unless something is wrong with one.
    fn written(&mut self) -> Option<Vec<Rule>> {
        let all: Result<Vec<_>, _> =
            self.drafts.iter().map(Draft::rule).collect();
        self.wrong = all.as_ref().err().cloned();
        all.ok()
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
            Ok(rules) => {
                // What somebody writes meanwhile stays.
                let is_changed = self.is_changed();
                self.known = Some(rules);
                if !is_changed {
                    self.discard();
                }
            }
            Err(trouble) => self.trouble = Some(trouble.message),
        }
    }

    pub(super) fn foresee(
        &mut self,
        number: u64,
        preview: Result<Preview, Trouble>,
    ) {
        if self.looks != Some(number) {
            return;
        }
        self.looks = None;
        match preview {
            Ok(preview) => self.preview = Some(preview),
            Err(trouble) => self.wrong = Some(trouble.message),
        }
    }

    /// Returns whether somebody still looks at those that were sent.
    pub(super) fn saved(
        &mut self,
        number: u64,
        rules: Result<Vec<Rule>, Trouble>,
    ) -> bool {
        if self.saves != Some(number) {
            return false;
        }
        self.saves = None;
        match rules {
            Ok(rules) => {
                self.known = Some(rules);
                self.discard();
            }
            Err(trouble) => self.wrong = Some(trouble.message),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ask::Ask, page::Tab, review::Told, sample, sources::SourcesDesk,
    };

    /// A desk with the rules of the first source.
    fn desk(rules: &[Rule]) -> SourcesDesk {
        let mut desk = SourcesDesk::default();
        desk.hear_all(sample::origins());
        let mut requests = desk.show(Tab::Taking);
        assert_eq!(requests.len(), 2, "its sections and rules");
        answer(&mut desk, requests.pop().unwrap(), &rules);
        desk
    }

    fn answer(
        desk: &mut SourcesDesk,
        request: Request,
        data: &impl Serialize,
    ) -> Option<Told> {
        let Ask::Source(number, about) = request.ask else {
            panic!("{request:?}")
        };
        let answer = Ok((200, sample::answer(data)));
        desk.hear(number, about, answer, 0)
    }

    fn act(desk: &mut SourcesDesk, action: Action) -> Option<Request> {
        desk.rule(action, Some(&sample::libraries())).pop()
    }

    fn sent(request: &Request) -> Vec<Rule> {
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
    }

    #[test]
    fn recording_libraries_cannot_take_titles() {
        let mut all = sample::libraries();
        for series in [true, false] {
            assert!(fitting(series, Some(&all)).next().is_some());
        }
        for library in &mut all.all {
            library.recordings = true;
        }
        for series in [true, false] {
            assert!(fitting(series, Some(&all)).next().is_none());
        }
    }

    #[test]
    fn rules_are_looked_at_before_they_are_saved() {
        let known = sample::rules();
        let mut desk = desk(&known);
        assert_eq!(act(&mut desk, Action::Save), None, "nothing is changed");
        let edit = |edit| Action::Edit(0, edit);
        act(&mut desk, edit(Edit::Languages("EN; de".into())));
        assert!(desk.rules.needs_a_look());
        assert_eq!(act(&mut desk, Action::Save), None, "nobody has looked");
        let look = act(&mut desk, Action::Preview).unwrap();
        let asked = &sent(&look)[0];
        let languages = asked.languages.as_deref().unwrap();
        assert_eq!(languages, ["en", "de"], "as sources are read");
        assert_eq!(act(&mut desk, Action::Preview), None, "once is enough");

        // It is about what was there before the next change.
        act(&mut desk, edit(Edit::Adult(true)));
        answer(&mut desk, look, &sample::preview());
        assert_eq!(desk.rules.preview(), None);
        let look = act(&mut desk, Action::Preview).unwrap();
        answer(&mut desk, look, &sample::preview());
        let said = desk.rules.preview().unwrap();
        assert!(said.starts_with(&sample::preview().say()), "{said}");
        assert!(said.ends_with("what people watched stays."), "{said}");
        // Whoever looks for a section changes nothing.
        act(&mut desk, edit(Edit::Find("crime".into())));
        let save = act(&mut desk, Action::Save).unwrap();
        assert_eq!(save.method, Method::Put);
        act(&mut desk, edit(Edit::Adult(false)));
        let rules = sent(&save);
        assert!(rules[0].adult && rules[1..] == known[1..]);
        let told = answer(&mut desk, save, &rules).unwrap();
        assert!(!told.wrong && told.text.starts_with("Saved"));
        assert!(!desk.rules.is_changed());
        act(&mut desk, Action::Remove(0));
        assert!(desk.rules.is_changed());
        act(&mut desk, Action::Discard);
        assert!(!desk.rules.is_changed());
    }

    #[test]
    fn a_rule_says_what_it_needs() {
        let mut desk = desk(&[]);
        assert!(desk.lacks_library(), "picked films have nowhere to go");
        act(&mut desk, Action::Add(false));
        let films = sample::libraries().all[1].id;
        for (edit, wrong) in [
            (
                Edit::Find(String::new()),
                "A rule for films needs a library.",
            ),
            (
                Edit::Library(films),
                "A rule for films needs at least one section.",
            ),
            (
                Edit::Languages("german".into()),
                "A rule for films needs at least one section.",
            ),
            (
                Edit::Extent(Extent::All),
                "A rule for films needs short names of languages, such as en \
                 or de.",
            ),
        ] {
            act(&mut desk, Action::Edit(0, edit));
            assert_eq!(act(&mut desk, Action::Preview), None);
            assert_eq!(desk.rules.wrong().as_deref(), Some(wrong));
        }
        // Without anything that it takes by itself, the rest is no matter.
        act(&mut desk, Action::Edit(0, Edit::Extent(Extent::Picked)));
        let look = act(&mut desk, Action::Preview).unwrap();
        let expected = Rule {
            series: false,
            library: films,
            sections: Some(Vec::new()),
            languages: None,
            min_height: None,
            adult: false,
            unsure: false,
        };
        assert_eq!(Draft::of(&expected).extent, Extent::Picked);
        assert_eq!(sent(&look), [expected]);

        // There is only one library for series.
        act(&mut desk, Action::Add(true));
        let (at, series) = desk.rules.of(true).next().unwrap();
        assert_eq!(
            (at, series.library),
            (1, Some(sample::libraries().all[2].id))
        );
    }
}
