//! What another program tells, whatever its messages look like.
//!
//! Nobody has to know the program for that. A message is read for the paths
//! that it has, wherever they stand, and for the numbers of the title beside
//! them. What really happened is on the disk, so only a few words matter:
//! those that say that something was deleted, and those that say that nothing
//! has happened yet.

use super::folders::{below, parts};
use ferrex_core::{
    database::repositories::match_hints::TitleIds,
    domain::scan::actors::is_media_file_path,
};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};
use url::{Url, form_urlencoded};

/// So many paths are read. All episodes of a long series can be in a single
/// message.
const MOST: usize = 2_000;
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
    "old",
    "origin",
    "original",
    "prev",
    "previous",
    "source",
    "src",
    "temp",
    "tmp",
    "torrent",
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
/// A place in a browser. It can look like a path.
const ADDRESS: &[&str] = &[
    "api", "cover", "endpoint", "href", "icon", "image", "images", "link",
    "links", "poster", "slug", "uri", "url", "urls",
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
const EVENT: &[&str] = &[
    "action",
    "cause",
    "change",
    "event",
    "kind",
    "operation",
    "reason",
    "state",
    "status",
    "trigger",
    "type",
];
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
/// What else says that something is there now.
const BROUGHT: &[&str] = &[
    "add", "added", "copied", "created", "download", "import", "moved", "new",
    "ready", "recorded", "renamed", "saved",
];
/// What the name of a yes or no can speak of, if it is about a whole file.
const WHOLE: &[&str] = &[
    "been", "by", "disk", "episode", "episodes", "file", "files", "film",
    "films", "folder", "from", "has", "is", "item", "library", "media",
    "movie", "movies", "series", "show", "the", "title", "user", "was",
];
/// How words begin that say that something was deleted.
const REMOVED: &[&str] = &["delet", "remov"];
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
    "bmp", "gif", "ico", "jpeg", "jpg", "nzb", "png", "svg", "tbn", "torrent",
    "webp",
];

/// What a message has that matters here.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Message {
    pub told: Vec<Told>,
    /// Numbers that do not stand beside a path.
    pub loose: TitleIds,
    /// Somebody only tries whether it gets through.
    pub is_test: bool,
    /// Something was only begun, so there is nothing to see yet.
    pub has_begun: bool,
    /// Something was deleted, and nothing says that something else took its
    /// place.
    pub deleted: bool,
    /// Whatever the reason was, that is what happened. So the message only
    /// names what was there before.
    pub is_deletion: bool,
    /// So much of it was left out, because it is too much.
    pub left: usize,
}

/// A path that a message has, as the program writes it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Told {
    pub path: String,
    /// The numbers of the title that lies there.
    pub ids: TitleIds,
    /// Which part of the message has them. They are of one title only.
    pub part: usize,
    /// Something was there before or came from there, so it may be gone.
    pub was: bool,
    /// Whether it is a path for sure. A part of the address of a page looks
    /// the same.
    pub sure: bool,
}

impl Message {
    /// Reads what stands in the address and in the body: JSON of any shape,
    /// a form, or lines that are paths. Returns nothing if that is broken JSON.
    pub fn read(address: Option<&str>, body: &[u8]) -> Option<Self> {
        let mut reader = Reader::default();
        let address = address.unwrap_or_default();
        let mut found = reader.form(address);
        let text = String::from_utf8_lossy(body);
        let text = text.trim_start_matches('\u{feff}').trim();
        let json = text.starts_with(['{', '[', '"']);
        let json = json.then(|| serde_json::from_str(text).ok()).flatten();
        let is_broken = json.is_none() && is_meant_as_json(text);
        let has_paths = || text.lines().any(|line| whole_path(line).is_some());
        found.add(if let Some(value) = json {
            reader.part(&[], &value, Around::alone(), 0)
        } else if let Some(fields) = in_parts(text) {
            reader.fields(fields)
        } else if text.contains('=') && !has_paths() {
            reader.form(text)
        } else {
            reader.lines(text)
        });
        reader.hear();
        let found = reader.seal(found);
        let mut loose = found.loose;
        loose.extend(found.inner);
        let Reader {
            read,
            said,
            listed,
            left,
            ..
        } = reader;
        if is_broken && read.is_empty() {
            return None;
        }
        let told = told(read);
        let is_replaced = said.replaced || (!said.deletion && has_new(&told));
        // If the event is that something came, any other word is about its
        // source, or about something in it.
        let deleted = said.deletion || listed || (said.deleted && !said.came);
        Some(Self {
            told,
            loose: ids(&loose),
            is_test: said.test,
            has_begun: said.begun && !said.done,
            // What is only missing may come back.
            deleted: deleted && !is_replaced && !said.missing,
            is_deletion: said.deletion,
            left,
        })
    }

    /// Whether something was deleted, for good or for something better. It
    /// does not come back, so nobody has to look for it.
    pub fn takes_away(&self) -> bool {
        self.deleted || self.is_deletion
    }
}

/// Whether a text wants to be JSON, even if it is broken. One such as
/// `[info] Heat was added` does not.
fn is_meant_as_json(text: &str) -> bool {
    let inside = text.trim_start_matches('[').trim_start();
    let is_list = inside.len() < text.len();
    inside.starts_with('{') || (is_list && inside.starts_with('"'))
}

/// The databases that have a number for each title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Base {
    Tmdb,
    Tvdb,
    Imdb,
}

type Numbers = BTreeSet<(Base, String)>;

fn has_one(numbers: &Numbers, base: Base) -> bool {
    numbers.iter().any(|(one, _)| *one == base)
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
    let is = |word: &String, known: &[&str]| known.contains(&&**word);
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

/// Whether a path looks like one that things are downloaded to.
pub(super) fn speaks_of_a_source(path: &str) -> bool {
    has(&words(path), DOWNLOADS)
}

fn has(name: &[String], known: &[&str]) -> bool {
    name.iter().any(|word| known.contains(&&**word))
}

/// What words say about something that happened.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Said {
    test: bool,
    begun: bool,
    done: bool,
    /// The event itself is that something is there now.
    came: bool,
    deleted: bool,
    /// The event itself is that something was deleted.
    deletion: bool,
    replaced: bool,
    /// It is not where it should be, and nobody has deleted it.
    missing: bool,
}

impl Said {
    fn by(words: &[String]) -> Self {
        // `source deleted` is about nothing that is in a library, but
        // `removed from the library` is.
        let is_source = |word: &String| {
            word != "from" && WAS.iter().any(|known| word == known)
        };
        let not_found = |two: &[String]| two[0] == "not" && two[1] == "found";
        Self {
            test: has(words, &["test"]),
            begun: has(words, BEGUN),
            done: has(words, DONE),
            came: has(words, DONE) || has(words, BROUGHT),
            deleted: begins(words, REMOVED) && !words.iter().any(is_source),
            deletion: false,
            replaced: begins(words, &["overrid", "overwr", "replac", "upgrad"]),
            missing: has(words, &["lost", "missing"])
                || words.windows(2).any(not_found),
        }
    }

    /// What it says that something with this name is true. One such as
    /// `commercials_removed` is about something in the file.
    fn so(name: &[String]) -> Self {
        let said = Self::by(name);
        let whole = |word: &String| {
            WHOLE.iter().any(|known| word == known)
                || REMOVED.iter().any(|one| word.starts_with(one))
        };
        Self {
            came: false,
            deleted: said.deleted && name.iter().all(whole),
            ..said
        }
    }

    /// What a text says. Whether something has only begun counts where
    /// somebody says what `event` it is, and nowhere else.
    fn text(words: &[String], event: bool) -> Self {
        let said = Self::by(words);
        Self {
            test: said.test && event,
            begun: said.begun && event,
            done: said.done && event,
            came: said.came && event,
            deletion: said.deleted && event && !said.came,
            ..said
        }
    }

    fn add(&mut self, more: Self) {
        self.test |= more.test;
        self.begun |= more.begun;
        self.done |= more.done;
        self.came |= more.came;
        self.deleted |= more.deleted;
        self.deletion |= more.deletion;
        self.replaced |= more.replaced;
        self.missing |= more.missing;
    }
}

fn begins(words: &[String], known: &[&str]) -> bool {
    let mut all = words.iter();
    all.any(|word| known.iter().any(|one| word.starts_with(one)))
}

/// What the names around something say about it.
#[derive(Debug, Clone, Copy, Default)]
struct Around {
    /// It stands on its own, without any name.
    alone: bool,
    was: bool,
    /// What the names around a path say has become of it.
    said: Said,
    /// Whether it is a path, if that is clear.
    path: Option<bool>,
    /// Its numbers are not those of the title.
    other: bool,
    /// They are only if the path of the title stands beside them.
    apart: bool,
    /// It says what happened.
    event: bool,
    /// It describes the title or names a place, and says nothing about what
    /// happened.
    about: bool,
}

impl Around {
    fn alone() -> Self {
        Self {
            alone: true,
            path: Some(true),
            event: true,
            ..Self::default()
        }
    }

    /// The same for what has this name in there.
    fn with(self, name: &[String]) -> Self {
        let around = if self.alone { Self::default() } else { self };
        let mut said = Said::by(name);
        let gone = said.deleted || said.replaced || said.missing;
        said.add(around.said);
        // The name of an event says what it is: `{"event": {"name": "test"}}`.
        let event = has(name, EVENT) || (around.event && *name == ["name"]);
        let path = if has(name, ADDRESS) {
            Some(false)
        } else if has(name, PLACE) {
            Some(true)
        } else {
            around.path
        };
        // An episode can say which series it belongs to.
        let whole = has(name, &["series", "show"]);
        Self {
            alone: false,
            was: around.was || gone || has(name, WAS),
            said,
            path,
            other: has(name, OTHER) || (around.other && !whole),
            apart: has(name, APART) || (around.apart && !whole),
            event,
            about: !event
                && (around.about || has(name, ABOUT) || has(name, PLACE)),
        }
    }
}

/// What is in one part of a message.
#[derive(Debug, Default)]
struct Found {
    /// Paths that stand right here, by their places in the list of all.
    paths: Vec<usize>,
    /// Numbers that stand right here.
    own: Numbers,
    /// Those that count only if a path stands here as well.
    apart: Numbers,
    /// Those in parts of it that have no path.
    inner: Numbers,
    /// Those that belong to none of the paths in here.
    loose: Numbers,
    /// Whether there are paths in parts of it.
    more: bool,
}

impl Found {
    fn add(&mut self, other: Self) {
        self.paths.extend(other.paths);
        self.own.extend(other.own);
        self.apart.extend(other.apart);
        self.inner.extend(other.inner);
        self.loose.extend(other.loose);
        self.more |= other.more;
    }
}

#[derive(Debug)]
struct Read {
    path: String,
    numbers: Numbers,
    part: usize,
    was: bool,
    /// Whether it is a path, if that is clear.
    sure: Option<bool>,
}

#[derive(Debug, Default)]
struct Reader {
    read: Vec<Read>,
    /// So many parts have numbers beside a path.
    parts: usize,
    said: Said,
    /// Paths stand in a list of what was deleted.
    listed: bool,
    /// What texts say that may also be the title.
    heard: Vec<(Vec<String>, Said)>,
    left: usize,
}

impl Reader {
    /// Takes in what has this name, with everything in it.
    fn part(
        &mut self,
        name: &[String],
        value: &Value,
        around: Around,
        depth: usize,
    ) -> Found {
        let mut found = Found::default();
        match value {
            Value::Null | Value::Bool(false) => {}
            Value::Bool(true) => self.said.add(Said::so(name)),
            Value::Number(number) => {
                number_in(name, &number.to_string(), around, &mut found);
            }
            Value::String(text) => {
                return self.text(name, text, around, depth);
            }
            Value::Array(_) | Value::Object(_) if depth >= DEEPEST => {
                self.left += 1;
            }
            Value::Array(all) => {
                for one in all {
                    found.add(self.part(name, one, around, depth + 1));
                }
            }
            Value::Object(all) => {
                let mut inside = Found::default();
                for (name, one) in all {
                    let name = words(name);
                    let around = around.with(&name);
                    inside.add(self.part(&name, one, around, depth + 1));
                }
                return self.seal(inside);
            }
        }
        found
    }

    fn text(
        &mut self,
        name: &[String],
        text: &str,
        around: Around,
        depth: usize,
    ) -> Found {
        let text = text.trim();
        // Some programs put one message into another.
        if text.starts_with(['{', '['])
            && depth < DEEPEST
            && let Ok(value) = serde_json::from_str(text)
        {
            return self.part(name, &value, around, depth + 1);
        }
        let mut found = Found::default();
        let parts = text.split(['\n', '|']).filter(|p| !p.trim().is_empty());
        let paths: Option<Vec<_>> = parts.map(whole_path).collect();
        // A folder can have such a line in its name.
        let paths = paths.or_else(|| Some(vec![whole_path(text)?]));
        if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
            let paths = paths.into_iter();
            found.paths =
                paths.filter_map(|path| self.path(path, around)).collect();
            return found;
        }
        // Such as `tmdb://949`.
        if let Some((name, number)) = text.split_once("://") {
            number_in(&words(name), number, around, &mut found);
        }
        number_in(name, text, around, &mut found);
        match &*text.to_ascii_lowercase() {
            "true" | "yes" | "1" => self.said.add(Said::so(name)),
            _ if around.event => {
                let said = short(text).map(|text| Said::text(&text, true));
                self.said.add(said.unwrap_or_default());
            }
            _ if !around.about => self.happened(text, false),
            _ => {}
        }
        found
    }

    /// Takes in what a short text says that may also be the title.
    fn happened(&mut self, text: &str, event: bool) {
        let Some(words) = short(text) else { return };
        let said = Said::text(&words, event);
        if said != Said::default() {
            self.heard.push((words, said));
        }
    }

    /// Takes in what was heard, now that all paths are there. A text that a
    /// folder is named after is the title, such as `Begin Again (2013)`.
    fn hear(&mut self) {
        let heard = std::mem::take(&mut self.heard);
        if heard.is_empty() {
            return;
        }
        let names = self.read.iter().flat_map(|one| parts(&one.path));
        let names: BTreeSet<Vec<String>> = names.map(words).collect();
        for (text, said) in heard {
            // What begins with it comes right after it.
            let next = names.range(text.clone()..).next();
            let is_title = next.is_some_and(|name| {
                *name == text || (text.len() > 1 && name.starts_with(&text))
            });
            if !is_title {
                self.said.add(said);
            }
        }
    }

    /// Returns the place of a path in the list of all.
    fn path(&mut self, path: String, around: Around) -> Option<usize> {
        // `{"deleted": ["/films/Heat"]}` says it as well.
        self.listed |= around.said.deleted;
        self.said.replaced |= around.said.replaced;
        self.said.missing |= around.said.missing;
        let known = self.read.iter().position(|one| one.path == path);
        if let Some(at) = known {
            let one = &mut self.read[at];
            one.was &= around.was;
            one.sure = one.sure.max(around.path);
            return Some(at);
        }
        if self.read.len() >= MOST {
            self.left += 1;
            return None;
        }
        let video = is_media_file_path(Path::new(&path));
        self.read.push(Read {
            path,
            numbers: Numbers::new(),
            part: 0,
            was: around.was,
            sure: if video { Some(true) } else { around.path },
        });
        Some(self.read.len() - 1)
    }

    /// Ends a part: its numbers belong to the paths that stand beside them.
    /// If there are none, they may belong to those of a part around it.
    fn seal(&mut self, inside: Found) -> Found {
        let Found {
            paths,
            own: mut numbers,
            mut apart,
            mut inner,
            mut loose,
            more,
        } = inside;
        // The address of a page is no place of a title.
        let is_place = |at: &usize| self.read[*at].sure != Some(false);
        if paths.iter().any(is_place) {
            apart.retain(|(base, _)| !has_one(&numbers, *base));
            numbers.extend(apart);
        }
        // What stands here counts more than what stands deeper.
        inner.retain(|(base, _)| !has_one(&numbers, *base));
        numbers.extend(inner);
        if paths.is_empty() && !more {
            return Found {
                inner: numbers,
                loose,
                ..Found::default()
            };
        }
        // Where the title came from has them only if nothing else is named.
        // Until that is clear, they belong to the rest as well.
        let mut beside = false;
        self.parts += 1;
        for at in paths {
            let read = &mut self.read[at];
            if read.sure == Some(false) {
                continue;
            }
            beside |= !read.was;
            if !numbers.is_empty() {
                read.numbers.extend(numbers.iter().cloned());
                read.part = self.parts;
            }
        }
        if !beside {
            loose.extend(numbers);
        }
        Found {
            loose,
            more: true,
            ..Found::default()
        }
    }

    /// Reads a form, or the part of an address that looks like one.
    fn form(&mut self, text: &str) -> Found {
        self.fields(form_urlencoded::parse(text.as_bytes()))
    }

    /// Reads what somebody has filled in, each with its name.
    fn fields<Name: AsRef<str>, Text: AsRef<str>>(
        &mut self,
        all: impl IntoIterator<Item = (Name, Text)>,
    ) -> Found {
        let mut found = Found::default();
        for (name, value) in all {
            let name = words(name.as_ref());
            let around = Around::default().with(&name);
            found.add(self.text(&name, value.as_ref(), around, 0));
        }
        found
    }

    /// Reads lines that are paths. The others may say what happened.
    fn lines(&mut self, text: &str) -> Found {
        let mut found = Found::default();
        for line in text.lines() {
            match whole_path(line) {
                Some(path) => {
                    found.paths.extend(self.path(path, Around::alone()));
                }
                None => self.happened(line, true),
            }
        }
        found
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

fn number_in(name: &[String], text: &str, around: Around, found: &mut Found) {
    if let Some(base) = base(name).filter(|_| !around.other) {
        let numbers = if around.apart {
            &mut found.apart
        } else {
            &mut found.own
        };
        numbers.extend(number(base, text));
    }
}

fn told(all: Vec<Read>) -> Vec<Told> {
    // If it only names where something was, it means that place. The same goes
    // for paths that have no name which says so.
    let only_was = all.iter().all(|one| one.was);
    let unnamed = all.iter().all(|one| one.sure != Some(true));
    let told = all.into_iter().map(|one| {
        let was = one.was && !only_was;
        Told {
            path: one.path,
            ids: if was {
                TitleIds::default()
            } else {
                ids(&one.numbers)
            },
            part: one.part,
            was,
            sure: one.sure.unwrap_or(unnamed),
        }
    });
    told.collect()
}

/// Whether there is something new beside what was there before. A folder that
/// this lies in is nothing new.
fn has_new(told: &[Told]) -> bool {
    let old: Vec<_> = told.iter().filter(|one| one.was).collect();
    let is_around =
        |one: &Told| old.iter().any(|o| below(&o.path, &one.path).is_some());
    let is_new = |one: &Told| one.sure && !one.was && !is_around(one);
    !old.is_empty() && told.iter().any(is_new)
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

    fn message(told: &Value) -> Message {
        Message::read(None, told.to_string().as_bytes()).unwrap()
    }

    fn film(tmdb: i64) -> TitleIds {
        TitleIds {
            tmdb: Some(tmdb),
            ..TitleIds::default()
        }
    }

    /// The paths in a message, with `?` before one that is none for sure and
    /// `-` before one where something was, and their numbers at TMDB.
    fn paths(message: &Message) -> Vec<(String, Option<i64>)> {
        let paths = message.told.iter().map(|one| {
            let mark = match (one.was, one.sure) {
                (true, _) => "-",
                (false, true) => "",
                (false, false) => "?",
            };
            (format!("{mark}{}", one.path), one.ids.tmdb)
        });
        paths.collect()
    }

    fn named(all: &[(&str, Option<i64>)]) -> Vec<(String, Option<i64>)> {
        let all = all.iter().map(|(path, id)| ((*path).to_owned(), *id));
        all.collect()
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
        let mut told = download.told.iter();
        let folder = told.find(|one| one.path == "/movies/Heat (1995)");
        let ids = &folder.unwrap().ids;
        assert_eq!(ids.imdb.as_deref(), Some("tt0113277"));
        assert_eq!(download.loose, TitleIds::default());
        assert!(!download.deleted, "it was replaced");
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
        assert!(lines.deleted);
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
            assert!(!message.has_begun && !message.deleted, "{body}");
        }
        // The title in a line of its own says nothing about what happened.
        for (title, begun) in [
            ("Begin Again (2013)", false),
            ("Begin Again", false),
            ("Recording has begun", true),
        ] {
            let lines = format!("{title}\n/films/Begin Again (2013)/b.mkv");
            let message = Message::read(None, lines.as_bytes()).unwrap();
            assert_eq!(message.has_begun, begun, "{title}");
        }
        // These can be read, and they name nothing.
        assert_eq!(message(&json!({"level": "ok"})), Message::default());
        for nothing in ["", "Heat was added", "a=b", "[info] Heat was added"] {
            let read = Message::read(None, nothing.as_bytes());
            assert_eq!(read, Some(Message::default()), "{nothing}");
        }
        for broken in [
            "{\"path\": \"/a",
            r#"{"event": "deleted", "path": "D:\Films\Heat"}"#,
            "[\n  {\"path\": /a}\n]",
            "[\"/a",
        ] {
            assert_eq!(
                Message::read(None, broken.as_bytes()),
                None,
                "{broken}"
            );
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

        // These have the path elsewhere, so it depends on the rest.
        let apart = json!({
            "movie": {"id": 5, "tmdbId": 949, "collection": {"tmdbId": 77}},
            "file": {"path": "/films/Heat/heat.mkv"},
        });
        let apart = message(&apart);
        assert_eq!(
            (apart.told[0].ids.tmdb, apart.loose.tmdb),
            (None, Some(949))
        );
        let from = json!({"from": "/downloads/x.mkv", "tmdb": 949, "to": {
            "path": "/films/Heat/heat.mkv",
        }});
        assert_eq!(message(&from).loose, film(949));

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
        let both = message(&both);
        let expected = [dune[0], ("/films/Heat", Some(949))];
        assert_eq!(paths(&both), named(&expected));
        assert_eq!(both.loose, TitleIds::default());

        // Nobody knows which one is meant, or they are of something else.
        for unclear in [
            json!({"path": "/a/b", "x": {"tmdb": 1}, "y": {"tmdb": 2}}),
            json!({"path": "/a/b", "episodes": [{"tmdbId": 3}]}),
            json!({"path": "/a/b", "remoteMovie": {"tmdbId": 3}}),
            json!({"path": "/a/b", "result": {"url": "/x", "tmdb": 3}}),
            json!({"path": "/a/b", "id": 3, "tmdb": 0, "imdb": "tt"}),
            json!({"path": "/a/b", "tmdb": -1, "imdbId": "0113277"}),
        ] {
            let read = message(&unclear);
            assert_eq!(read.told[0].ids, TitleIds::default(), "{unclear}");
            assert_eq!(read.loose, TitleIds::default(), "{unclear}");
        }
        let series = json!({"episode": {"tvdbId": 1, "series": {
            "path": "/tv/Dark", "tvdbId": 334_824,
        }}});
        assert_eq!(message(&series).told[0].ids.tvdb, Some(334_824));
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
        let says = |more: Value| {
            let mut told = json!({"path": "/films/Heat/heat.mkv"});
            for (name, value) in more.as_object().unwrap() {
                told[name] = value.clone();
            }
            let read = message(&told);
            (read.deleted, read.is_test, read.has_begun)
        };
        for deleted in [
            json!({"eventType": "MovieFileDelete", "deleteReason": "manual"}),
            json!({"event": "file.removed"}),
            json!({"event": {"name": "movie_deleted"}}),
            json!({"message": "Removed a film", "upgrade": false}),
            json!({"deleted": true}),
            json!({"path": "/films", "deleted": ["/films/Heat/heat.mkv"]}),
            json!({"event": "removed from the library", "status": "done"}),
            json!({"removedFromLibrary": true}),
        ] {
            assert_eq!(
                says(deleted.clone()),
                (true, false, false),
                "{deleted}"
            );
        }
        for replaced in [
            json!({"event": "MovieFileDelete", "deleteReason": "upgrade"}),
            json!({"event": "delete", "reason": "manualOverride"}),
            json!({"event": "delete", "isUpgrade": "True"}),
            json!({"event": "delete", "replaced": ["/films/Heat/old.mkv"]}),
            json!({"deleted": ["/films/Heat/old.mkv"]}),
            json!({"event": "add", "deletedSource": "/downloads/heat.mkv"}),
            json!({"event": "add", "delete_source": true, "remove_old": "1"}),
            json!({"event": "Download", "deletedFiles": false}),
            json!({"event": "import", "title": "Deleted", "tags": ["remove"]}),
            json!({"relativePath": "Deleted scenes.mkv"}),
            json!({"film": "Heat", "commercialsRemoved": true}),
            // What came is there, whatever was deleted for it.
            json!({"event": "finished", "message": "Removed 3 commercials"}),
            json!({"event": "Imported, source deleted"}),
            json!({"status": "added", "deleted": true}),
            // This may come back.
            json!({"event": "FileDelete", "reason": "missingFromDisk"}),
            json!({"event": "deleted", "message": "File not found"}),
            json!({"deleted": true, "lost": true}),
        ] {
            let nothing = (false, false, false);
            assert_eq!(says(replaced.clone()), nothing, "{replaced}");
        }
        // What it was deleted for changes nothing about that.
        for (told, is_deletion) in [
            (json!({"event": "FileDelete", "reason": "upgrade"}), true),
            (json!({"event": "FileDelete", "reason": "missing"}), true),
            (json!({"event": "imported", "message": "x deleted"}), false),
            (json!({"event": "deleted"}), true),
            (json!({"event": "Download", "isUpgrade": true}), false),
            (json!({"deletedFiles": ["/films/Heat/old.mkv"]}), false),
        ] {
            assert_eq!(message(&told).is_deletion, is_deletion, "{told}");
        }
        for test in [
            json!({"eventType": "Test"}),
            json!({"notification_type": "TEST_NOTIFICATION"}),
            json!({"test": true}),
        ] {
            assert_eq!(says(test.clone()), (false, true, false), "{test}");
        }
        for begun in [
            json!({"eventType": "Grab"}),
            json!({"event": "download_started"}),
        ] {
            assert_eq!(says(begun.clone()), (false, false, true), "{begun}");
        }
        let done = json!({"event": "start", "status": "finished"});
        assert_eq!(says(done), (false, false, false));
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
    }

    #[test]
    fn a_message_costs_only_so_much() {
        let paths = (0..MOST + 5).map(|number| format!("/films/{number}.mkv"));
        let many = message(&json!({"files": paths.collect::<Vec<_>>()}));
        assert_eq!((many.told.len(), many.left), (MOST, 5));
        let mut deep = json!({"path": "/films/Heat"});
        for _ in 0..DEEPEST {
            deep = json!([deep]);
        }
        assert_eq!((message(&deep).told.len(), message(&deep).left), (0, 1));
    }
}
