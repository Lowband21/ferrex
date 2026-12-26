//! What another program tells, whatever its messages look like.
//!
//! Nobody has to know the program for that. A message is read for the paths
//! that it has, wherever they stand, for what became of them, and for the
//! numbers of the titles.
//!
//! What really happened is on the disk, so it does no harm to look once too
//! often. A deletion has to be clear: one that nobody notices is found out a
//! little later, but a wrong one costs a title. So do the numbers: without
//! one, the name of the file decides, but a wrong one brings the wrong title.

use super::folders::{is_file, parts, title_of};
use ferrex_core::{
    database::repositories::match_hints::TitleIds,
    domain::scan::actors::is_media_file_path,
};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    iter::successors,
    path::Path,
};
use url::{Url, form_urlencoded};

/// So many paths are read. All episodes of a long series can be in a single
/// message.
const MOST: usize = 2_000;
/// So many parts are read. Every path can have several around it.
const PARTS: usize = 20_000;
/// So deep may something lie in a message.
const DEEPEST: usize = 24;
/// No path is longer than that.
const LONGEST: usize = 4_096;
/// What says that something happened has fewer letters and words than that.
const LETTERS: usize = 60;
const WORDS: usize = 6;

/// What was there before, or where something came from.
const WAS: &[&str] = &[
    "before",
    "download",
    "downloaded",
    "downloads",
    "former",
    "from",
    "input",
    "old",
    "origin",
    "original",
    "prev",
    "previous",
    "recycle",
    "source",
    "src",
    "temp",
    "tmp",
    "torrent",
    "trash",
];
/// A place on a disk.
const PLACE: &[&str] = &[
    "dest",
    "destination",
    "dir",
    "directories",
    "directory",
    "file",
    "files",
    "folder",
    "folders",
    "location",
    "path",
    "paths",
    "target",
];
/// A folder that titles lie in.
const ROOT: &[&str] = &["libraries", "library", "root", "roots"];
/// A place in a browser, or of the program itself. It can look like a path.
const ADDRESS: &[&str] = &[
    "api", "cover", "endpoint", "href", "icon", "image", "images", "link",
    "links", "log", "logs", "poster", "slug", "uri", "url", "urls",
];
/// What has numbers of its own, which are not those of the title.
const OTHER: &[&str] = &[
    "collection",
    "collections",
    "episode",
    "episodes",
    "season",
    "seasons",
];
/// What often stands for other titles. Its numbers count if the path of a
/// title stands right beside them.
const APART: &[&str] = &[
    "candidate",
    "candidates",
    "recommendations",
    "release",
    "remote",
    "result",
    "results",
    "search",
    "similar",
];
/// What says that something happened.
const EVENT: &[&str] =
    &["action", "change", "event", "kind", "operation", "type"];
const STATE: &[&str] = &["state", "status"];
const WHY: &[&str] = &["cause", "reason", "trigger"];
/// What describes the title. A film can be called "Deleted Scenes".
const ABOUT: &[&str] = &[
    "description",
    "genre",
    "genres",
    "group",
    "label",
    "labels",
    "language",
    "languages",
    "name",
    "overview",
    "plot",
    "quality",
    "summary",
    "tag",
    "tags",
    "title",
];
const BEGUN: &[&str] = &[
    "began", "begin", "begun", "grab", "grabbed", "start", "started",
    "starting",
];
const DONE: &[&str] = &[
    "complete",
    "completed",
    "done",
    "downloaded",
    "finished",
    "imported",
    "succeeded",
    "success",
];
/// What says that something is there now.
const BROUGHT: &[&str] = &[
    "add",
    "added",
    "copied",
    "created",
    "download",
    "downloaded",
    "import",
    "imported",
    "moved",
    "new",
    "ready",
    "recorded",
    "renamed",
    "saved",
];
/// How words begin that say that something was deleted.
const REMOVED: &[&str] = &["delet", "remov"];
/// Or that something better took its place.
const REPLACED: &[&str] = &["overrid", "overwr", "replac", "upgrad"];
/// What is only missing may come back.
const LOST: &[&str] = &["lost", "missing"];
/// The other words of a deletion that is about a whole file or title. One such
/// as `commercials_removed` is about something in the file, and `source
/// deleted` about what is in no library.
const WHOLE: &[&str] = &[
    "a",
    "all",
    "been",
    "by",
    "complete",
    "completed",
    "disk",
    "done",
    "episode",
    "episodes",
    "event",
    "file",
    "files",
    "film",
    "films",
    "finished",
    "folder",
    "folders",
    "for",
    "from",
    "has",
    "is",
    "item",
    "items",
    "library",
    "manually",
    "media",
    "movie",
    "movies",
    "of",
    "on",
    "path",
    "paths",
    "program",
    "recorded",
    "recording",
    "recordings",
    "season",
    "seasons",
    "series",
    "show",
    "shows",
    "success",
    "successfully",
    "the",
    "title",
    "titles",
    "tv",
    "user",
    "video",
    "videos",
    "was",
    "were",
];
/// Folders that something is downloaded to have such names.
const DOWNLOADS: &[&str] = &[
    "complete",
    "completed",
    "download",
    "downloaded",
    "downloading",
    "downloads",
    "incomplete",
    "nzb",
    "nzbs",
    "temp",
    "tmp",
    "torrent",
    "torrents",
    "usenet",
];
/// The endings of files that say nothing about a title.
const NO_TITLE: &[&str] = &[
    "bmp", "gif", "ico", "jpeg", "jpg", "json", "log", "nzb", "png", "svg",
    "tbn", "torrent", "txt", "webp", "xml",
];

/// What a message has that matters here.
#[derive(Debug, Default)]
pub(super) struct Message {
    pub told: Vec<Told>,
    /// Somebody only tries whether it gets through.
    pub is_test: bool,
    /// Something was only begun, so there is nothing to see yet.
    pub has_begun: bool,
    /// Something was deleted, and the message names nothing that is new.
    pub is_deletion: bool,
    /// It does not come back, and nothing better takes its place.
    pub is_for_good: bool,
    /// So much of it was left out, because it is too much.
    pub left: usize,
    /// Each comes after the one that it stands in.
    parts: Vec<Part>,
}

/// A path that a message has, as the program writes it.
#[derive(Debug, Clone)]
pub(super) struct Told {
    pub path: String,
    pub is: What,
    /// Whether it is a path for sure. A part of the address of a page looks
    /// the same.
    pub sure: bool,
    /// Everywhere that the message has it.
    stands: Vec<At>,
}

/// What a message says about a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    /// The message is about this one.
    Meant,
    /// It was deleted, and the message is about something else.
    Gone,
    /// Something was there before, or came from there.
    Was,
    /// Titles that the message is about lie in this folder.
    Around,
}

/// The title that a path belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Titled {
    pub name: String,
    /// It has a place in a library.
    pub is_here: bool,
}

impl Message {
    /// Reads what stands in the address and in the body: JSON of any shape,
    /// a form, or lines that are paths. Returns nothing if that is broken JSON.
    pub fn read(address: Option<&str>, body: &[u8]) -> Option<Self> {
        let mut reader = Reader::new();
        reader.form(address.unwrap_or_default());
        let text = String::from_utf8_lossy(body);
        let text = text.trim_start_matches('\u{feff}').trim();
        let json = text.starts_with(['{', '[', '"']);
        let json = json.then(|| serde_json::from_str(text).ok()).flatten();
        let is_broken = json.is_none() && is_meant_as_json(text);
        let has_paths = || text.lines().any(|line| whole_path(line).is_some());
        if let Some(value) = json {
            reader.value(&value, &[], At::default());
        } else if let Some(fields) = in_parts(text) {
            reader.fields(fields);
        } else if text.contains('=') && !has_paths() {
            reader.form(text);
        } else {
            reader.lines(text);
        }
        let is_read = !is_broken || !reader.read.is_empty();
        is_read.then(|| reader.end())
    }

    /// The numbers of each path, as far as it is clear whose they are. `titles`
    /// says which title every one of them belongs to.
    ///
    /// They are those of the title in the smallest part of the message around
    /// them that has one. If it has several, nobody knows whose they are.
    pub fn numbers(&self, titles: &[Option<Titled>]) -> Vec<TitleIds> {
        let claims = self.claims(titles);
        let numbers = self.told.iter().zip(titles).map(|(told, title)| {
            let mut all = Numbers::new();
            let title = title.as_ref().filter(|_| told.is == What::Meant);
            let Some(title) = title else {
                return TitleIds::default();
            };
            for at in &told.stands {
                let mut around = outwards(&self.parts, at.part);
                let nearest = around.find(|at| !claims[*at].numbers.is_empty());
                if let Some(claim) = nearest.map(|at| &claims[at])
                    && claim.whose == Whose::One(&title.name)
                {
                    all.extend(claim.numbers.iter().cloned());
                }
            }
            ids(&all)
        });
        numbers.collect()
    }

    /// Whose the numbers in each part are.
    fn claims<'a>(&self, titles: &'a [Option<Titled>]) -> Vec<Claim<'a>> {
        let mut claims: Vec<Claim<'a>> = Vec::new();
        claims.resize_with(self.parts.len(), Claim::default);
        let all = self.told.iter().zip(titles);
        let all = all.filter_map(|(told, one)| Some((told, one.as_ref()?)));
        for (told, title) in all.clone() {
            if title.is_here && told.is == What::Meant {
                for at in &told.stands {
                    claims[at.part].here.insert(at.field);
                }
            }
        }
        for (told, title) in all {
            let name = (told.is == What::Meant).then_some(&*title.name);
            for at in &told.stands {
                // The title can also have been worked on in another folder,
                // and then that has another name in the message.
                let mut here = claims[at.part].here.iter();
                if !title.is_here && here.any(|field| *field != at.field) {
                    continue;
                }
                claims[at.part].has_path = true;
                for at in outwards(&self.parts, at.part) {
                    claims[at].whose.add(Whose::of(name));
                }
            }
        }
        for (at, part) in self.parts.iter().enumerate().rev() {
            let mut numbers = part.own.clone();
            if claims[at].has_path {
                add(&mut numbers, &part.apart);
            }
            // What stands here counts more than what stands deeper.
            add(&mut numbers, &std::mem::take(&mut claims[at].numbers));
            match part.within {
                Some(around) if claims[at].whose == Whose::Nobody => {
                    claims[around].numbers.extend(numbers);
                }
                _ => claims[at].numbers = numbers,
            }
        }
        claims
    }

    /// Marks which parts have a path, and has the others say what they say to
    /// the part around them.
    fn hand_on(&mut self) {
        for one in self.told.iter().filter(|one| one.sure) {
            for at in &one.stands {
                let was = at.names.is_gone();
                let mut next = Some(at.part);
                while let Some(at) = next {
                    let part = &mut self.parts[at];
                    if part.has_path && (part.has_gone || !was) {
                        break;
                    }
                    part.has_path = true;
                    part.has_gone |= was;
                    next = part.within;
                }
            }
        }
        for at in (0..self.parts.len()).rev() {
            let Part { names, says, .. } = self.parts[at];
            let Some(around) = self.parts[at].within else {
                continue;
            };
            // What became of the source is no news about the title.
            if self.parts[at].has_path || names.was {
                continue;
            }
            let around = &mut self.parts[around].says;
            if matches!(names.by, Some(By::Event | By::State)) {
                for (known, new) in around.iter_mut().zip(says) {
                    *known = (*known).max(new);
                }
            } else {
                let said = says[By::Event as usize];
                let said = said.or(says[By::Hint as usize]);
                let known = &mut around[By::Hint as usize];
                *known = (*known).max(said);
            }
        }
    }

    /// What happened there, as the parts around it say.
    fn happened(&self, at: &At) -> Option<Kind> {
        let mut begun = None;
        for by in By::ALL {
            let said = outwards(&self.parts, at.part).find_map(|part| {
                let part = &self.parts[part];
                let said = part.says[by as usize]?;
                // `{"original": "/a", "file": "/b", "removed": true}` says
                // that only of the first one.
                let is_of_other = by == By::Flag
                    && said == Kind::Deleted
                    && part.has_gone
                    && !at.names.is_gone();
                (!is_of_other).then_some(said)
            });
            match said {
                // Whatever else it says came later.
                Some(Kind::Begun) => begun = begun.or(said),
                Some(_) => return said,
                None => {}
            }
        }
        begun
    }

    fn fate(&self, at: &At) -> Fate {
        let kind = match at.names.says {
            Some(Kind::Deleted) => Some(Kind::Deleted),
            says => self.happened(at).or(says),
        };
        match kind {
            Some(Kind::Deleted) => Fate::Gone,
            Some(Kind::Begun) => Fate::Begun,
            _ if at.names.was => Fate::Was,
            Some(Kind::Came) => Fate::Came,
            Some(Kind::Done) | None => Fate::Named,
        }
    }

    /// Finds out what the message says about each of its paths. If it says
    /// that something `returns`, nothing is gone for good.
    fn judge(&mut self, returns: bool) {
        let around = around_titles(&self.told);
        let places = self.told.iter().zip(&around).map(|(one, around)| {
            let fates = one.stands.iter().map(|at| self.fate(at));
            Place {
                key: key(&one.path),
                fate: fates.max().unwrap_or(Fate::Named),
                counts: one.sure && !around,
            }
        });
        let mut places: Vec<_> = places.collect();
        let gone = places.iter().filter(|one| one.has(Fate::Gone));
        let gone: HashSet<_> = gone.map(|one| one.key.clone()).collect();
        for one in &mut places {
            // What lies in a folder that was deleted is gone as well.
            if one.has(Fate::Named) && up(&one.key).any(|f| gone.contains(f)) {
                one.fate = Fate::Gone;
            }
        }
        let has = |fate| places.iter().any(|one| one.has(fate));
        // The folder that something was deleted from is nothing new.
        let gone = places.iter().filter(|one| one.has(Fate::Gone));
        let emptied: HashSet<_> = gone.flat_map(|one| up(&one.key)).collect();
        let mut named = places.iter().filter(|one| one.has(Fate::Named));
        let is_new = has(Fate::Came)
            || named.any(|one| !emptied.contains(one.key.as_str()));
        self.is_deletion = has(Fate::Gone) && !is_new;
        self.is_for_good = self.is_deletion && !returns;
        let has_begun = || self.happened(&At::default()) == Some(Kind::Begun);
        self.has_begun =
            ![Fate::Named, Fate::Gone, Fate::Came].into_iter().any(has)
                && (has(Fate::Begun) || has_begun());
        // If it names nothing else, it means what was there before.
        let only_was = places
            .iter()
            .all(|one| !one.counts || one.fate == Fate::Was);
        let is_source = |one: &Told| one.stands.iter().all(|at| at.names.was);
        let mut all = self.told.iter().zip(&places);
        let only_source =
            all.all(|(told, one)| !one.has(Fate::Gone) || is_source(told));
        for ((told, one), around) in
            self.told.iter_mut().zip(&places).zip(around)
        {
            let is_beside = is_source(told) && !only_source;
            told.is = match one.fate {
                _ if around => What::Around,
                Fate::Named | Fate::Came => What::Meant,
                Fate::Gone if !self.is_deletion => What::Gone,
                Fate::Gone if !is_beside => What::Meant,
                _ if only_was => What::Meant,
                _ => What::Was,
            };
        }
    }
}

/// Whether a text wants to be JSON, even if it is broken. One such as
/// `[info] Heat was added` does not.
fn is_meant_as_json(text: &str) -> bool {
    let inside = text.trim_start_matches('[').trim_start();
    let is_list = inside.len() < text.len();
    inside.starts_with('{') || (is_list && inside.starts_with('"'))
}

/// What became of a path. If the message has it in several places, the last of
/// these counts: what was deleted first and is there again is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fate {
    Was,
    Begun,
    Named,
    Gone,
    Came,
}

/// A path, while the message is judged.
struct Place {
    key: String,
    fate: Fate,
    /// It is one for sure, and not only a folder around the others.
    counts: bool,
}

impl Place {
    fn has(&self, fate: Fate) -> bool {
        self.counts && self.fate == fate
    }
}

/// The same for all ways to write a path.
fn key(path: &str) -> String {
    let start = path.chars().take_while(|c| matches!(c, '/' | '\\'));
    let start = "/".repeat(start.take(2).count());
    let key = start + &parts(path).join("/");
    // A machine with drives does not tell large letters from small ones.
    if path.starts_with('/') {
        key
    } else {
        key.to_lowercase()
    }
}

/// The key of a path, and those of all folders around it.
fn up(key: &str) -> impl Iterator<Item = &str> {
    successors(Some(key), |key| Some(&key[..key.rfind('/')?]))
}

/// Which of the paths are only folders that titles lie in, such as a library.
fn around_titles(told: &[Told]) -> Vec<bool> {
    let titles = told.iter().filter(|one| one.sure);
    let titles = titles.filter_map(|one| title_of(&one.path));
    let folders: BTreeSet<_> = titles.map(|(folder, _)| key(folder)).collect();
    let folders: HashSet<_> = folders.iter().flat_map(|one| up(one)).collect();
    let is_root = |one: &Told| one.stands.iter().all(|at| at.names.is_root);
    let has_more = told.iter().any(|one| one.sure && !is_root(one));
    let is_around = |one: &Told| {
        !is_file(&one.path)
            && ((has_more && is_root(one))
                || folders.contains(key(&one.path).as_str()))
    };
    told.iter().map(is_around).collect()
}

/// Whose the numbers in a part of a message are.
#[derive(Debug, Default)]
struct Claim<'a> {
    /// Names under which paths stand right here that have a place in a
    /// library.
    here: BTreeSet<usize>,
    /// The path of a title stands right here.
    has_path: bool,
    whose: Whose<'a>,
    numbers: Numbers,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Whose<'a> {
    /// It has no title, so they are of one around it.
    #[default]
    Nobody,
    /// They are of what was deleted for something else.
    Gone,
    One(&'a str),
    Several,
}

impl<'a> Whose<'a> {
    fn of(title: Option<&'a str>) -> Self {
        title.map_or(Self::Gone, Self::One)
    }

    fn add(&mut self, more: Self) {
        *self = match (*self, more) {
            (Self::Nobody | Self::Gone, more) => more,
            (known, Self::Nobody | Self::Gone) => known,
            (known, more) if known == more => known,
            _ => Self::Several,
        };
    }
}

/// The databases that have a number for each title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Base {
    Tmdb,
    Tvdb,
    Imdb,
}

type Numbers = BTreeSet<(Base, String)>;

/// Adds the numbers of databases that have none there yet.
fn add(numbers: &mut Numbers, more: &Numbers) {
    let known: BTreeSet<_> = numbers.iter().map(|(base, _)| *base).collect();
    let more = more.iter().filter(|(base, _)| !known.contains(base));
    numbers.extend(more.cloned());
}

/// The numbers that are clear. Of two different ones for the same thing,
/// nobody knows which is right.
fn ids(numbers: &Numbers) -> TitleIds {
    let only = |base: Base| {
        let mut all = numbers.iter().filter(|(one, _)| *one == base);
        let first = all.next().map(|(_, number)| number);
        first.filter(|_| all.next().is_none())
    };
    TitleIds {
        tmdb: only(Base::Tmdb).and_then(|number| number.parse().ok()),
        tvdb: only(Base::Tvdb).and_then(|number| number.parse().ok()),
        imdb: only(Base::Imdb).cloned(),
    }
}

/// Whose number something is, by its name.
fn base(name: &[String]) -> Option<Base> {
    const TITLE: &[&str] = &["film", "movie", "series", "show", "title", "tv"];
    let name = match name {
        [rest @ .., last] if is(last, &["id"]) => rest,
        name => name,
    };
    let about = |word: &&String| is(word, TITLE);
    let start = name.iter().take_while(about).count();
    let end = name.len() - name.iter().rev().take_while(about).count();
    // The whole name comes first, since `tvDbId` begins with `tv` as well.
    let ways = [name, &name[start..], &name[..end]];
    ways.into_iter().find_map(|way| match &*way.concat() {
        "tmdb" | "moviedb" | "themoviedb" => Some(Base::Tmdb),
        "tvdb" | "thetvdb" => Some(Base::Tvdb),
        "imdb" => Some(Base::Imdb),
        _ => None,
    })
}

/// Programs write 0 or nothing for a number that they do not know.
fn number(base: Base, text: &str) -> Option<(Base, String)> {
    let text = text.trim();
    let digits = match base {
        Base::Imdb => text.strip_prefix("tt")?,
        Base::Tmdb | Base::Tvdb => text,
    };
    let real = (1..=12).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && digits.bytes().any(|b| b != b'0');
    real.then(|| (base, text.to_owned()))
}

/// The words of a name in small letters. `movieFilePath`, `movie_file_path`
/// and `Movie-File-Path` have the same ones.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut before = ' ';
    let mut letters = name.chars().peekable();
    while let Some(letter) = letters.next() {
        let small_next = letters.peek().is_some_and(|next| next.is_lowercase());
        let new = !letter.is_alphanumeric()
            || (letter.is_uppercase()
                && (!before.is_uppercase() || small_next));
        if new && words.last().is_some_and(|word| !word.is_empty()) {
            words.push(String::new());
        }
        if letter.is_alphanumeric()
            && let Some(word) = words.last_mut()
        {
            word.extend(letter.to_lowercase());
        }
        before = letter;
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Whether a path is of something that was only downloaded, as far as the
/// folder of its title tells. A film can be called "A Complete Unknown".
pub(super) fn speaks_of_a_source(path: &str) -> bool {
    let is_one = |name: &str| {
        let words = words(name);
        !words.is_empty() && words.iter().all(|word| is(word, DOWNLOADS))
    };
    let (folder, title) = title_of(path).unwrap_or((path, ""));
    has(&words(folder), DOWNLOADS) || is_one(title)
}

fn is(word: &str, known: &[&str]) -> bool {
    known.contains(&word)
}

fn has(words: &[String], known: &[&str]) -> bool {
    words.iter().any(|word| is(word, known))
}

fn begins(word: &str, known: &[&str]) -> bool {
    known.iter().any(|one| word.starts_with(one))
}

/// What happened to something. If a part of a message says several things in
/// the same way, the last of these counts: what is new can have the name of
/// what was deleted for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// There is nothing to see yet.
    Begun,
    /// Something is over, whatever that is.
    Done,
    Deleted,
    /// Something is there now.
    Came,
}

impl Kind {
    fn of(words: &[String]) -> Option<Self> {
        let is_done = has(words, DONE);
        if has(words, BEGUN) && !is_done {
            return Some(Self::Begun);
        }
        let is_whole = words.iter().all(|word| {
            is(word, WHOLE)
                || is(word, LOST)
                || begins(word, REMOVED)
                || begins(word, REPLACED)
                || word.bytes().all(|byte| byte.is_ascii_digit())
        });
        // `recorded_show_deleted` says at the end what happened.
        let last = words.iter().rev().find_map(|word| {
            if is(word, BROUGHT) {
                return Some(Self::Came);
            }
            (is_whole && begins(word, REMOVED)).then_some(Self::Deleted)
        });
        last.or(is_done.then_some(Self::Done))
    }
}

/// Whether words say that something better takes the place of what was deleted,
/// or that it is only missing.
fn returns(words: &[String]) -> bool {
    let not_found = |two: &[String]| two[0] == "not" && two[1] == "found";
    has(words, LOST)
        || words.iter().any(|word| begins(word, REPLACED))
        || words.windows(2).any(not_found)
}

/// How a part of a message says what happened. The first of them counts most,
/// however far away it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Event,
    /// The event of something in it that has no path.
    Hint,
    State,
    /// It is a yes or no.
    Flag,
    Text,
}

impl By {
    const ALL: [Self; 5] =
        [Self::Event, Self::Hint, Self::State, Self::Flag, Self::Text];
}

/// What words say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Said {
    kind: Option<Kind>,
    is_test: bool,
    returns: bool,
}

impl Said {
    fn by(words: &[String]) -> Self {
        Self {
            kind: Kind::of(words),
            is_test: has(words, &["test"]),
            returns: returns(words),
        }
    }
}

/// What the names around something say about it.
#[derive(Debug, Clone, Copy)]
struct Names {
    /// There is none.
    is_none: bool,
    /// It was there before, or something came from there.
    was: bool,
    /// What became of it, as in `deletedFiles`.
    says: Option<Kind>,
    /// It is not gone for good, as in `replacedFile`.
    returns: bool,
    /// Titles lie in it.
    is_root: bool,
    /// Whether it is a path, if that is clear.
    is_path: Option<bool>,
    /// How a text there says what happened. One that describes the title or
    /// names a place does not.
    by: Option<By>,
    /// Its numbers are not those of the title.
    other: bool,
    /// They are only if the path of the title stands beside them.
    apart: bool,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            is_none: true,
            was: false,
            says: None,
            returns: false,
            is_root: false,
            is_path: Some(true),
            by: Some(By::Event),
            other: false,
            apart: false,
        }
    }
}

impl Names {
    /// The same for what has this name in there.
    fn with(self, name: &[String]) -> Self {
        let around = if self.is_none {
            Self {
                is_path: None,
                by: Some(By::Text),
                ..self
            }
        } else {
            self
        };
        let says = Kind::of(name).filter(|kind| *kind >= Kind::Deleted);
        let returns = returns(name);
        let is_gone = returns || name.iter().any(|word| begins(word, REMOVED));
        let is_path = if has(name, ADDRESS) {
            Some(false)
        } else if has(name, PLACE) {
            Some(true)
        } else {
            around.is_path
        };
        // `{"library": {"path": "/films"}}` is a library as well.
        let is_place = name.iter().all(|word| is(word, PLACE));
        // The name of an event says what it is: `{"event": {"name": "test"}}`.
        let is_name = matches!(name, [one] if is(one, &["name", "value"]));
        let by = match around.by {
            _ if has(name, EVENT) => Some(By::Event),
            _ if has(name, STATE) => Some(By::State),
            _ if has(name, WHY) => Some(By::Text),
            Some(By::Event | By::State) if is_name => around.by,
            Some(_) if !has(name, ABOUT) && !has(name, PLACE) => Some(By::Text),
            _ => None,
        };
        // An episode can say which series it belongs to.
        let whole = has(name, &["series", "show"]);
        Self {
            is_none: false,
            was: around.was
                || has(name, WAS)
                || (is_gone && says != Some(Kind::Deleted)),
            says: says.or(around.says),
            returns: around.returns || returns,
            is_root: has(name, ROOT) || (around.is_root && is_place),
            is_path,
            by,
            other: has(name, OTHER) || (around.other && !whole),
            apart: has(name, APART) || (around.apart && !whole),
        }
    }

    /// Whether something else can have taken its place.
    fn is_gone(&self) -> bool {
        self.was || self.says == Some(Kind::Deleted)
    }
}

/// Where something stands in a message.
#[derive(Debug, Clone, Copy, Default)]
struct At {
    part: usize,
    /// Which name it has there. All of a list have the same one.
    field: usize,
    depth: usize,
    names: Names,
}

/// All of a message, or an object in it.
#[derive(Debug, Default)]
struct Part {
    /// The part that it stands in.
    within: Option<usize>,
    names: Names,
    /// What it says that happened, in every way.
    says: [Option<Kind>; By::ALL.len()],
    has_path: bool,
    /// One of its paths is of what was there before.
    has_gone: bool,
    /// Numbers that stand right here.
    own: Numbers,
    /// Those that count only if the path of a title stands here as well.
    apart: Numbers,
}

/// A part of a message, and all that it stands in.
fn outwards(parts: &[Part], at: usize) -> impl Iterator<Item = usize> {
    successors(Some(at), |at| parts[*at].within)
}

#[derive(Debug)]
struct Read {
    path: String,
    /// Whether it is one, if that is clear.
    is_path: Option<bool>,
    stands: Vec<At>,
}

#[derive(Debug)]
struct Reader {
    parts: Vec<Part>,
    read: Vec<Read>,
    /// Where each path is in the list of all, by its key.
    known: HashMap<String, usize>,
    /// So many names were read.
    fields: usize,
    /// Texts that say what happened, unless they are the title.
    heard: Vec<(usize, By, Vec<String>)>,
    is_test: bool,
    returns: bool,
    left: usize,
}

impl Reader {
    fn new() -> Self {
        Self {
            parts: vec![Part::default()],
            read: Vec::new(),
            known: HashMap::new(),
            fields: 0,
            heard: Vec::new(),
            is_test: false,
            returns: false,
            left: 0,
        }
    }

    /// Takes in what has this name, with everything in it.
    fn value(&mut self, value: &Value, name: &[String], at: At) {
        let deeper = At {
            depth: at.depth + 1,
            ..at
        };
        match value {
            Value::Null | Value::Bool(false) => {}
            Value::Bool(true) => self.flag(name, at),
            Value::Number(number) => {
                self.number(name, &number.to_string(), at);
            }
            Value::String(text) => self.text(text, name, at),
            Value::Array(_) | Value::Object(_) if at.depth >= DEEPEST => {
                self.left += 1;
            }
            Value::Array(all) => {
                for one in all {
                    self.value(one, name, deeper);
                }
            }
            Value::Object(_) if self.parts.len() >= PARTS => self.left += 1,
            Value::Object(all) => {
                let part = self.parts.len();
                self.parts.push(Part {
                    within: Some(at.part),
                    names: at.names,
                    ..Part::default()
                });
                for (name, one) in all {
                    let name = words(name);
                    let at = self.named(&name, At { part, ..deeper });
                    self.value(one, &name, at);
                }
            }
        }
    }

    /// Where something stands that has this name in a part.
    fn named(&mut self, name: &[String], part: At) -> At {
        self.fields += 1;
        At {
            field: self.fields,
            names: part.names.with(name),
            ..part
        }
    }

    fn text(&mut self, text: &str, name: &[String], at: At) {
        let text = text.trim();
        // Some programs put one message into another.
        if text.starts_with(['{', '['])
            && at.depth < DEEPEST
            && let Ok(value) = serde_json::from_str(text)
        {
            let depth = at.depth + 1;
            return self.value(&value, name, At { depth, ..at });
        }
        let parts = text.split(['\n', '|']).filter(|p| !p.trim().is_empty());
        let paths: Option<Vec<_>> = parts.map(whole_path).collect();
        // A folder can have such a line in its name.
        let paths = paths.or_else(|| Some(vec![whole_path(text)?]));
        if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
            for path in paths {
                self.path(path, at);
            }
            return;
        }
        // Such as `tmdb://949`.
        if let Some((name, number)) = text.split_once("://") {
            self.number(&words(name), number, at);
        }
        self.number(name, text, at);
        if is(&text.to_ascii_lowercase(), &["true", "yes", "1"]) {
            return self.flag(name, at);
        }
        let Some((by, text)) = at.names.by.zip(short(text)) else {
            return;
        };
        if at.names.is_none || by == By::Text {
            return self.hear(at.part, by, text);
        }
        let mut said = Said::by(&text);
        // The state of a torrent says nothing more about the title.
        let is_source = has(name, WAS);
        said.kind = said.kind.filter(|k| !is_source || *k <= Kind::Done);
        self.say(at.part, by, said);
    }

    /// Takes in that something with this name is so.
    fn flag(&mut self, name: &[String], at: At) {
        let mut said = Said::by(name);
        said.kind = match said.kind {
            Some(Kind::Begun) => None,
            // What was recorded can be deleted by now.
            Some(Kind::Came) => Some(Kind::Done),
            kind => kind,
        };
        self.say(at.part, By::Flag, said);
    }

    fn say(&mut self, part: usize, by: By, said: Said) {
        self.is_test |= said.is_test;
        self.returns |= said.returns;
        let known = &mut self.parts[part].says[by as usize];
        *known = (*known).max(said.kind);
    }

    /// Takes in a text that says what happened or is the title. Which of them
    /// it is becomes clear at the end.
    fn hear(&mut self, part: usize, by: By, text: Vec<String>) {
        let said = Said::by(&text);
        if said.kind.is_some() || said.is_test || said.returns {
            self.heard.push((part, by, text));
        }
    }

    /// Takes in what was heard, now that all paths are there. A text that a
    /// folder is named after is the title, such as `Begin Again (2013)`.
    fn listen(&mut self) {
        let heard = std::mem::take(&mut self.heard);
        if heard.is_empty() {
            return;
        }
        let names = self.read.iter().flat_map(|one| parts(&one.path));
        let names: BTreeSet<Vec<String>> = names.map(words).collect();
        for (part, by, text) in heard {
            // What begins with it comes right after it.
            let next = names.range(text.clone()..).next();
            let is_title = next.is_some_and(|name| {
                *name == text || (text.len() > 1 && name.starts_with(&text))
            });
            if is_title {
                continue;
            }
            let mut said = Said::by(&text);
            if by == By::Text {
                // Whether something has only begun counts where somebody says
                // what the event is, and so does a test.
                said.is_test = false;
                said.kind = said.kind.filter(|kind| *kind != Kind::Begun);
            }
            self.say(part, by, said);
        }
    }

    fn number(&mut self, name: &[String], text: &str, at: At) {
        if let Some(base) = base(name).filter(|_| !at.names.other) {
            let part = &mut self.parts[at.part];
            let numbers = if at.names.apart {
                &mut part.apart
            } else {
                &mut part.own
            };
            numbers.extend(number(base, text));
        }
    }

    fn path(&mut self, path: String, at: At) {
        self.returns |= at.names.returns;
        let key = key(&path);
        let place = match self.known.get(&key) {
            Some(place) => *place,
            None if self.read.len() >= MOST => {
                self.left += 1;
                return;
            }
            None => {
                let is_video = is_media_file_path(Path::new(&path));
                self.known.insert(key, self.read.len());
                self.read.push(Read {
                    path,
                    is_path: is_video.then_some(true),
                    stands: Vec::new(),
                });
                self.read.len() - 1
            }
        };
        let read = &mut self.read[place];
        read.is_path = read.is_path.max(at.names.is_path);
        read.stands.push(at);
    }

    /// Reads a form, or the part of an address that looks like one.
    fn form(&mut self, text: &str) {
        self.fields(form_urlencoded::parse(text.as_bytes()));
    }

    /// Reads what somebody has filled in, each with its name.
    fn fields<Name: AsRef<str>, Text: AsRef<str>>(
        &mut self,
        all: impl IntoIterator<Item = (Name, Text)>,
    ) {
        for (name, value) in all {
            let name = words(name.as_ref());
            let at = self.named(&name, At::default());
            self.text(value.as_ref(), &name, at);
        }
    }

    /// Reads lines that are paths. The others may say what happened.
    fn lines(&mut self, text: &str) {
        for line in text.lines() {
            if let Some(path) = whole_path(line) {
                self.path(path, At::default());
            } else if let Some(text) = short(line) {
                self.hear(0, By::Event, text);
            }
        }
    }

    /// Puts it together, now that everything is read.
    fn end(mut self) -> Message {
        self.listen();
        // Where no name says what is a path, all of them may be.
        let unnamed = self.read.iter().all(|one| one.is_path != Some(true));
        let told = self.read.into_iter().map(|one| Told {
            path: one.path,
            is: What::Meant,
            sure: one.is_path.unwrap_or(unnamed),
            stands: one.stands,
        });
        let mut message = Message {
            told: told.collect(),
            is_test: self.is_test,
            left: self.left,
            parts: self.parts,
            ..Message::default()
        };
        message.hand_on();
        message.judge(self.returns);
        message
    }
}

/// The words of a text that is short enough to say what happened.
fn short(text: &str) -> Option<Vec<String>> {
    let text = text.trim();
    let words = (text.len() <= LETTERS).then(|| words(text));
    words.filter(|words| words.len() <= WORDS)
}

/// The fields of a form with several parts, as `curl -F` sends them.
fn in_parts(text: &str) -> Option<Vec<(&str, &str)>> {
    let between = text.lines().next()?.trim_end();
    if between.len() < 3 || !between.starts_with("--") {
        return None;
    }
    let fields = text.split(between).filter_map(|part| {
        let (head, value) = part
            .split_once("\r\n\r\n")
            .or_else(|| part.split_once("\n\n"))?;
        let mut about = head.split([';', '\r', '\n']).map(str::trim);
        let name = about.find_map(|one| one.strip_prefix("name="))?;
        Some((name.trim_matches('"'), value.trim()))
    });
    let fields: Vec<_> = fields.collect();
    (!fields.is_empty()).then_some(fields)
}

/// The path that a text is, if it is one and nothing else: `/films/Heat`,
/// `D:\Films\Heat`, `\\nas\films\Heat` or `file:///films/Heat`.
fn whole_path(text: &str) -> Option<String> {
    let text = text.trim();
    let begins = text.get(..5).unwrap_or_default();
    let path = if begins.eq_ignore_ascii_case("file:") {
        of_address(text)?
    } else {
        text.to_owned()
    };
    let unix = path.starts_with('/');
    let drive = matches!(
        path.as_bytes(),
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic()
    );
    if !(unix || drive || path.starts_with(r"\\"))
        || path.len() > LONGEST
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let parts: Vec<_> =
        path.split(|c| c == '/' || (!unix && c == '\\')).collect();
    // Nobody gets out of a folder this way.
    let honest = !parts.iter().any(|part| matches!(*part, "." | ".."));
    let names = parts.iter().filter(|part| !part.is_empty()).count();
    let ending = parts.last()?.rsplit_once('.').map(|(_, ending)| ending);
    let ending = ending.unwrap_or_default().to_ascii_lowercase();
    let fits = honest && names > usize::from(drive);
    (fits && !NO_TITLE.contains(&&*ending)).then_some(path)
}

/// The path in an address such as `file:///films/Heat%20(1995)`.
fn of_address(address: &str) -> Option<String> {
    let address = Url::parse(address).ok()?;
    let host = address.host_str().unwrap_or_default();
    // Another machine makes no path, but it is a part of the way there.
    let path = Url::parse(&format!("file://{}", address.path())).ok()?;
    let path = path.to_file_path().ok()?;
    let path = path.to_str()?;
    if !host.is_empty() {
        return Some(format!(r"\\{host}{}", path.replace('/', r"\")));
    }
    let after = path.strip_prefix('/').unwrap_or(path);
    let drive = after.as_bytes().get(1) == Some(&b':');
    Some(if drive { after } else { path }.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HEAT: &str = "/movies/Heat (1995)/heat.mkv";

    fn message(told: &Value) -> Message {
        Message::read(None, told.to_string().as_bytes()).unwrap()
    }

    /// The numbers of each path, as if all of them were in a library here.
    fn numbers(message: &Message) -> Vec<TitleIds> {
        let title = |one: &Told| {
            let counts = matches!(one.is, What::Meant | What::Gone);
            let (_, name) =
                title_of(&one.path).filter(|_| counts && one.sure)?;
            Some(Titled {
                name: name.to_owned(),
                is_here: true,
            })
        };
        let titles: Vec<_> = message.told.iter().map(title).collect();
        message.numbers(&titles)
    }

    /// The paths in a message with their numbers at TMDB. There is a `?`
    /// before one that is none for sure, a `-` before one where something was,
    /// and a `/` after a folder that the others lie in.
    fn paths(message: &Message) -> Vec<(String, Option<i64>)> {
        let all = message.told.iter().zip(numbers(message));
        let paths = all.map(|(one, ids)| {
            let path = &one.path;
            let path = match one.is {
                What::Meant if one.sure => path.clone(),
                What::Meant => format!("?{path}"),
                What::Gone | What::Was => format!("-{path}"),
                What::Around => format!("{path}/"),
            };
            (path, ids.tmdb)
        });
        paths.collect()
    }

    fn named(all: &[(&str, Option<i64>)]) -> Vec<(String, Option<i64>)> {
        let all = all.iter().map(|(path, id)| ((*path).to_owned(), *id));
        all.collect()
    }

    /// Whether what it names was deleted for good, whether it is a test, and
    /// whether something has only begun.
    fn says(message: &Message) -> (bool, bool, bool) {
        (message.is_for_good, message.is_test, message.has_begun)
    }

    /// What a common kind of program sends when it has downloaded a film.
    fn download() -> Value {
        json!({
            "movie": {
                "id": 24, "title": "Heat", "year": 1995,
                "releaseDate": "1999-07-27",
                "folderPath": "/movies/Heat (1995)",
                "tmdbId": 949, "imdbId": "tt0113277",
                "genres": ["Crime"], "tags": [],
                "images": [{"coverType": "poster", "url": "/a.jpg"}],
                "collection": {"tmdbId": 77},
            },
            "remoteMovie": {"tmdbId": 950, "title": "Heat", "year": 1995},
            "movieFile": {
                "id": 7, "relativePath": "Heat.mkv",
                "path": "/movies/Heat (1995)/Heat.mkv",
                "quality": "Bluray-1080p", "size": 12_884_901_888_i64,
                "sourcePath": "/downloads/Heat.1995/heat.mkv",
            },
            "isUpgrade": true,
            "deletedFiles": [{
                "id": 3, "relativePath": "DVD.mkv",
                "path": "/movies/Heat (1995)/DVD.mkv",
            }],
            "downloadClient": "Fetcher", "downloadId": "A1B2",
            "eventType": "Download", "instanceName": "Film finder",
            "applicationUrl": "/films",
        })
    }

    #[test]
    fn a_message_is_read_for_its_paths_and_the_numbers_beside_them() {
        let download = message(&download());
        let expected = [
            ("?/films", None),
            ("-/movies/Heat (1995)/DVD.mkv", None),
            ("/movies/Heat (1995)", Some(949)),
            ("/movies/Heat (1995)/Heat.mkv", None),
            ("-/downloads/Heat.1995/heat.mkv", None),
        ];
        let mut found = paths(&download);
        let mut expected = named(&expected);
        found.sort();
        expected.sort();
        assert_eq!(found, expected);
        let ids = numbers(&download).into_iter();
        let imdb: Vec<_> = ids.filter_map(|ids| ids.imdb).collect();
        assert_eq!(imdb, ["tt0113277"]);
        assert!(!download.is_deletion, "it was replaced");
    }

    #[test]
    fn a_message_may_have_any_shape() {
        let heat = &[("/films/Heat (1995)/heat.mkv", Some(949))][..];
        let path = "/films/Heat (1995)/heat.mkv";
        for told in [
            json!({"path": path, "tmdb": 949}),
            json!({"file": path, "ids": {"tmdb": "949"}}),
            json!([{"event": "added", "data": {
                "target": [path], "guids": ["tmdb://949", "plex://x"],
            }}]),
            json!({"payload": json!({"f": path, "TMDB_ID": 949}).to_string()}),
        ] {
            assert_eq!(paths(&message(&told)), named(heat), "{told}");
        }
        let form = "path=%2Ffilms%2FHeat+%281995%29%2Fheat.mkv";
        for (address, body) in [
            (None, format!("{form}&tmdb_id=949")),
            (Some(form), "tmdbId=949".to_owned()),
            (Some(form), "{\"tmdbId\": 949}".to_owned()),
            (Some("tmdb=949"), path.to_owned()),
            (Some("tmdb=949"), format!("[\"{path}\"]")),
        ] {
            let message = Message::read(address, body.as_bytes()).unwrap();
            assert_eq!(paths(&message), named(heat), "{address:?} {body}");
        }
        let lines = Message::read(None, b"deleted\n/a/b.mkv\r\n\n/a/c d/\n");
        let lines = lines.unwrap();
        assert_eq!(
            paths(&lines),
            named(&[("/a/b.mkv", None), ("/a/c d/", None)])
        );
        assert!(lines.is_deletion);
        // What became of a path can stand in the address as well.
        for body in ["{\"event\": \"deleted\"}", "{\"deleted\": true}"] {
            let message = Message::read(Some(form), body.as_bytes()).unwrap();
            assert!(message.is_for_good, "{body}");
        }
        // `curl -F` sends each field on its own. None of them is an event
        // because of its name.
        let field = |(name, text): (&str, &str)| {
            let head = "Content-Disposition: form-data; name=";
            format!("--x\r\n{head}\"{name}\"\r\n\r\n{text}\r\n")
        };
        let payload = json!({"f": path, "tmdb": 949}).to_string();
        for fields in [
            &[("path", path), ("tmdb", "949"), ("start", "20:15")][..],
            &[("path", path), ("tmdb", "949"), ("deleted", "false")],
            &[("payload", &*payload)],
        ] {
            let fields: String = fields.iter().copied().map(field).collect();
            let body = format!("{fields}--x--\r\n");
            let message = Message::read(None, body.as_bytes()).unwrap();
            assert_eq!(paths(&message), named(heat), "{body}");
            assert_eq!(says(&message), (false, false, false), "{body}");
        }
        // The title in a line of its own says nothing about what happened.
        for (title, begun) in [
            ("Begin Again (2013)", false),
            ("Begin Again", false),
            ("Recording has begun", true),
        ] {
            let path = "/films/Begin Again (2013)/b.mkv";
            let lines = format!("{title}\n{path}");
            let list = json!([title, path]).to_string();
            for body in [lines, list] {
                let message = Message::read(None, body.as_bytes()).unwrap();
                assert_eq!(message.has_begun, begun, "{body}");
            }
        }
        // These can be read, and they name nothing.
        let level = json!({"level": "ok"}).to_string();
        for nothing in [
            "",
            "Heat was added",
            "a=b",
            "[info] Heat was added",
            &*level,
        ] {
            let read = Message::read(None, nothing.as_bytes()).unwrap();
            assert!(read.told.is_empty(), "{nothing}");
            assert_eq!(says(&read), (false, false, false), "{nothing}");
        }
        for broken in [
            "{\"path\": \"/a",
            r#"{"event": "deleted", "path": "D:\Films\Heat"}"#,
            "[\n  {\"path\": /a}\n]",
            "[\"/a",
        ] {
            let read = Message::read(None, broken.as_bytes());
            assert!(read.is_none(), "{broken}");
        }
    }

    #[test]
    fn numbers_belong_to_the_title_that_they_stand_beside() {
        let several = message(&json!({"items": [
            {"path": "/films/Heat", "ids": {"tmdb": 949}},
            {"path": "/films/Ronin", "tmdb": 8195, "similar": [{"tmdb": 1}]},
            {"path": "/films/Alien"},
        ]}));
        let expected = [
            ("/films/Heat", Some(949)),
            ("/films/Ronin", Some(8195)),
            ("/films/Alien", None),
        ];
        assert_eq!(paths(&several), named(&expected));

        // These have the path elsewhere, or only where it came from.
        let heat = ("/films/Heat/heat.mkv".to_owned(), Some(949));
        for apart in [
            json!({
                "movie": {"id": 5, "tmdbId": 949, "collection": {"tmdbId": 77}},
                "file": {"path": "/films/Heat/heat.mkv"},
            }),
            json!({"from": "/downloads/x.mkv", "tmdb": 949, "to": {
                "path": "/films/Heat/heat.mkv",
            }}),
            json!({
                "from": {"path": "/downloads/x.mkv", "tmdb": 949},
                "to": {"path": "/films/Heat/heat.mkv"},
            }),
            json!([
                {"movie": {"tmdb": 949}, "file": {
                    "path": "/films/Heat/heat.mkv",
                }},
                {"movie": {"tmdb": 8195}, "file": {
                    "path": "/films/Ronin/ronin.mkv",
                }},
            ]),
        ] {
            assert!(paths(&message(&apart)).contains(&heat), "{apart}");
        }
        // Neither a page nor the library says that the title is elsewhere.
        for beside in [
            json!({"url": "/queue/17"}),
            json!({"library": "/films", "rootFolder": "/films/"}),
        ] {
            let mut told = beside;
            told["download"] =
                json!({"file": "/films/Dune/film.mkv", "tmdb": 841});
            let dune = ("/films/Dune/film.mkv".to_owned(), Some(841));
            assert!(paths(&message(&told)).contains(&dune), "{told}");
        }

        // Whatever a part is called, a number beside a path is of that one.
        let result = json!({"event": "finished", "result": {
            "file": "/films/Dune/film.mkv", "tmdb": 841,
        }});
        let dune = [("/films/Dune/film.mkv", Some(841))];
        assert_eq!(paths(&message(&result)), named(&dune));
        let both = json!({"downloads": [
            {"path": "/films/Dune/film.mkv", "tmdb": 841},
            {"path": "/films/Heat", "tmdb": 949},
        ]});
        let expected = [dune[0], ("/films/Heat", Some(949))];
        assert_eq!(paths(&message(&both)), named(&expected));

        // Nobody knows which one is meant, or they are of something else.
        for unclear in [
            json!({"path": "/a/b", "x": {"tmdb": 1}, "y": {"tmdb": 2}}),
            json!({"path": "/a/b", "episodes": [{"tmdbId": 3}]}),
            json!({"path": "/a/b", "remoteMovie": {"tmdbId": 3}}),
            json!({"path": "/a/b", "result": {"url": "/x", "tmdb": 3}}),
            json!({"path": "/a/b", "id": 3, "tmdb": 0, "imdb": "tt"}),
            json!({"path": "/a/b", "tmdb": -1, "imdbId": "0113277"}),
            json!({"paths": ["/a/b", "/a/c"], "tmdb": 1}),
        ] {
            let none = |ids: &TitleIds| ids.is_empty();
            let read = message(&unclear);
            assert!(numbers(&read).iter().all(none), "{unclear}");
        }
        let series = json!({"episode": {"tvdbId": 1, "series": {
            "path": "/tv/Dark", "tvdbId": 334_824,
        }}});
        assert_eq!(numbers(&message(&series))[0].tvdb, Some(334_824));
    }

    #[test]
    fn a_folder_that_titles_lie_in_has_no_number() {
        let heat = (HEAT.to_owned(), Some(949));
        for around in [
            json!({"library": "/movies"}),
            json!({"path": "/movies", "tmdbId": 949}),
            json!({"library": {"name": "4K", "path": "/data/4k"}}),
            json!({"rootFolderPath": "/data"}),
            json!({"log": "/config/logs/17.log", "logs": "/config/logs"}),
        ] {
            let mut told = around;
            told["movie"] = json!({"tmdb": 949, "file": HEAT});
            assert!(paths(&message(&told)).contains(&heat), "{told}");
            told["movie"] = json!({"tmdb": 949});
            told["file"] = json!(HEAT);
            let found = paths(&message(&told));
            assert!(found.contains(&heat), "{told}");
            assert_eq!(found.iter().filter(|(_, id)| id.is_some()).count(), 1);
        }
        // What comes with a film lies in its folder as well.
        let folder = "/movies/Heat (1995)";
        for beside in ["heat.en.srt", "Subs/en.srt", "Extras/making.mkv"] {
            let told = json!({
                "movie": {"path": folder, "tmdb": 949},
                "more": [{"path": format!("{folder}/{beside}")}],
            });
            let film = (folder.to_owned(), Some(949));
            assert!(paths(&message(&told)).contains(&film), "{beside}");
        }
        // If it names nothing else, it is about the library.
        for told in [json!({"library": "/movies/4k"}), json!("/movies/4k")] {
            let told = message(&told);
            assert_eq!(paths(&told), named(&[("/movies/4k", None)]));
        }
    }

    #[test]
    fn a_number_is_known_by_its_name_however_it_is_written() {
        let of = |name: &str| base(&words(name));
        for name in [
            "tmdb",
            "tmdbId",
            "TMDB_ID",
            "TMDBId",
            "movie_tmdb_id",
            "tmdbMovieId",
            "themoviedb",
            "TheMovieDbId",
            "movieDbId",
        ] {
            assert_eq!(of(name), Some(Base::Tmdb), "{name}");
        }
        for name in ["tvdb", "tvDbId", "series-tvdb-id", "thetvdb_id"] {
            assert_eq!(of(name), Some(Base::Tvdb), "{name}");
        }
        for name in ["imdb", "IMDbID", "imdb_id"] {
            assert_eq!(of(name), Some(Base::Imdb), "{name}");
        }
        for name in ["id", "movieId", "tvMazeId", "tmdbCollectionId", ""] {
            assert_eq!(of(name), None, "{name}");
        }
    }

    #[test]
    fn only_what_is_gone_for_good_counts_as_deleted() {
        let with = |more: &Value| {
            let mut told = json!({"path": "/films/Heat/heat.mkv"});
            for (name, value) in more.as_object().unwrap() {
                told[name] = value.clone();
            }
            message(&told)
        };
        for deleted in [
            json!({"eventType": "MovieFileDelete", "deleteReason": "manual"}),
            json!({"event": "file.removed"}),
            json!({"event": {"name": "movie_deleted"}}),
            json!({"message": "Removed a film", "upgrade": false}),
            json!({"reason": "deleted by user"}),
            json!({"deleted": true}),
            json!({"path": "/films", "deleted": ["/films/Heat/heat.mkv"]}),
            json!({"event": "removed from the library", "status": "done"}),
            json!({"event": "delete_completed"}),
            json!({"event": "recorded_show_deleted"}),
            json!({"removedFromLibrary": true}),
            json!({"recorded": true, "deleted": true}),
            // The event counts more than a state, wherever it stands.
            json!({"event": {"type": "deleted"}, "state": "ready"}),
            json!({"event": {"type": "deleted"}, "state": "recorded"}),
            json!({"event": {"type": "deleted", "link": "/activity/17"}}),
            json!({"notice": {"event": "deleted"}, "state": "ready"}),
        ] {
            let read = with(&deleted);
            assert_eq!(says(&read), (true, false, false), "{deleted}");
        }
        for replaced in [
            json!({"event": "MovieFileDelete", "deleteReason": "upgrade"}),
            json!({"event": "MovieFileDeleteForUpgrade"}),
            json!({"event": "delete", "reason": "manualOverride"}),
            json!({"event": "delete", "isUpgrade": "True"}),
            json!({"event": "delete", "replaced": ["/films/Heat/old.mkv"]}),
            json!({"deleted": ["/films/Heat/old.mkv"]}),
            json!({"event": "add", "deletedSource": "/downloads/heat.mkv"}),
            json!({"event": "add", "delete_source": true, "remove_old": "1"}),
            json!({"event": "Download", "deletedFiles": false}),
            json!({"event": "import", "title": "Deleted", "tags": ["remove"]}),
            json!({"relativePath": "Deleted scenes.mkv"}),
            // What came is there, whatever was deleted for it.
            json!({"event": "finished", "message": "Removed 3 commercials"}),
            json!({"event": "Imported, source deleted"}),
            json!({"event": "imported", "torrent": {"status": "removed"}}),
            json!({"state": "ok", "torrent": {"removed": true}}),
            json!({"torrentStatus": "removed"}),
            json!({"status": "added", "deleted": true}),
            // These are about something in the file, or beside it.
            json!({"film": "Heat", "commercialsRemoved": true}),
            json!({"event": "subtitle_deleted"}),
            json!({"message": "Removed the commercials"}),
            json!({"event": "finished", "commercials": {"removed": true}}),
            json!({"event": "finished", "cleanup": {"deleted": true}}),
            json!({"options": {"deleteFiles": true}}),
            json!({"queue": {"status": "removed"}}),
            // This may come back.
            json!({"event": "FileDelete", "reason": "missingFromDisk"}),
            json!({"event": "deleted", "message": "File not found"}),
            json!({"deleted": true, "lost": true}),
        ] {
            let read = with(&replaced);
            assert_eq!(says(&read), (false, false, false), "{replaced}");
        }
        // What it was deleted for changes nothing about that.
        for (told, is_deletion) in [
            (json!({"event": "FileDelete", "reason": "upgrade"}), true),
            (json!({"event": "FileDelete", "reason": "missing"}), true),
            (json!({"event": "imported", "message": "x deleted"}), false),
            (json!({"event": "deleted", "library": "/films"}), true),
            (json!({"event": {"type": "delete"}, "state": "done"}), true),
            (json!({"event": "Download", "isUpgrade": true}), false),
            (json!({"deletedFiles": ["/films/Heat/old.mkv"]}), false),
        ] {
            assert_eq!(with(&told).is_deletion, is_deletion, "{told}");
        }
        for test in [
            json!({"eventType": "Test"}),
            json!({"notification_type": "TEST_NOTIFICATION"}),
            json!({"test": true}),
        ] {
            assert_eq!(says(&with(&test)), (false, true, false), "{test}");
        }
        for begun in [
            json!({"eventType": "Grab"}),
            json!({"event": "download_started"}),
            json!({"event": "Grab", "downloadPath": "/downloads/heat"}),
        ] {
            assert_eq!(says(&with(&begun)), (false, false, true), "{begun}");
        }
        let no_path = json!({"eventType": "Grab", "title": "Heat"});
        assert_eq!(says(&message(&no_path)), (false, false, true));
        let done = json!({"event": "start", "status": "finished"});
        assert_eq!(says(&with(&done)), (false, false, false));
    }

    #[test]
    fn an_event_is_about_the_paths_that_it_stands_beside() {
        let (old, new) = ("/films/Heat/old.mkv", "/films/Heat/new.mkv");
        let both = [("-/films/Heat/old.mkv", None), (new, Some(949))];
        for told in [
            json!({"changes": [
                {"action": "deleted", "path": old},
                {"action": "added", "path": new, "tmdb": 949},
            ]}),
            json!({"library": {"path": "/films"}, "items": [
                {"path": old, "deleted": true},
                {"path": new, "deleted": false, "tmdb": 949},
            ]}),
            json!([
                {"file": {"path": old}, "event": {"name": "file.removed"}},
                {"file": {"path": new, "tmdb": 949}, "event": "file.new"},
            ]),
            // The flag is about the one that was there before.
            json!({"original": old, "tmdb": 949, "removed": true, "z": new}),
            json!({"old": {"path": old}, "tmdb": 949, "deleted": "1", "z": new}),
        ] {
            let read = message(&told);
            assert!(!read.is_deletion, "{told}");
            let mut found = paths(&read);
            found.retain(|(path, _)| path != "/films/");
            assert_eq!(found, named(&both), "{told}");
        }
        // Both are gone, whatever is said about one of them.
        let all = message(&json!({"event": "deleted", "files": [
            {"path": old, "state": "downloaded"}, {"path": new},
        ]}));
        assert!(all.is_for_good);
        assert_eq!(paths(&all), named(&[(old, None), (new, None)]));

        // What lies in a folder that was deleted is gone with it, and what
        // was there before is not what the message is about.
        let folder = "/movies/Heat (1995)";
        for gone in [
            json!({
                "movie": {
                    "title": "Heat", "status": "deleted", "folder": folder,
                },
                "file": {"path": HEAT},
            }),
            json!({
                "file": {"path": HEAT, "status": "deleted"},
                "recycleBin": "/recycle/heat.mkv",
            }),
            json!({"path": folder, "deletedFiles": [HEAT]}),
            json!({"event": "deleted", "path": HEAT, "library": "/movies"}),
        ] {
            let read = message(&gone);
            assert!(read.is_for_good, "{gone}");
            for one in &read.told {
                let is_meant = [folder, HEAT].contains(&&*one.path);
                assert_eq!(one.is == What::Meant, is_meant, "{gone}");
            }
        }
        // Something new can come into the same folder.
        let new = json!({
            "event": "imported", "folder": folder, "deletedFiles": [HEAT],
        });
        assert!(!message(&new).is_deletion);
    }

    #[test]
    fn a_file_that_is_written_anew_is_no_deletion() {
        let one = |action: &str| json!({"action": action, "path": HEAT});
        for told in [
            json!([one("deleted"), one("added")]),
            json!([one("added"), one("deleted")]),
            json!({"deleted": [HEAT], "added": [HEAT]}),
            json!({"event": "imported", "file": HEAT, "old": {
                "path": HEAT, "status": "deleted",
            }}),
            json!({"event": "imported", "file": HEAT, "deletedFiles": [HEAT]}),
        ] {
            let told = json!({"tmdb": 949, "all": told});
            let read = message(&told);
            assert!(!read.is_deletion, "{told}");
            assert_eq!(paths(&read), named(&[(HEAT, Some(949))]), "{told}");
        }
    }

    #[test]
    fn a_download_is_known_by_the_folder_that_its_title_is_in() {
        for path in [
            "/downloads/Heat (1995)/heat.mkv",
            "/downloads/heat.mkv",
            "/data/torrents/films/Heat",
            "/data/downloads",
            "/data/usenet/complete/",
            "/downloads",
            r"D:\Downloads\Heat\heat.mkv",
        ] {
            assert!(speaks_of_a_source(path), "{path}");
        }
        for path in [
            "/movies/A Complete Unknown (2024)/a.mkv",
            "/movies/The Download (2020)",
            "/movies",
            HEAT,
        ] {
            assert!(!speaks_of_a_source(path), "{path}");
        }
    }

    #[test]
    fn a_path_is_known_on_every_kind_of_machine() {
        for (text, path) in [
            (" /films/Heat (1995)/ ", "/films/Heat (1995)/"),
            (r"D:\Films\Heat", r"D:\Films\Heat"),
            ("d:/Films/Heat", "d:/Films/Heat"),
            (r"\\nas\films\Heat", r"\\nas\films\Heat"),
            ("//nas/films/Heat", "//nas/films/Heat"),
            (
                "file:///films/Heat%20(1995)/a+b.mkv",
                "/films/Heat (1995)/a+b.mkv",
            ),
            ("FILE://localhost/films/Heat", "/films/Heat"),
            ("file:///D:/Films/Heat%201", "D:/Films/Heat 1"),
            ("file://nas/films/Heat%201", r"\\nas\films\Heat 1"),
        ] {
            assert_eq!(whole_path(text).as_deref(), Some(path), "{text}");
        }
        for text in [
            "",
            "/",
            r"D:\",
            "Heat (1995)/heat.mkv",
            "https://example.org/films/heat.mkv",
            "/films/../etc/passwd",
            r"D:\Films\..\x",
            "/films/Heat/poster.jpg",
            "/downloads/heat.torrent",
            "/films/a\u{0}b",
        ] {
            assert_eq!(whole_path(text), None, "{text}");
        }
        // However it is written, it is one path.
        for (one, other) in [
            ("/films/Heat", "/films/Heat/"),
            (r"D:\Films\Heat", "d:/films/heat"),
            (r"\\nas\films\Heat", r"\\NAS\Films\Heat\"),
        ] {
            assert_eq!(message(&json!([one, other])).told.len(), 1, "{one}");
        }
        let two = json!(["/films/Heat", "/films/heat", "//films/Heat"]);
        assert_eq!(message(&two).told.len(), 3);
    }

    #[test]
    fn a_message_costs_only_so_much() {
        let paths = (0..MOST + 5).map(|number| format!("/films/{number}.mkv"));
        let many = message(&json!({"files": paths.collect::<Vec<_>>()}));
        assert_eq!((many.told.len(), many.left), (MOST, 5));
        let parts = vec![json!({"tmdb": 949}); PARTS];
        assert_eq!(message(&json!(parts)).left, 1);
        let mut deep = json!({"path": "/films/Heat"});
        for _ in 0..DEEPEST {
            deep = json!([deep]);
        }
        assert_eq!((message(&deep).told.len(), message(&deep).left), (0, 1));
    }
}
