//! Brings into the library what other programs tell of.
//!
//! A message only says where to look. What is new and what is gone is on the
//! disk. The scanner looks at one title as a whole. So what is told of the
//! same title within a moment, such as all episodes of a season, makes one
//! look.

use super::{
    Last, Program,
    folders::{
        Folders, Place, SameEnd, Shelves, Spot, below, is_file, is_season,
        nearest, parts, place, title_of, without_links,
    },
    libraries,
    message::{Message, Titled, Told, What, speaks_of_a_source},
};
use crate::infra::{
    app_state::AppState,
    connections::{ChangeError, Connections, lock},
};
use chrono::Utc;
use ferrex_core::{
    database::repositories::match_hints::{MatchHints, TitleIds},
    domain::scan::{
        actors::{
            FileSystemEvent, FileSystemEventKind, LibraryActorCommand,
            LibraryRootsId, is_media_file_path,
        },
        fs_watch::EVENT_VERSION,
        orchestration::scan_cursor::normalize_path,
    },
    error::{MediaError, Result},
    types::{LibraryId, library::LibraryType},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    task::spawn_blocking,
    time::{Instant, sleep, timeout},
};
use tracing::{debug, info, warn};
use uuid::Uuid;

/// What comes within this time belongs together.
const GATHER: Duration = Duration::from_secs(2);
/// A share can show a new file later than the machine that wrote it.
const APPEARS: Duration = Duration::from_secs(60);
/// A disk that takes longer to answer does not answer, unless somebody waits
/// for what is on it anyway.
const DISK: Duration = Duration::from_secs(10);
/// A title that is being looked at already has to wait until that is done.
const LONGEST: Duration = Duration::from_secs(15 * 60);
/// So many looks at the disk happen at once. A disk that hangs holds no more
/// threads up than that.
const LOOKS: usize = 4;
/// So many paths of a message are looked for in all libraries. The others
/// are mostly in the same folder.
const SEARCHED: usize = 8;
/// So many paths are waited for that nobody finds here. Some programs tell
/// of everything at once.
const SOUGHT: usize = 50;
/// So many folders are listed that nobody knows here.
const UNKNOWN: usize = 20;
/// So many names of folders are learned. Some tools have a new folder each
/// time that they work on something.
const LEARNED: usize = 20;
/// The likeliest mistake of somebody who sets up another program by hand.
const NO_FILE: &str = "a message that names no file. It needs the whole path \
    of the new file or its folder";

/// A title in one library, and the folder of the library that it is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Title {
    library: LibraryId,
    root: u16,
    path: PathBuf,
}

impl Title {
    fn of(spot: &Spot) -> Self {
        Self {
            library: spot.library,
            root: spot.root,
            path: spot.title.clone(),
        }
    }

    fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }
}

/// What was told of a title.
#[derive(Debug, Default)]
struct News {
    /// There is something to see at once.
    now: bool,
    /// What was deleted for good, as the scanner writes it down.
    gone: Vec<PathBuf>,
    awaited: Vec<Awaited>,
}

impl News {
    fn is_empty(&self) -> bool {
        !self.now && self.gone.is_empty() && self.awaited.is_empty()
    }
}

/// Something that is not there yet.
#[derive(Debug)]
struct Awaited {
    path: PathBuf,
    until: Instant,
    /// The connection that says so if it never comes.
    by: Option<String>,
    /// Whether the scanner has looked at the title without it.
    looked: bool,
}

impl Awaited {
    /// Waits for it as well. However many messages name it, it is waited for
    /// once, and as long as the last of them says.
    fn join(self, all: &mut Vec<Self>) {
        match all.iter_mut().find(|known| known.path == self.path) {
            Some(known) => known.until = known.until.max(self.until),
            None => all.push(self),
        }
    }
}

/// What waits until the scanner looks at it.
#[derive(Debug)]
pub(super) struct Arrivals {
    titles: Mutex<HashMap<Title, News>>,
    /// Paths that nobody finds here, with the connection that tells of them.
    /// One message waits for each.
    sought: Mutex<BTreeSet<(String, String)>>,
    looks: Arc<Semaphore>,
}

impl Default for Arrivals {
    fn default() -> Self {
        Self {
            titles: Mutex::default(),
            sought: Mutex::default(),
            looks: Arc::new(Semaphore::new(LOOKS)),
        }
    }
}

impl Arrivals {
    /// Adds something. Says whether nobody sees to this title yet.
    fn add(&self, title: Title, news: News) -> bool {
        match lock(&self.titles).entry(title) {
            Entry::Occupied(mut waiting) => {
                let waiting = waiting.get_mut();
                waiting.now |= news.now;
                waiting.gone.extend(news.gone);
                waiting.awaited.extend(news.awaited);
                false
            }
            Entry::Vacant(new) => {
                new.insert(news);
                true
            }
        }
    }

    /// Everything that is new about this title. If that is nothing, whoever
    /// asks can be `done` with it.
    fn take(&self, title: &Title, done: bool) -> Option<News> {
        let mut all = lock(&self.titles);
        let news = std::mem::take(all.get_mut(title)?);
        if done && news.is_empty() {
            all.remove(title);
            return None;
        }
        Some(news)
    }

    /// Waits for paths that a connection tells of. Returns nothing if others
    /// wait for all of them already.
    fn seek(&self, id: &str, paths: &[String]) -> Option<Seeking<'_>> {
        let new = paths.iter().map(|path| (id.to_owned(), path.clone()));
        let new: Vec<_> = {
            let mut all = lock(&self.sought);
            new.filter(|one| all.insert(one.clone())).collect()
        };
        if new.is_empty() {
            return None;
        }
        Some(Seeking {
            all: self,
            paths: new,
        })
    }

    /// Whether too much is waited for already.
    fn is_busy(&self) -> bool {
        lock(&self.sought).len() >= SOUGHT
    }

    /// Looks at the disk, if it answers within this time.
    async fn on_disk<T: Send + 'static>(
        &self,
        patience: Duration,
        look: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let looks = Arc::clone(&self.looks);
        let look = async {
            let turn = looks.acquire_owned().await.ok()?;
            let look = spawn_blocking(move || {
                // It is over when the disk has answered, and not before.
                let _turn = turn;
                look()
            });
            look.await.ok()
        };
        timeout(patience, look).await.ok().flatten()
    }

    /// Which of the paths of a title can be seen from here now.
    async fn there(&self, title: &Title, awaited: &[Awaited]) -> Vec<PathBuf> {
        let Some(until) = awaited.iter().map(|one| one.until).max() else {
            return Vec::new();
        };
        let folder = title.path.clone();
        let paths: Vec<_> = awaited.iter().map(|o| o.path.clone()).collect();
        let look = move || {
            let mut answers = Answers::default();
            let there = |path: &PathBuf| answers.has(&folder, path);
            paths.into_iter().filter(there).collect()
        };
        self.on_disk(patience(until), look)
            .await
            .unwrap_or_default()
    }
}

/// How long the disk may take to answer, if somebody waits `until` then for
/// what is on it. One that was asleep takes a while.
fn patience(until: Instant) -> Duration {
    until.saturating_duration_since(Instant::now()).max(DISK)
}

struct Seeking<'a> {
    all: &'a Arrivals,
    paths: Vec<(String, String)>,
}

impl Drop for Seeking<'_> {
    fn drop(&mut self) {
        let mut all = lock(&self.all.sought);
        for path in &self.paths {
            all.remove(path);
        }
    }
}

/// What the disk has said. Nobody asks it twice for the same, nor for what
/// lies in a folder that is not there.
#[derive(Debug, Default)]
struct Answers(HashMap<PathBuf, Is>);

impl Answers {
    /// What is at the path of a title, or somewhere in it.
    fn at(&mut self, title: &Path, path: &Path) -> Is {
        let is = self.ask(title);
        match is {
            Is::Folder => self.ask(path),
            _ if path == title => is,
            _ => Is::Nothing,
        }
    }

    fn has(&mut self, title: &Path, path: &Path) -> bool {
        self.at(title, path) != Is::Nothing
    }

    fn ask(&mut self, path: &Path) -> Is {
        if let Some(is) = self.0.get(path) {
            return *is;
        }
        let is = match path.metadata() {
            Ok(about) if about.is_dir() => Is::Folder,
            Ok(_) => Is::File,
            Err(_) => Is::Nothing,
        };
        self.0.insert(path.to_owned(), is);
        is
    }
}

/// Something that a message tells of, where it is here.
#[derive(Debug, Clone)]
struct Here {
    /// Which of the paths of the message it is.
    told: usize,
    spot: Spot,
    is: Is,
    /// The message is about something else.
    was: bool,
    sure: bool,
    /// It has the same name, and still it can be something else.
    is_guess: bool,
}

/// What the disk has at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    Nothing,
    Folder,
    File,
}

impl Here {
    fn new(at: usize, told: &Told, spot: Spot, answers: &mut Answers) -> Self {
        Self {
            told: at,
            is: answers.at(&spot.title, &spot.path),
            spot,
            was: told.is != What::Meant,
            sure: told.sure,
            is_guess: false,
        }
    }

    fn is_there(&self) -> bool {
        self.is != Is::Nothing
    }

    fn is_file(&self) -> bool {
        match self.is {
            Is::Nothing => is_file(&self.spot.path.to_string_lossy()),
            is => is == Is::File,
        }
    }

    fn title(&self) -> Titled {
        Titled {
            name: self.spot.name(self.is_file()),
            is_here: true,
        }
    }

    /// Whether its numbers are those of the title for sure. Returns nothing
    /// if they may be of something in it.
    fn has_numbers_of_title(&self) -> Option<bool> {
        let Spot {
            path, title, holds, ..
        } = &self.spot;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let is_series = *holds == LibraryType::Series;
        if is_series && (self.is_file() || (path != title && is_season(&name)))
        {
            // They may be those of the episode or the season.
            return None;
        }
        Some(!is_series || path == title)
    }
}

/// What a look at the disk makes of a message.
#[derive(Debug, Default)]
struct Sought {
    here: Vec<Here>,
    /// Which title each path of the message is of, also if that is left out
    /// or in no library.
    titles: Vec<Option<Titled>>,
    /// Somebody chose to leave something of it out of Ferrex.
    left_out: bool,
    /// It names a library as a whole.
    whole: bool,
    /// Paths that are in no library, as far as somebody entered that.
    outside: Vec<String>,
    /// What folders are called there and here, as this message shows.
    names: Folders,
    /// Folders whose names here are wrong then.
    wrong: Vec<String>,
    /// Another place fits than the one that is known. Either that one is
    /// wrong, or something only appears later there.
    doubtful: bool,
    /// Paths that nobody can find here yet. What is `here` then only has the
    /// same name.
    lost: Vec<String>,
    /// Where the clearest of what is in no library would be here.
    near: Option<PathBuf>,
}

/// Finds out where everything is that a message tells of. `learned` are the
/// names among those `known` that nobody has entered. It asks the disk, so it
/// can take a while.
fn seek(
    message: &Message,
    known: &Folders,
    learned: &Folders,
    shelves: &Shelves,
) -> Sought {
    let mut answers = Answers::default();
    let (mut sought, mut open) =
        as_known(message, known, learned, shelves, &mut answers);
    // What is in no library matters only if nothing is.
    let some = !sought.here.is_empty();
    if some && message.is_deletion {
        return sought;
    }
    if sought.here.iter().any(Here::is_there) {
        open.retain(|one| is_another(&one.told.path, &sought.here));
    }
    let found = open.iter().filter_map(|open| {
        let path = &open.told.path;
        let same = shelves.by_end(path);
        // Another version can have the same folder, and a new file may only
        // be late. So a folder tells nothing if the message names a file in
        // it that is not there.
        let is_clear =
            same.parts > 1 || (same.is_only && !names_file_in(message, path));
        // Nor does it say that a name is wrong that is known.
        let teaches = same.parts > 1 || (is_clear && !open.has_place);
        let fits = same.parts > 0 && (is_clear || !some);
        fits.then_some(Found {
            open,
            same,
            teaches,
        })
    });
    let found: Vec<_> = found.collect();
    let lessons = || found.iter().filter(|one| one.teaches);
    if !some && lessons().next().is_none() {
        let is_video = |path: &str| is_media_file_path(path.as_ref());
        let lost = open.iter().map(|one| &one.told.path);
        let lost = lost.filter(|path| found.is_empty() || is_video(path));
        sought.lost = lost.cloned().collect();
    }
    sought.names = clear_names(lessons().map(|one| &one.same));
    // What somebody has entered stays. What was deleted can have the same
    // name as something that is still there.
    sought.names.retain(|there, _| {
        let entered = known.get(there);
        let entered = entered.filter(|here| learned.get(there) != Some(*here));
        entered.is_none() && !message.is_deletion
    });
    // The nearest folder counts, so others may stay beside a new one.
    let wrong = lessons().filter_map(|one| one.open.name.clone());
    let covers = |new: &String, old: &str| below(old, new).is_some();
    let wrong = wrong.filter(|old| sought.names.keys().any(|n| covers(n, old)));
    sought.wrong = wrong.collect();
    let named = !some && !sought.names.is_empty();
    if named {
        let mut known = known.clone();
        known.retain(|there, _| !sought.wrong.contains(there));
        known.extend(sought.names.clone());
        let (again, _) =
            as_known(message, &known, learned, shelves, &mut answers);
        sought.here = again.here;
        sought.titles = again.titles;
    }
    sought.doubtful = found.iter().any(|one| one.open.has_place);
    for one in found {
        let Open { at, told, .. } = *one.open;
        // Its folder has a name here now.
        if named && nearest(&sought.names, &told.path).is_some() {
            continue;
        }
        let is_guess = one.open.has_place || !one.teaches || !one.same.is_only;
        for spot in one.same.spots {
            let known = |one: &Here| one.spot.stored == spot.stored;
            if sought.here.iter().any(known) {
                continue;
            }
            let here = Here {
                is_guess,
                ..Here::new(at, told, spot, &mut answers)
            };
            if !is_guess {
                sought.titles[at] = Some(here.title());
            }
            sought.here.push(here);
        }
    }
    sought
}

/// Whether a message names a file that lies in this folder.
fn names_file_in(message: &Message, folder: &str) -> bool {
    let files = message.told.iter();
    let files = files.filter(|one| one.sure && one.is == What::Meant);
    let mut files = files.filter(|one| is_media_file_path(one.path.as_ref()));
    files.any(|one| below(&one.path, folder).is_some_and(|r| !r.is_empty()))
}

/// Whether a path is of another title than what is `here`. It can also be the
/// same one by another name, or where that came from.
fn is_another(path: &str, here: &[Here]) -> bool {
    let title = title_of(path).map(|(_, title)| title);
    let file = parts(path).last().copied();
    let is = |name: &Path, end: Option<&str>| {
        name.file_name().zip(end).is_some_and(|(a, b)| a == b)
    };
    let is_same =
        |one: &Here| is(&one.spot.title, title) || is(&one.spot.path, file);
    !speaks_of_a_source(path) && !here.iter().any(is_same)
}

/// A path that may be elsewhere.
struct Open<'a> {
    /// Which of the paths of the message it is.
    at: usize,
    told: &'a Told,
    /// The folder there whose name here may be wrong.
    name: Option<String>,
    /// There is a place for it by that name, and it may only be late.
    has_place: bool,
}

/// Where such a path can be, since it ends in the same way.
struct Found<'a> {
    open: &'a Open<'a>,
    same: SameEnd,
    /// It is clear enough to say what its folder is called here.
    teaches: bool,
}

/// Finds everything where it has to be with the names that are `known`.
fn as_known<'a>(
    message: &'a Message,
    known: &Folders,
    learned: &Folders,
    shelves: &Shelves,
    answers: &mut Answers,
) -> (Sought, Vec<Open<'a>>) {
    let mut sought = Sought::default();
    let mut open = Vec::new();
    for (at, told) in message.told.iter().enumerate() {
        sought.titles.push(title_there(told));
        if told.is == What::Around {
            continue;
        }
        let path = match place(known, &told.path) {
            Place::Here(path) => path,
            // Both can be on the same machine.
            Place::Unknown => PathBuf::from(&told.path),
            Place::LeftOut => {
                sought.left_out = true;
                continue;
            }
        };
        if shelves.is_whole(&path) {
            sought.whole = true;
            sought.titles[at] = None;
            continue;
        }
        let spots = shelves.find(&path);
        let name = nearest(known, &told.path);
        let entered =
            name.is_some_and(|(there, here)| learned.get(there) != Some(here));
        if !told.sure || told.is != What::Meant {
            // Nobody misses it.
        } else if !entered {
            let mut titles = spots.iter().map(|spot| &spot.title);
            if !titles.any(|title| answers.has(title, title)) {
                open.push(Open {
                    at,
                    told,
                    name: name.map(|(there, _)| there.clone()),
                    has_place: !spots.is_empty(),
                });
            }
        } else if spots.is_empty() {
            sought.outside.push(told.path.clone());
        }
        let here = spots.into_iter();
        let here = here.map(|spot| Here::new(at, told, spot, answers));
        let here: Vec<_> = here.collect();
        let is_title =
            |one: &&Here| told.is != What::Was && (told.sure || one.is_there());
        if let Some(one) = here.first().filter(is_title) {
            sought.titles[at] = Some(one.title());
        }
        sought.here.extend(here);
    }
    // Files tell most, and the others may be all of a library there.
    open.sort_by_key(|one| !is_media_file_path(one.told.path.as_ref()));
    open.truncate(SEARCHED);
    (sought, open)
}

/// The title of something that has no place here. What was only downloaded
/// has the same one as what it became.
fn title_there(told: &Told) -> Option<Titled> {
    let counts = told.sure
        && matches!(told.is, What::Meant | What::Gone)
        && !speaks_of_a_source(&told.path);
    let (_, name) = title_of(&told.path).filter(|_| counts)?;
    Some(Titled {
        name: name.to_owned(),
        is_here: false,
    })
}

/// What folders are called there and here, as far as there is only one way to
/// read it.
fn clear_names<'a>(found: impl Iterator<Item = &'a SameEnd>) -> Folders {
    // Which folders there a title is in, by where it is here.
    let mut titles: BTreeMap<(&Path, &str), BTreeSet<&str>> = BTreeMap::new();
    for same in found {
        if let (Some((there, here)), Some(spot)) =
            (&same.names, same.spots.first())
        {
            let title = (&*spot.title, here.as_str());
            titles.entry(title).or_default().insert(there);
        }
    }
    let mut names: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for ((_, here), mut folders) in titles {
        // Where it was downloaded to, there is something else every time.
        folders.retain(|there| !speaks_of_a_source(there));
        if let (Some(there), 1) = (folders.first(), folders.len()) {
            names.entry(there).or_default().insert(here);
        }
    }
    let clear = names.into_iter().filter(|(_, here)| here.len() == 1);
    let clear = clear.filter_map(|(there, here)| {
        Some((there.to_owned(), (*here.first()?).to_owned()))
    });
    clear.collect()
}

/// Which title lies where, as the message has it.
fn numbers(message: &Message, sought: &Sought) -> Vec<(PathBuf, TitleIds)> {
    let numbers = message.numbers(&sought.titles);
    let mut all: BTreeMap<&Path, Option<&TitleIds>> = BTreeMap::new();
    for one in sought.here.iter().filter(|one| !one.was && !one.is_guess) {
        let ids = &numbers[one.told];
        if ids.is_empty() {
            continue;
        }
        if let Some(sure) = one.has_numbers_of_title() {
            let known = all.entry(&one.spot.stored).or_insert(Some(ids));
            // Of two different ones, nobody knows which is right.
            *known = known.filter(|known| sure && *known == ids);
        }
    }
    // Everything that lies in a folder gets its numbers, also what comes into
    // it later. So one that is around the title has none, nor has the folder
    // of a film whose file is named as well.
    let mut all = all.into_iter().peekable();
    let mut numbers = Vec::new();
    while let Some((at, ids)) = all.next() {
        let is_around =
            all.peek().is_some_and(|(next, _)| next.starts_with(at));
        if let Some(ids) = ids.filter(|_| !is_around) {
            numbers.push((at.to_owned(), ids.clone()));
        }
    }
    numbers
}

/// Whether what is not on the disk was deleted for good, so that nobody has
/// to wait whether it comes back. If anything that the message names is still
/// there, only the folder that this lay in may be.
fn gone_for_good(message: &Message, here: &[Here]) -> bool {
    let is_emptied = |one: &Here| {
        let mut gone = here.iter().filter(|gone| !gone.is_there());
        gone.any(|gone| gone.spot.path.starts_with(&one.spot.path))
    };
    let mut there = here.iter().filter(|one| one.is_there());
    message.is_for_good && there.all(is_emptied)
}

/// What there is to do about each title, and which ones it is about. If one
/// of them never comes, the connection `by` says so.
fn news(
    message: &Message,
    here: Vec<Here>,
    by: Option<&str>,
) -> (HashMap<Title, News>, Vec<Title>) {
    let gone = gone_for_good(message, &here);
    let mut titles: HashMap<Title, News> = HashMap::new();
    let mut about = Vec::new();
    for one in here {
        // It may be part of the address of a page.
        if !one.is_there() && !one.sure && !one.was {
            continue;
        }
        let title = Title::of(&one.spot);
        if !one.was && !about.contains(&title) {
            about.push(title.clone());
        }
        let news = titles.entry(title).or_default();
        if !one.is_there() && gone {
            news.gone.push(one.spot.stored);
        } else if one.is_there() || one.was || message.is_deletion {
            news.now = true;
        } else {
            news.awaited.push(Awaited {
                path: one.spot.path,
                until: Instant::now() + APPEARS,
                by: by.map(str::to_owned),
                looked: false,
            });
        }
    }
    (titles, about)
}

/// Notes something that is about no title here.
fn only(all: &Connections, id: &str, what: &str) {
    all.stands(id, |standing| standing.last = Some(Last::only(what)));
}

/// Finds out which titles here it is about, and has them looked at.
pub(super) async fn take_in(state: &AppState, id: &str, message: Message) {
    let all = state.connections();
    let only = |what: &str| only(all, id, what);
    if message.is_test {
        return only("a test");
    }
    if message.has_begun {
        return only("something that has only begun");
    }
    if message.left > 0 {
        let left = message.left;
        warn!(
            id,
            left, "a program tells of too much at once to read it all"
        );
    }
    if message.told.is_empty() {
        return only(NO_FILE);
    }
    if message.is_deletion {
        // Some say so before they do it.
        sleep(GATHER).await;
    }
    let message = Arc::new(message);
    let look = find(state, id, &message).await;
    let Some((program, sought, numbers)) = look else {
        return;
    };
    let name = &program.name;
    if sought.here.is_empty() && !sought.outside.is_empty() {
        let near = sought.near.as_deref();
        return nowhere(all, id, &sought.outside, near, message.is_deletion);
    }
    if sought.here.is_empty() {
        info!(name, "it tells of no file or folder in a library here");
        return only(if sought.left_out {
            "something that is left out"
        } else if sought.whole {
            "a whole library"
        } else {
            // What it has may be the address of a page.
            NO_FILE
        });
    }
    if !sought.doubtful {
        learn(all, id, &sought);
    }
    // Whoever matches the file has to find this first.
    keep(state, id, numbers).await;

    let doubtful = sought.doubtful;
    // Nobody else can say what one brings that was set up by hand.
    let holds = |kind| {
        let mut all = sought.here.iter().filter(|_| program.is_by_hand());
        all.any(|one| one.spot.holds == kind)
    };
    let films = holds(LibraryType::Movies);
    let series = holds(LibraryType::Series);
    // If another place has it, nobody misses it here.
    let by = (!doubtful).then_some(id);
    let (titles, about) = news(&message, sought.here, by);
    all.stands(id, |standing| {
        standing.films |= films;
        standing.series |= series;
        if let Some(first) = about.first().or(titles.keys().next()) {
            let names: BTreeSet<_> = about.iter().map(Title::name).collect();
            standing.last = Some(Last {
                title: first.name(),
                more: names.len().saturating_sub(1),
                library: Some(first.library),
                ..Last::default()
            });
        }
    });
    for (title, news) in titles {
        debug!(name, ?title, "it changed something");
        if all.0.programs.arrivals.add(title.clone(), news) {
            tokio::spawn(see_to(state.clone(), title));
        }
    }
    if doubtful && !sought.names.is_empty() {
        // By then it is clear which of the two places is right.
        sleep(APPEARS).await;
        let mut look = look_for(state, id, &message, DISK).await;
        if let Some((_, sought, _)) = &look
            && sought.doubtful
        {
            learn(all, id, sought);
            look = look_for(state, id, &message, DISK).await;
        }
        // And so it is where the title lies that the numbers are of.
        if let Some((.., numbers)) = look {
            keep(state, id, numbers).await;
        }
    }
}

/// Keeps which title lies where.
async fn keep(state: &AppState, id: &str, numbers: Vec<(PathBuf, TitleIds)>) {
    let hints = MatchHints::new(state.postgres().pool().clone(), id);
    for (path, ids) in numbers {
        if let Err(error) = hints.hint(&path, &ids).await {
            warn!(%error, "cannot keep which title a file belongs to");
        }
    }
}

/// The program, where everything is, and which title lies where.
type Look = (Program, Sought, Vec<(PathBuf, TitleIds)>);

/// Looks where everything is, and waits for a while if nothing is there.
async fn find(
    state: &AppState,
    id: &str,
    message: &Arc<Message>,
) -> Option<Look> {
    let all = state.connections();
    let arrivals = &all.0.programs.arrivals;
    let until = Instant::now() + APPEARS;
    let mut seeking = None;
    loop {
        let look = look_for(state, id, message, patience(until)).await;
        let Some(look) = look else {
            only(all, id, "something on a disk that does not answer");
            return None;
        };
        let lost = &look.1.lost;
        if lost.is_empty() {
            return Some(look);
        }
        let busy = seeking.is_none() && arrivals.is_busy();
        let gone = message.is_deletion;
        if gone || busy || Instant::now() >= until {
            if !look.1.here.is_empty() {
                // It costs nothing to look at what has the same name.
                return Some(look);
            }
            nowhere(all, id, lost, look.1.near.as_deref(), gone);
            return None;
        }
        if seeking.is_none() {
            seeking = Some(arrivals.seek(id, lost)?);
        }
        sleep(GATHER).await;
    }
}

async fn look_for(
    state: &AppState,
    id: &str,
    message: &Arc<Message>,
    patience: Duration,
) -> Option<Look> {
    let all = state.connections();
    let program = all.now().programs.get(id).cloned()?;
    let libraries = libraries(state).await;
    let (known, message) = (program.folders.clone(), Arc::clone(message));
    let learned = all.standing(id).learned;
    let look = all.0.programs.arrivals.on_disk(patience, move || {
        let shelves = Shelves::of(&libraries);
        let mut sought = seek(&message, &known, &learned, &shelves);
        let lost = clearest(&sought.lost).or(clearest(&sought.outside));
        sought.near = lost.map(|path| match place(&known, path) {
            Place::Here(here) => without_links(&here),
            _ => without_links(path.as_ref()),
        });
        let numbers = if message.is_deletion {
            Vec::new()
        } else {
            numbers(&message, &sought)
        };
        (sought, numbers)
    });
    let Some((sought, numbers)) = look.await else {
        warn!(name = program.name, "cannot look where its files are here");
        return None;
    };
    Some((program, sought, numbers))
}

/// Keeps what folders are called here. What somebody entered stays as it is.
fn learn(all: &Connections, id: &str, sought: &Sought) {
    let Sought { names, wrong, .. } = sought;
    if names.is_empty() {
        return;
    }
    let learned = all.standing(id).learned;
    let mut kept = Folders::new();
    let saved = all.learn(|all| {
        let program = all.programs.get_mut(id).ok_or(ChangeError::Gone)?;
        let folders = &mut program.folders;
        folders.retain(|there, here| {
            !wrong.contains(there) || learned.get(there) != Some(here)
        });
        let old = folders.iter();
        let old =
            old.filter(|(there, here)| learned.get(*there) == Some(*here));
        let room = LEARNED.saturating_sub(old.count());
        let new = names.iter();
        let new = new.filter(|(there, _)| !folders.contains_key(*there));
        kept = new
            .take(room)
            .map(|(a, b)| (a.clone(), b.clone()))
            .collect();
        folders.extend(kept.clone());
        Ok(())
    });
    if let Err(error) = saved {
        warn!(%error, "cannot keep what the folders are called here");
        return;
    }
    for (there, here) in &kept {
        info!(id, there, here, "found out what a folder is called here");
    }
    all.stands(id, |standing| {
        standing.learned.retain(|there, _| !wrong.contains(there));
        standing.learned.extend(kept);
    });
}

/// The path that tells best which folder its title is in.
fn clearest(paths: &[String]) -> Option<&String> {
    let is_file = |path: &str| is_media_file_path(path.as_ref());
    paths.iter().max_by_key(|path| (is_file(path), path.len()))
}

/// Nobody has found what it tells of. Here, that would be `near`.
fn nowhere(
    all: &Connections,
    id: &str,
    lost: &[String],
    near: Option<&Path>,
    deleted: bool,
) {
    let program = all.now().programs.get(id).cloned();
    let Some((program, path)) = program.zip(clearest(lost)) else {
        return;
    };
    let (folder, title) = title_of(path).unwrap_or(("", path.as_str()));
    info!(
        name = program.name,
        folder, title, "nobody can find this here"
    );
    all.stands(id, |standing| {
        standing.last = Some(Last {
            lost: !deleted,
            path: near.map(Path::to_path_buf),
            ..Last::only(title)
        });
        let folders = &mut standing.folders;
        // Others are asked for their folders anyway.
        if program.is_by_hand()
            && !deleted
            && !folder.is_empty()
            && nearest(&program.folders, folder).is_none()
            && !folders.iter().any(|known| known == folder)
            && folders.len() < UNKNOWN
        {
            folders.push(folder.to_owned());
        }
    });
}

/// Has the scanner look at a title for as long as something is told of it, or
/// something is not there yet.
async fn see_to(state: AppState, title: Title) {
    let all = state.connections();
    let arrivals = &all.0.programs.arrivals;
    let mut awaited: Vec<Awaited> = Vec::new();
    let mut due = false;
    loop {
        sleep(GATHER).await;
        let Some(news) = arrivals.take(&title, awaited.is_empty()) else {
            return;
        };
        let quiet = news.is_empty();
        due |= news.now || !news.gone.is_empty();
        for one in news.awaited {
            one.join(&mut awaited);
        }
        let there = arrivals.there(&title, &awaited).await;
        let before = awaited.len();
        awaited.retain(|one| !there.contains(&one.path));
        let came = awaited.len() < before;
        due |= came;
        let now = Instant::now();
        let (never, still): (Vec<_>, _) =
            awaited.into_iter().partition(|one| one.until <= now);
        awaited = still;
        for Awaited {
            path, by, looked, ..
        } in never
        {
            due |= !looked;
            let Some(by) = by else { continue };
            info!(id = by, ?path, "it tells of something that is not here");
            let name = title.name();
            all.stands(&by, |standing| {
                let last = standing.last.as_mut();
                if let Some(last) = last.filter(|last| last.title == name) {
                    last.lost = true;
                }
            });
        }
        // Files that appear one after the other make one look as well.
        let more = came && quiet && !awaited.is_empty();
        if !due || more {
            continue;
        }
        due = false;
        for one in &mut awaited {
            one.looked = true;
        }
        if let Err(error) = look(&state, &title, &news.gone).await {
            // The regular scans go on, so it is only found later.
            warn!(%error, "a title that a program told of is not looked at");
        }
    }
}

async fn look(state: &AppState, title: &Title, gone: &[PathBuf]) -> Result<()> {
    let orchestrator = state.scan_control().orchestrator();
    if !gone.is_empty() {
        orchestrator.settle_deleted(title.library, gone).await?;
    }
    let arrivals = &state.connections().0.programs.arrivals;
    let path = title.path.clone();
    let is_there = arrivals.on_disk(DISK, move || path.exists()).await;
    let is_gone = is_there == Some(false);
    let command = LibraryActorCommand::FsEvents {
        root: LibraryRootsId(title.root),
        events: vec![event(title, is_gone)?],
        correlation_id: Some(Uuid::now_v7()),
    };
    let start = Instant::now();
    loop {
        let sent = orchestrator.command_library(title.library, command.clone());
        match sent.await {
            // It is being looked at already, but perhaps not at this file.
            Err(MediaError::ConcurrencyLimit(_))
                if start.elapsed() < LONGEST =>
            {
                sleep(GATHER).await;
            }
            done => return done,
        }
    }
}

/// What the scanner would hear from a disk that tells of changes. It looks at
/// all of the title then.
fn event(title: &Title, is_gone: bool) -> Result<FileSystemEvent> {
    Ok(FileSystemEvent {
        version: EVENT_VERSION,
        correlation_id: None,
        idempotency_key: format!("program:{}", Uuid::now_v7()),
        library_id: title.library,
        path_key: normalize_path(&title.path)?,
        fingerprint: None,
        path: title.path.clone(),
        old_path: None,
        kind: if is_gone {
            // What is gone counts as moved elsewhere.
            FileSystemEventKind::Moved
        } else {
            FileSystemEventKind::Created
        },
        occurred_at: Utc::now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::types::{Library, library::LibraryLikeMut};
    use serde_json::{Value, json};
    use std::fs;
    use tempfile::TempDir;

    /// Two libraries with films and one with series.
    struct Disk {
        folder: PathBuf,
        shelves: Shelves,
        _disk: TempDir,
    }

    impl Disk {
        fn new() -> Self {
            let disk = tempfile::tempdir().unwrap();
            let folder = disk.path().canonicalize().unwrap();
            let library = |name: &str, kind| {
                let folder = folder.join(name);
                fs::create_dir(&folder).unwrap();
                Library::new(name.into(), kind, vec![folder])
            };
            let libraries = [
                library("films", LibraryType::Movies),
                library("uhd", LibraryType::Movies),
                library("series", LibraryType::Series),
            ];
            Self {
                shelves: Shelves::of(&libraries),
                folder,
                _disk: disk,
            }
        }

        fn at(&self, path: &str) -> String {
            self.folder.join(path).to_str().unwrap().to_owned()
        }

        fn put(&self, path: &str) {
            let path = self.folder.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        }

        /// What `/movies` and `/tv` are called here.
        fn known(&self) -> Folders {
            folders(&[
                ("/movies", &self.at("films")),
                ("/tv", &self.at("series")),
            ])
        }

        fn seek(
            &self,
            told: &Value,
            known: &Folders,
            learned: &Folders,
        ) -> Sought {
            seek(&message(told), known, learned, &self.shelves)
        }

        /// The places that a message tells of, with `-` before those where
        /// nothing is.
        fn places(&self, sought: &Sought) -> Vec<String> {
            let places = sought.here.iter().map(|one| {
                let mark = if one.is_there() { "" } else { "-" };
                let path = one.spot.path.strip_prefix(&self.folder).unwrap();
                format!("{mark}{}", path.display())
            });
            places.collect()
        }

        /// The number at TMDB that every place gets.
        fn numbers(
            &self,
            told: &Value,
            known: &Folders,
            learned: &Folders,
        ) -> Vec<(String, i64)> {
            let sought = self.seek(told, known, learned);
            let all = numbers(&message(told), &sought).into_iter();
            let all = all.map(|(path, ids)| {
                let path = path.strip_prefix(&self.folder).unwrap();
                (path.to_str().unwrap().to_owned(), ids.tmdb.unwrap())
            });
            all.collect()
        }
    }

    fn message(told: &Value) -> Message {
        Message::read(None, told.to_string().as_bytes()).unwrap()
    }

    fn folders(all: &[(&str, &str)]) -> Folders {
        let all = all.iter().map(|(a, b)| ((*a).into(), (*b).into()));
        all.collect()
    }

    #[test]
    fn a_message_shows_what_folders_are_called_here() {
        let disk = Disk::new();
        disk.put("films/Heat (1995)/heat.mkv");
        disk.put("series/Dark/Season 1/Dark S01E01.mkv");
        disk.put("series/Dark/Season 1/Dark S01E02.mkv");
        let none = Folders::new();
        let names = |told: &Value| {
            let sought = disk.seek(told, &none, &none);
            assert!(!sought.doubtful && sought.lost.is_empty(), "{told}");
            (sought.names.clone(), disk.places(&sought).len())
        };
        let films = folders(&[("/movies", &disk.at("films"))]);
        let folder = "/movies/Heat (1995)";
        let file = "/movies/Heat (1995)/heat.mkv";
        for (told, places) in [
            (json!({"path": file}), 1),
            (json!({"folder": folder, "file": file}), 2),
            (json!({"folder": folder, "root": {"path": "/movies"}}), 1),
            // It came from there, or it was downloaded to there.
            (json!({"path": file, "from": "/x/Heat (1995)/heat.mkv"}), 1),
            (
                json!({"a": file, "b": "/downloads/Heat (1995)/heat.mkv"}),
                1,
            ),
        ] {
            assert_eq!(names(&told), (films.clone(), places), "{told}");
        }
        // Nobody knows which of the two it is, but there is a film.
        let two = json!({"a": file, "b": "/other/Heat (1995)/heat.mkv"});
        assert_eq!(names(&two), (none.clone(), 1));
        // This one is no folder of a library, but it is clear what it means.
        let source = "/downloads/Heat (1995)/heat.mkv";
        let source = json!({"path": source, "tmdb": 949});
        assert_eq!(names(&source), (none.clone(), 1));
        let heat = ("films/Heat (1995)/heat.mkv".to_owned(), 949);
        assert_eq!(disk.numbers(&source, &none, &none), [heat]);

        let both = json!({"files": [
            "/data/a/Heat (1995)/heat.mkv",
            "/data/b/Dark/Season 1/Dark S01E01.mkv",
            "/data/b/Dark/Season 1/Dark S01E02.mkv",
        ]});
        let series = disk.at("series");
        let expected = [("/data/a", &*disk.at("films")), ("/data/b", &series)];
        assert_eq!(names(&both), (folders(&expected), 3));
        // The same folder there would be two folders here.
        let one = json!({"files": [
            "/data/Heat (1995)/heat.mkv",
            "/data/Dark/Season 1/Dark S01E01.mkv",
        ]});
        assert_eq!(names(&one), (none, 2));
    }

    #[test]
    fn only_what_nobody_finds_is_lost() {
        let disk = Disk::new();
        let none = Folders::new();
        let lost = |told: Value| disk.seek(&told, &none, &none).lost;
        let path = "/movies/X/x.mkv";
        assert_eq!(lost(json!({"path": path})), [path]);
        // Nobody misses what may be the address of a page, or is no longer
        // there.
        assert!(lost(json!({"url": "/movies/X"})).is_empty());
        let moved = json!({"from": path, "to": disk.at("films/X/x.mkv")});
        assert!(lost(moved).is_empty());
        // One path that counts is enough.
        let same = json!({"a": disk.at("films/New/n.mkv"), "b": path});
        let sought = disk.seek(&same, &none, &none);
        assert_eq!(disk.places(&sought), ["-films/New/n.mkv"]);
        assert!(sought.lost.is_empty() && sought.names.is_empty());

        // Somebody left it out, or it is all of a library.
        let known = folders(&[("/movies", ""), ("/tv", &disk.at("series"))]);
        let sought = disk.seek(&json!({"path": path}), &known, &none);
        assert!(sought.left_out && sought.lost.is_empty());
        for learned in [&none, &known] {
            let sought = disk.seek(&json!({"path": "/tv/"}), &known, learned);
            assert!(sought.whole && sought.here.is_empty());
            assert!(sought.lost.is_empty());
        }
    }

    #[test]
    fn a_title_in_another_folder_is_looked_for_as_well() {
        let disk = Disk::new();
        let (film, episode) = ("A (2020)/a.mkv", "B/Season 1/B S01E01.mkv");
        disk.put(&format!("films/{film}"));
        disk.put(&format!("series/{episode}"));
        let known = folders(&[("/data/films", &disk.at("films"))]);
        let seek = |other: &str| {
            let told = json!([format!("/data/films/{film}"), other]);
            disk.seek(&told, &known, &known)
        };
        let films = format!("films/{film}");
        let sought = seek(&format!("/data/series/{episode}"));
        let series = format!("series/{episode}");
        assert_eq!(disk.places(&sought), [&*films, &series]);
        let expected = folders(&[("/data/series", &disk.at("series"))]);
        assert_eq!(sought.names, expected);
        // Nobody misses it if it is not here.
        let sought = seek("/data/series/C/Season 1/C S01E01.mkv");
        assert_eq!(disk.places(&sought), [&*films]);
        assert!(sought.lost.is_empty() && !sought.doubtful);
        // These are where the film came from.
        for source in [
            format!("/x/{film}"),
            "/x/y/a.mkv".to_owned(),
            format!("/downloads/{episode}"),
        ] {
            let sought = seek(&source);
            assert_eq!(disk.places(&sought), [&*films], "{source}");
            assert!(sought.names.is_empty() && !sought.doubtful);
        }

        // Somebody left out where it came from, and not where it is now.
        let known = folders(&[("/downloads", "")]);
        let new = format!("/anime/{episode}");
        for told in [
            json!({"from": format!("/downloads/{episode}"), "to": new}),
            json!([format!("/downloads/{episode}"), new]),
        ] {
            let sought = disk.seek(&told, &known, &Folders::new());
            assert_eq!(disk.places(&sought), [&*series], "{told}");
            let expected = folders(&[("/anime", &disk.at("series"))]);
            assert_eq!(sought.names, expected);
        }
        let told = json!(["/downloads/C/c.mkv", "/anime/C/c.mkv"]);
        let sought = disk.seek(&told, &known, &Folders::new());
        assert_eq!(sought.lost, ["/anime/C/c.mkv"]);
    }

    #[test]
    fn of_two_places_that_fit_both_are_looked_at_and_none_is_kept() {
        let disk = Disk::new();
        disk.put("films/Heat (1995)/hd.mkv");
        disk.put("uhd/Heat (1995)/uhd.mkv");
        let none = Folders::new();
        let folder = json!({"path": "/movies/Heat (1995)", "tmdb": 949});
        let sought = disk.seek(&folder, &none, &none);
        let both = ["films/Heat (1995)", "uhd/Heat (1995)"];
        assert_eq!(disk.places(&sought), both);
        // Waiting would not make it any clearer.
        assert!(sought.names.is_empty() && sought.lost.is_empty());
        assert_eq!(disk.numbers(&folder, &none, &none), []);

        // Its file is only in one of them.
        let file = "/movies/Heat (1995)/uhd.mkv";
        let more = json!({"folder": "/movies/Heat (1995)", "file": file});
        let sought = disk.seek(&more, &none, &none);
        assert_eq!(sought.names, folders(&[("/movies", &disk.at("uhd"))]));
        assert_eq!(disk.places(&sought).len(), 2);

        // One of two titles is clear, and the other one is in both.
        disk.put("films/Ronin/ronin.mkv");
        let two = json!([
            {"path": "/films/Ronin/ronin.mkv", "tmdb": 8195},
            {"path": "/movies/Heat (1995)", "tmdb": 949},
        ]);
        let sought = disk.seek(&two, &none, &none);
        assert_eq!(sought.names, folders(&[("/films", &disk.at("films"))]));
        assert_eq!(
            disk.places(&sought),
            ["films/Ronin/ronin.mkv", both[0], both[1]]
        );
        let ronin = ("films/Ronin/ronin.mkv".to_owned(), 8195);
        assert_eq!(disk.numbers(&two, &none, &none), [ronin]);
    }

    #[test]
    fn a_file_that_is_late_tells_more_than_its_folder() {
        let disk = Disk::new();
        // Another version of the film is here already.
        disk.put("uhd/Heat (1995)/uhd.mkv");
        let none = Folders::new();
        let file = "/movies/Heat (1995)/hd.mkv";
        let told = json!({
            "folder": "/movies/Heat (1995)", "file": file, "tmdb": 949,
        });
        let sought = disk.seek(&told, &none, &none);
        assert_eq!(sought.lost, [file]);
        assert!(sought.names.is_empty());
        // If it never comes, that is what there is to look at.
        assert_eq!(disk.places(&sought), ["uhd/Heat (1995)"]);
        assert_eq!(disk.numbers(&told, &none, &none), []);

        disk.put("films/Heat (1995)/hd.mkv");
        let sought = disk.seek(&told, &none, &none);
        assert!(sought.lost.is_empty());
        assert_eq!(sought.names, folders(&[("/movies", &disk.at("films"))]));
        let expected = [("films/Heat (1995)/hd.mkv".to_owned(), 949)];
        assert_eq!(disk.numbers(&told, &none, &none), expected);
    }

    #[test]
    fn a_wrong_lesson_does_not_last_and_what_somebody_entered_does() {
        let disk = Disk::new();
        disk.put("uhd/Heat (1995)/heat.mkv");
        let known = folders(&[("/movies", &disk.at("films"))]);
        let none = Folders::new();
        let told = json!({"path": "/movies/Heat (1995)/heat.mkv"});
        let here = "-films/Heat (1995)/heat.mkv";

        // It may also be late, so both are looked at.
        let sought = disk.seek(&told, &known, &known);
        assert_eq!(disk.places(&sought), [here, "uhd/Heat (1995)/heat.mkv"]);
        assert!(sought.doubtful);
        assert_eq!(sought.names, folders(&[("/movies", &disk.at("uhd"))]));
        assert_eq!(sought.wrong, ["/movies"]);
        // There is no such library any more.
        let old = folders(&[("/movies", &disk.at("old"))]);
        let sought = disk.seek(&told, &old, &old);
        assert_eq!(disk.places(&sought), ["uhd/Heat (1995)/heat.mkv"]);
        assert!(!sought.doubtful && sought.wrong == ["/movies"]);

        // Somebody entered it.
        let sought = disk.seek(&told, &known, &none);
        assert_eq!(disk.places(&sought), [here]);
        assert!(sought.names.is_empty() && !sought.doubtful);
        let sought = disk.seek(&told, &old, &none);
        assert!(sought.here.is_empty() && sought.names.is_empty());
        assert_eq!(sought.outside, ["/movies/Heat (1995)/heat.mkv"]);

        // Some programs only name the folder. Another version can have the
        // same one, so that it is worth a look and teaches nothing.
        disk.put("uhd/Alien (1979)/alien.mkv");
        let folder = json!({"path": "/movies/Alien (1979)"});
        let sought = disk.seek(&folder, &known, &known);
        let places = ["-films/Alien (1979)", "uhd/Alien (1979)"];
        assert_eq!(disk.places(&sought), places);
        assert!(sought.doubtful);
        assert!(sought.names.is_empty() && sought.wrong.is_empty());
        let sought = disk.seek(&folder, &known, &none);
        assert_eq!(disk.places(&sought), places[..1]);
        assert!(sought.names.is_empty() && !sought.doubtful);
        // Until it is clear, the film that is there gets no number, wherever
        // that stands.
        let expected = [("films/Alien (1979)".to_owned(), 348)];
        for number in [
            json!({"path": "/movies/Alien (1979)", "tmdb": 348}),
            json!({
                "movie": {"tmdb": 348},
                "folder": {"path": "/movies/Alien (1979)"},
            }),
        ] {
            assert_eq!(disk.numbers(&number, &known, &known), expected);
        }
        // This one names the file, and that is in neither of them.
        let file = "/movies/Alien (1979)/new.mkv";
        let both = json!({"folder": "/movies/Alien (1979)", "file": file});
        let sought = disk.seek(&both, &known, &known);
        assert!(sought.names.is_empty() && !sought.doubtful);
        assert_eq!(disk.places(&sought).len(), 2);

        // Its folder is there, so only the file is late.
        disk.put("films/Heat (1995)/old.mkv");
        assert!(!disk.seek(&told, &known, &known).doubtful);
        // It was deleted, so another one with the same name is no answer.
        let gone = "/movies/Ronin/r.mkv";
        disk.put("uhd/Ronin/r.mkv");
        let gone = json!({"event": "deleted", "path": gone});
        let sought = disk.seek(&gone, &known, &known);
        assert_eq!(disk.places(&sought), ["-films/Ronin/r.mkv"]);
        assert!(disk.seek(&gone, &none, &none).names.is_empty());
    }

    #[test]
    fn only_what_is_gone_and_not_replaced_is_gone_for_good() {
        let disk = Disk::new();
        disk.put("films/Heat/new.mkv");
        disk.put("series/Dark/Season 1/e1.mkv");
        let gone = |told: Value| {
            let sought = disk.seek(&told, &disk.known(), &Folders::new());
            assert!(!sought.here.is_empty(), "{told}");
            gone_for_good(&message(&told), &sought.here)
        };
        let old = "/movies/Heat/old.mkv";
        let (folder, file) = ("/movies/Ronin", "/movies/Ronin/ronin.mkv");
        for told in [
            json!({"event": "deleted", "path": old}),
            json!({"event": "deleted", "path": folder}),
            json!({"event": "deleted", "path": folder, "files": [file]}),
            json!({"path": folder, "deletedFiles": [file]}),
            json!({"folder": "/movies/Heat", "deletedFiles": [old]}),
            json!({
                "event": "removed", "series": {"path": "/tv/Dark"},
                "file": "/tv/Dark/Season 1/e2.mkv",
            }),
        ] {
            assert!(gone(told.clone()), "{told}");
        }

        let (new, late) = ("/movies/Heat/new.mkv", "/movies/Heat/late.mkv");
        for told in [
            json!({"event": "changed", "path": old}),
            // It is still there.
            json!({"event": "deleted", "path": new}),
            // Something took its place, or will do so.
            json!({"event": "deleted", "old": old, "file": new}),
            json!({"path": new, "deletedFiles": [old]}),
            json!({"path": late, "deletedFiles": [old]}),
            json!({"event": "deleted", "path": old, "reason": "upgrade"}),
            // It may be on a disk that is off.
            json!({"event": "deleted", "path": old, "reason": "missing"}),
        ] {
            assert!(!gone(told.clone()), "{told}");
        }
    }

    #[test]
    fn a_recycle_bin_in_a_library_is_no_title() {
        let disk = Disk::new();
        disk.put("films/Heat/heat.mkv");
        for bin in [".recycle", "#recycle"] {
            disk.put(&format!("films/{bin}/Heat/dvd.mkv"));
            let old = json!({
                "path": "/movies/Heat/dvd.mkv",
                "recycleBinPath": format!("/movies/{bin}/Heat/dvd.mkv"),
            });
            let new = json!({"path": "/movies/Heat/heat.mkv"});
            let told = json!({"file": new, "deletedFiles": [old]});
            for known in [disk.known(), Folders::new()] {
                let sought = disk.seek(&told, &known, &known);
                let mut places = disk.places(&sought);
                places.sort();
                let both = ["-films/Heat/dvd.mkv", "films/Heat/heat.mkv"];
                assert_eq!(places, both);
            }
        }
    }

    #[test]
    fn only_what_may_still_come_is_waited_for() {
        let disk = Disk::new();
        disk.put("films/Heat/other.mkv");
        let waits = |told: Value| {
            let here = disk.seek(&told, &disk.known(), &Folders::new()).here;
            let (titles, _) = news(&message(&told), here, Some("a"));
            let mut titles = titles.into_values();
            let news = titles.next().unwrap();
            assert!(titles.next().is_none() && news.gone.is_empty(), "{told}");
            (news.now, news.awaited.len())
        };
        let (old, late) = ("/movies/Heat/old.mkv", "/movies/Heat/late.mkv");
        // The program deletes it for a better one, and tells of that one
        // later.
        for reason in ["upgrade", "replaced"] {
            let file = json!({"path": old, "reason": reason});
            let told = json!({"event": "MovieFileDelete", "file": file});
            assert_eq!(waits(told), (true, 0), "{reason}");
        }
        // Now it does, and a share may still be behind.
        let download = json!({
            "event": "Download", "isUpgrade": true, "file": {"path": late},
            "deletedFiles": [{"path": old}],
        });
        assert_eq!(waits(download), (true, 1));
        assert_eq!(waits(json!({"path": late})), (false, 1));
        // What it was copied from is gone. That is no deletion here.
        let copied = json!({
            "event": "imported", "path": late, "tmdb": 949,
            "deletedSource": "/downloads/late.mkv",
        });
        assert!(!message(&copied).is_deletion);
        assert_eq!(waits(copied), (false, 1));
    }

    #[test]
    fn numbers_get_to_where_the_title_is() {
        let disk = Disk::new();
        disk.put("films/Heat/heat.mkv");
        disk.put("films/Both/one.mkv");
        disk.put("films/Both/two.mkv");
        disk.put("films/alone.mkv");
        disk.put("films/4k/beside.mkv");
        disk.put("films/4k/Alien/alien.mkv");
        disk.put("series/Dark/Season 1/e1.mkv");
        let at =
            |told: Value| disk.numbers(&told, &disk.known(), &Folders::new());
        let heat = "/movies/Heat/heat.mkv";
        let heat_here = "films/Heat/heat.mkv";
        for (path, expected) in [
            // Another film can get into its folder later.
            (heat, heat_here),
            ("/movies/Heat", "films/Heat"),
            // It is not there yet.
            ("/movies/Ronin/ronin.mkv", "films/Ronin/ronin.mkv"),
            ("/movies/alone.mkv", "films/alone.mkv"),
            ("/movies/Both/one.mkv", "films/Both/one.mkv"),
            ("/movies/4k/beside.mkv", "films/4k/beside.mkv"),
            ("/tv/Dark", "series/Dark"),
        ] {
            let told = json!({"path": path, "tmdb": 949});
            assert_eq!(at(told), [(expected.to_owned(), 949)], "{path}");
            // They stand elsewhere, and there is only one title.
            let apart = json!({"a": {"tmdb": 949}, "b": {"path": path}});
            assert_eq!(at(apart), [(expected.to_owned(), 949)], "{path}");
        }
        // Beside these, they may be those of an episode or a season.
        for path in ["/tv/Dark/Season 1/e1.mkv", "/tv/Dark/Season 1"] {
            assert_eq!(at(json!({"path": path, "tmdb": 1})), [], "{path}");
        }

        // Nobody knows which of the two it is, unless each has its own.
        for number in [json!({"x": {"tmdb": 949}}), json!({"tmdb": 949})] {
            let mut two = number;
            two["files"] = json!([heat, "/movies/Ronin"]);
            assert_eq!(at(two), []);
        }
        let files = json!([heat, "/movies/Heat/late.mkv"]);
        let one = json!([
            {"tmdb": 949, "files": files}, {"tmdb": 5, "path": "/movies/A"},
        ]);
        let expected = [
            ("films/A", 5),
            (heat_here, 949),
            ("films/Heat/late.mkv", 949),
        ];
        assert_eq!(at(one), expected.map(|(path, id)| (path.to_owned(), id)));
        let each = json!([
            {"path": heat, "ids": {"tmdb": 949}},
            {"path": "/movies/Ronin", "tmdb": 8195},
        ]);
        let both = [(heat_here, 949), ("films/Ronin", 8195)];
        assert_eq!(at(each), both.map(|(path, id)| (path.to_owned(), id)));
        let two = |one: &str, other: &str| {
            at(json!([{"path": one, "tmdb": 1}, {"path": other, "tmdb": 2}]))
        };
        assert_eq!(two(heat, heat), []);
        assert_eq!(two("/movies/Heat", "/movies/Heat/"), []);
        // That of the file is closer.
        assert_eq!(two(heat, "/movies/Heat"), [(heat_here.to_owned(), 1)]);
        let from = json!({"tmdb": 5, "from": "/movies/A/a.mkv", "to": heat});
        assert_eq!(at(from), [(heat_here.to_owned(), 5)]);

        // A folder around a title may have many others in it.
        let within = |root: &str, path: &str| {
            at(json!({"rootFolderPath": root, "path": path, "tmdbId": 949}))
        };
        for path in ["4k/Heat", "4k/Heat/heat.mkv"] {
            let inner = [(format!("films/{path}"), 949)];
            let path = format!("/movies/{path}");
            assert_eq!(within("/movies/4k", &path), inner, "{path}");
        }
        assert_eq!(within("/tv/kids", "/tv/kids/Dark"), []);
        let season = json!({
            "series": "/tv/Dark", "path": "/tv/Dark/Season 1", "tmdb": 949,
        });
        assert_eq!(at(season), [("series/Dark".to_owned(), 949)]);
        // Two that are beside each other there are not the same film.
        let two = ["/movies/4k/Heat/heat.mkv", "/movies/4k/Ronin/ronin.mkv"];
        assert_eq!(at(json!({"tmdb": 949, "files": two})), []);
        let other = json!({
            "library": "/movies/4k", "tmdb": 949, "file": "/scratch/heat.mkv",
        });
        assert_eq!(at(other), []);
        // Those beside the library are of the title in it, also if nobody
        // knew before what the library is called here.
        let library = json!({
            "tmdb": 949, "library": "/movies", "file": {"path": heat},
        });
        let expected = [(heat_here.to_owned(), 949)];
        assert_eq!(at(library.clone()), expected);
        let none = Folders::new();
        assert_eq!(disk.numbers(&library, &none, &none), expected);
        let alone = json!({
            "event": "finished", "library": "/movies",
            "download": {"file": "/movies/Dune (2021).mkv", "tmdb": 841},
        });
        let dune = [("films/Dune (2021).mkv".to_owned(), 841)];
        assert_eq!(at(alone), dune);
        // There is no name for a drive as a whole, and still only one place.
        let drive = json!({"path": r"M:\Heat\heat.mkv", "tmdb": 949});
        assert_eq!(disk.numbers(&drive, &none, &none), expected);
    }

    #[test]
    fn a_title_that_is_left_out_keeps_its_number() {
        let disk = Disk::new();
        let mut known = disk.known();
        known.insert("/movies-4k".into(), String::new());
        known.insert("/downloads".into(), String::new());
        known.insert("/old".into(), disk.at("nowhere"));
        let at = |told: Value| disk.numbers(&told, &known, &Folders::new());
        let (left, here) = ("/A (2020)/a.mkv", "/movies/B (2021)/b.mkv");
        for around in ["/movies-4k", "/old"] {
            let left = format!("{around}{left}");
            let one = json!({"tmdb": 1, "files": [left, here]});
            assert_eq!(at(one), [], "{around}");
            let two = json!([
                {"movie": {"tmdb": 1}, "file": {"path": left}},
                {"movie": {"tmdb": 0}, "file": {"path": here}},
            ]);
            assert_eq!(at(two), [], "{around}");
            // Each has its own.
            let each = json!([
                {"path": left, "tmdb": 1}, {"path": here, "tmdb": 2},
            ]);
            let expected = [("films/B (2021)/b.mkv".to_owned(), 2)];
            assert_eq!(at(each), expected, "{around}");
        }
        // Nobody has said yet where this one is.
        for other in [
            "/anime/A (2020)/a.mkv",
            "/movies-4k/A Complete Unknown (2024)/a.mkv",
        ] {
            let told = json!({"tmdb": 1, "files": [other, here]});
            assert_eq!(at(told), [], "{other}");
        }
        // These are the same title, or where it came from.
        let expected = [("films/B (2021)/b.mkv".to_owned(), 1)];
        for same in ["/movies-4k/B (2021)/b.mkv", "/downloads/B.2021/b.mkv"] {
            let told = json!({"tmdb": 1, "files": [same, here]});
            assert_eq!(at(told), expected, "{same}");
        }
        // Whatever the message calls it, the title was only worked on there.
        for work in ["/movies-4k/B.2021/b.mkv", "/work/17/b.mkv"] {
            let told = json!({"scratch": work, "output": here, "tmdb": 1});
            assert_eq!(at(told), expected, "{work}");
        }
    }

    #[test]
    fn only_so_many_names_are_learned() {
        let home = tempfile::tempdir().unwrap();
        let hash = format!("sha256:{}", "0".repeat(64));
        let text = format!(
            "[programs.a]\nname = \"Script\"\nhash = \"{hash}\"\n\
             folders = {{ \"/movies\" = \"/mnt/films\" }}\n"
        );
        fs::write(home.path().join("connections.toml"), text).unwrap();
        let all = Connections::open(home.path());
        let shows = |there: &str, wrong: &[&str]| {
            let sought = Sought {
                names: folders(&[(there, "/mnt/films")]),
                wrong: wrong.iter().map(|one| (*one).to_owned()).collect(),
                ..Sought::default()
            };
            learn(&all, "a", &sought);
            all.now().programs["a"].folders.clone()
        };
        // It works in another folder each time.
        for number in 0..LEARNED {
            shows(&format!("/work/{number}"), &[]);
        }
        let known = shows("/work/more", &[]);
        assert_eq!(known.len(), LEARNED + 1, "somebody has entered one");
        assert!(!known.contains_key("/work/more"));
        // One that is wrong makes room for another one.
        let known = shows("/work/more", &["/work/0", "/movies"]);
        assert_eq!(known.len(), LEARNED + 1);
        assert!(known.contains_key("/work/more"));
        assert!(!known.contains_key("/work/0"));
        assert!(known.contains_key("/movies"), "that is no lesson");
    }

    #[tokio::test]
    async fn a_disk_that_was_asleep_is_waited_for() {
        let all = Arrivals::default();
        let many = u32::try_from(LOOKS).unwrap();
        let looks = Arc::clone(&all.looks);
        let asleep = looks.acquire_many_owned(many).await.unwrap();
        let moment = Duration::from_millis(50);
        assert_eq!(all.on_disk(moment, || 1).await, None);
        let wakes = async move {
            sleep(moment).await;
            drop(asleep);
        };
        // Whoever waits for a file has time until then.
        let until = Instant::now() + APPEARS;
        let (found, ()) =
            tokio::join!(all.on_disk(patience(until), || 1), wakes);
        assert_eq!(found, Some(1));
        assert!(patience(until) > DISK);
        assert_eq!(patience(Instant::now()), DISK);
    }

    #[tokio::test]
    async fn the_disk_is_asked_once_about_what_is_not_there() {
        let disk = Disk::new();
        let asks = |title: &str| {
            let files = (0..100).map(|one| format!("/tv/{title}/{one}.mkv"));
            let message = message(&json!(files.collect::<Vec<_>>()));
            let (known, none) = (disk.known(), Folders::new());
            let (shelves, mut answers) = (&disk.shelves, Answers::default());
            let (sought, _) =
                as_known(&message, &known, &none, shelves, &mut answers);
            assert_eq!(sought.here.len(), 100);
            answers.0.len()
        };
        assert_eq!(asks("New"), 1);
        disk.put("series/Dark/1.mkv");
        assert_eq!(asks("Dark"), 101);

        // The same goes for whoever waits for them.
        let all = Arrivals::default();
        let title = Title {
            library: LibraryId::new(),
            root: 0,
            path: disk.folder.join("series/Dark"),
        };
        let awaits = |name: &str| Awaited {
            path: title.path.join(name),
            until: Instant::now(),
            by: None,
            looked: false,
        };
        let awaited = [awaits("1.mkv"), awaits("200.mkv")];
        let there = all.there(&title, &awaited).await;
        assert_eq!(there, [awaited[0].path.clone()]);
    }

    #[test]
    fn the_last_message_says_how_long_a_file_is_waited_for() {
        let now = Instant::now();
        let mut all = Vec::new();
        for (path, seconds) in [("/a", 5), ("/b", 7), ("/a", 60), ("/a", 9)] {
            let one = Awaited {
                path: path.into(),
                until: now + Duration::from_secs(seconds),
                by: None,
                looked: false,
            };
            one.join(&mut all);
        }
        let all = all.iter().map(|one| (&*one.path, one.until - now));
        let expected = [("/a", 60), ("/b", 7)].map(|(path, seconds)| {
            (Path::new(path), Duration::from_secs(seconds))
        });
        assert_eq!(all.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn one_message_waits_for_what_nobody_finds() {
        let all = Arrivals::default();
        let paths = |paths: &[&str]| -> Vec<String> {
            paths.iter().map(|path| (*path).to_owned()).collect()
        };
        let first = all.seek("a", &paths(&["/x", "/y"]));
        assert!(first.is_some());
        assert!(all.seek("a", &paths(&["/y"])).is_none());
        assert!(all.seek("b", &paths(&["/y"])).is_some());
        assert!(all.seek("a", &paths(&["/y", "/z"])).is_some());
        drop(first);
        assert!(all.seek("a", &paths(&["/y"])).is_some());

        let many: Vec<_> = (0..SOUGHT).map(|n| format!("/{n}")).collect();
        let first = all.seek("a", &many);
        assert!(all.is_busy());
        drop(first);
        assert!(!all.is_busy());
    }
}
