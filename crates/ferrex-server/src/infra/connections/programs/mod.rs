//! Programs that put films and series into the library.
//!
//! Each of them can tell this server what it does, at an address with a key
//! of its own. It does not matter which program it is, or what its messages
//! look like: they only have to name a folder or a file. The scanner then
//! looks at the folder of that one title, long before it would come by
//! itself.
//!
//! Many programs share an interface through which others can have them send
//! such messages. For those, an address and a key are enough. The server
//! works out what their folders are called here, and sees to it that the
//! messages go on. For all others, somebody enters by hand where to send
//! them, and the messages show what the folders are called.

mod api;
mod arrivals;
mod folders;
mod message;
pub mod watch;

use super::{
    ChangeError, Connections, described,
    file::{Entries, Entry},
    keys, lock,
    reach::{self, Failure},
};
use crate::infra::{
    address, app_state::AppState, errors::AppResult, folders::LibraryFolders,
    log::hide, needs::Found,
};
use api::{Api, HOOK, Lists, Title, Untold, goes_by};
use arrivals::Arrivals;
use axum::body::Bytes;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use ferrex_console::{
    connections::{
        self as shared, EVENTS, Folder, Heard, Part, REACH, Sight,
        WantedProgram,
    },
    health::Weight,
    libraries::Kind,
};
use ferrex_core::{
    database::repositories::match_hints::{MatchHints, TitleIds},
    domain::{
        content_access::AuthorizedCorpus,
        scan::orchestration::scan_cursor::{as_it_lies, normalize_path},
        server_changes::{Change, Target},
    },
    types::{Library, LibraryId, library::LibraryType},
};
use folders::{Folders, Place, Shelves, place};
use message::Message;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket, sync::Notify, task::spawn_blocking, time::timeout,
};
use tracing::warn;
use url::{Host, Url};

/// A program that is restarted or updated is back within this time.
const PATIENCE: TimeDelta = TimeDelta::minutes(10);
/// A disk that takes longer to say what lies on it does not help.
const DISK: Duration = Duration::from_secs(8);
/// Nobody waits longer than this for the titles of a large library. Its
/// folders are found later then.
const TITLES: Duration = Duration::from_secs(8);
/// The same goes for all places together where a program looks for this
/// server, and for a single one of them.
const PLACES: Duration = Duration::from_secs(16);
const PLACE: Duration = Duration::from_secs(8);
/// Even a small machine gets through in this time if there is a way.
const LEAST: Duration = Duration::from_secs(2);
/// After this time, everything that a program knows is read again.
const DAY: Duration = Duration::from_secs(24 * 3_600);
const HOUR: Duration = Duration::from_secs(3_600);
/// What somebody has to enter if it is wrong or nobody knows it.
const WHERE: &str = "Enter where the program finds Ferrex, such as \
    http://192.168.1.5:3000";
/// An address that belongs to no machine. The way there leads out of here.
const ELSEWHERE: &str = "http://192.0.2.1";
/// Somebody copied the address from a browser that runs beside the program.
const AT_HOME: &str = "The program does not answer there. For Ferrex, \
    localhost is only its own machine or container. If the program runs \
    elsewhere, enter the address that other devices use, such as \
    http://192.168.1.5:8080, or its container's name, as in \
    http://film-finder:8080";

/// One of the programs, as the file has it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// What people call it.
    pub name: String,
    /// Where it is. If that is missing, somebody has it send messages here by
    /// hand.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// The key that opens it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Where it finds this server. The server works it out if it is missing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reach: String,
    /// The hash of the key that it comes here with.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// What its folders are called here.
    #[serde(default, skip_serializing_if = "Folders::is_empty")]
    pub folders: Folders,
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Program")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Program {
    /// Whether somebody enters in the program itself where to send messages.
    pub fn is_by_hand(&self) -> bool {
        self.address.is_empty()
    }

    fn webhook(&self) -> Webhook {
        Webhook {
            reach: self.reach.clone(),
            hash: self.hash.clone(),
        }
    }
}

impl Entry for Program {
    const GROUP: &'static str = "programs";

    fn check(&self) -> Result<(), String> {
        super::check_name(&self.name)?;
        if !self.address.is_empty() || !self.key.is_empty() {
            reach::web_address(&self.address)?;
            if self.key.is_empty()
                || !self.key.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err("Its key has to be letters and digits. It is in \
                            the settings of the program, often under General"
                    .into());
            }
        } else if self.hash.is_empty() {
            return Err("It needs the `address` and the `key` of the \
                        program, or the `hash` of the key that it sends"
                .into());
        }
        if !self.reach.is_empty() {
            reach::web_address(&self.reach)?;
        }
        if !self.hash.is_empty() {
            keys::check_hash(&self.hash)?;
        }
        let wrong =
            |here: &str| !here.is_empty() && !Path::new(here).is_absolute();
        match self.folders.iter().find(|(_, here)| wrong(here)) {
            Some((there, _)) => Err(format!(
                "What {there} is called here has to be a whole path, such as \
                 /mnt/films"
            )),
            None => Ok(()),
        }
    }

    fn called(&self) -> String {
        self.name.clone()
    }

    fn target(&self, id: &str) -> Target {
        Target::connection(id, &self.name)
    }

    fn values(&self) -> Value {
        json!({
            "name": self.name,
            "address": (!self.is_by_hand()).then(|| hide(&self.address)),
            "finds_us_at": hide(&self.reach),
        })
    }

    fn secrets_in(&self, after: &Self) -> Vec<(&'static str, bool)> {
        // The server gives all others their key itself.
        let by_hand = self.is_by_hand() && after.is_by_hand();
        let new_key =
            self.key != after.key || (by_hand && self.hash != after.hash);
        vec![
            ("new_key", new_key),
            // Not everybody may know where each library is.
            ("new_folders", self.folders != after.folders),
        ]
    }
}

/// What the server knows about them while it runs.
#[derive(Debug, Default)]
pub(super) struct Live {
    /// Keys that are being tried and are not in the file yet.
    expected: Mutex<BTreeMap<String, Trial>>,
    arrivals: Arrivals,
    /// Two at once could make two webhooks for the same connection.
    turn: tokio::sync::Mutex<()>,
    /// Something changed, so that it is worth a look.
    changed: Notify,
    /// Programs that were removed, until the server has parted from them.
    pub leaving: Mutex<Entries<Program>>,
}

/// How it goes with one of them. What needs somebody outlives a restart, so
/// that nobody hears that it is over before somebody had a look.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Standing {
    version: Option<String>,
    /// Whether it brings films and series, as far as anybody knows.
    films: bool,
    series: bool,
    #[serde(skip_serializing_if = "may_pass")]
    trouble: Option<Trouble>,
    /// What folders it had at the last look. If somebody set it up by hand,
    /// these are the ones that nobody has found here.
    folders: Vec<String>,
    /// What the server found out itself about their names here. What somebody
    /// entered counts more, so it has to tell the two apart.
    learned: Folders,
    last: Option<Last>,
    /// What its folders were called here, and where the libraries were, when
    /// all of its titles were read.
    #[serde(skip)]
    read: Option<Checked<(Folders, Vec<PathBuf>)>>,
    /// The webhook that was seen to get through to this server.
    #[serde(skip)]
    tried: Option<Checked<Webhook>>,
}

impl Standing {
    /// What it brings, as far as anybody knows.
    fn brings(&self) -> Vec<Kind> {
        let films = self.films.then_some(Kind::Films);
        let series = self.series.then_some(Kind::Series);
        films.into_iter().chain(series).collect()
    }

    /// What can be found in its folders.
    fn titles(&self) -> &'static str {
        match (self.films, self.series) {
            (true, false) => "films",
            (false, true) => "episodes",
            _ => "titles",
        }
    }

    /// What it can list, if anybody knows.
    fn lists(&self) -> Option<Lists> {
        let (films, series) = (self.films, self.series);
        (films || series).then_some(Lists { films, series })
    }

    fn can_list(&mut self, lists: Lists) {
        (self.films, self.series) = (lists.films, lists.series);
    }
}

/// Something that was checked. That is worth nothing any more once it is
/// different, or after some time.
#[derive(Debug, Clone, PartialEq)]
struct Checked<T> {
    what: T,
    until: Instant,
}

impl<T: PartialEq> Checked<T> {
    fn now(what: T, lasts: Duration) -> Self {
        let until = Instant::now() + lasts;
        Self { what, until }
    }

    fn holds(&self, what: &T) -> bool {
        self.what == *what && Instant::now() < self.until
    }
}

/// How a program comes here.
#[derive(Debug, Clone, PartialEq)]
struct Webhook {
    reach: String,
    hash: String,
}

/// What a program told of last.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Last {
    title: String,
    /// How many others it told of with it.
    more: usize,
    /// The library that the title is in.
    library: Option<LibraryId>,
    /// Where it would be, if it is in none that is scanned. Not everybody may
    /// see what is there.
    path: Option<PathBuf>,
    /// Nobody can find it here.
    lost: bool,
}

impl Last {
    fn only(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            ..Self::default()
        }
    }

    /// The same for somebody who may see only some of the libraries.
    fn told(self, reader: &Reader) -> Option<Heard> {
        let sees = |id| reader.libraries.iter().any(|one| one.id == id);
        if !self.library.is_none_or(sees) {
            return None;
        }
        let title = match self.more {
            0 => self.title,
            more => format!("{} and {more} more", self.title),
        };
        Some(Heard {
            title,
            found: !self.lost,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Trouble {
    since: DateTime<Utc>,
    why: String,
    /// It does not pass by itself, or it has lasted too long for that.
    needs_somebody: bool,
}

impl Trouble {
    /// What there is after a failure, with what there was `before` it.
    fn after(
        failure: Failure,
        before: Option<Self>,
        now: DateTime<Utc>,
    ) -> Self {
        let since = before.as_ref().map_or(now, |one| one.since);
        let known = before.is_some_and(|one| one.needs_somebody);
        let lasts = !failure.passes || now - since >= PATIENCE;
        Self {
            since,
            why: failure.why,
            needs_somebody: known || lasts,
        }
    }
}

/// Such trouble begins anew with the server. Often both were off together,
/// and that time does not count.
fn may_pass(trouble: &Option<Trouble>) -> bool {
    trouble.as_ref().is_none_or(|one| !one.needs_somebody)
}

#[derive(Debug)]
struct Trial {
    hash: String,
    /// Whether somebody came with it.
    came: bool,
}

/// Lets a new key in for as long as it is not in the file.
struct Expected<'a> {
    all: &'a Connections,
    id: &'a str,
    hash: String,
}

impl Expected<'_> {
    fn came(&self) -> bool {
        let expected = lock(&self.all.0.programs.expected);
        expected.get(self.id).is_some_and(|trial| trial.came)
    }
}

impl Drop for Expected<'_> {
    fn drop(&mut self) {
        lock(&self.all.0.programs.expected).remove(self.id);
    }
}

impl Connections {
    fn expect<'a>(&'a self, id: &'a str, key: &str) -> Expected<'a> {
        let hash = keys::hash(key);
        let trial = Trial {
            hash: hash.clone(),
            came: false,
        };
        lock(&self.0.programs.expected).insert(id.to_owned(), trial);
        Expected {
            all: self,
            id,
            hash,
        }
    }

    /// Whether a key belongs to the program of this connection.
    pub fn is_program(&self, id: &str, key: &str) -> bool {
        let hash = keys::hash(key);
        let mut expected = lock(&self.0.programs.expected);
        if let Some(trial) = expected.get_mut(id)
            && trial.hash == hash
        {
            trial.came = true;
            return true;
        }
        drop(expected);
        let now = self.now();
        let known = now.programs.get(id);
        let is_right = known.is_some_and(|one| one.hash == hash);
        if !is_right {
            // Its webhook can be an older one, from a backup of the program.
            self.stands(id, |standing| standing.tried = None);
        }
        is_right
    }

    /// Looks at all of them at once, and not only in some minutes. A library
    /// that somebody adds can be for a folder that nobody has found here.
    pub fn look_soon(&self) {
        self.0.programs.changed.notify_one();
    }

    fn standing(&self, id: &str) -> Standing {
        let known = self.seen(|seen| seen.standing.get(id).cloned());
        known.unwrap_or_default()
    }

    fn stands(&self, id: &str, how: impl FnOnce(&mut Standing)) {
        // One that was removed meanwhile leaves nothing behind.
        if !self.now().programs.contains_key(id) {
            return;
        }
        self.note(|seen| {
            let standing = seen.standing.entry(id.to_owned()).or_default();
            let before = standing.clone();
            how(standing);
            *standing != before
        });
    }

    fn forget_program(&self, id: &str) {
        self.note(|seen| {
            let stood = seen.standing.remove(id).is_some();
            seen.programs.remove(id).is_some() || stood
        });
    }

    /// All of them, as this reader may know them. Nothing secret is part of
    /// it.
    pub async fn programs(&self, reader: &Reader) -> Vec<shared::Program> {
        let now = self.now();
        let mut all = Vec::with_capacity(now.programs.len());
        for (id, program) in &now.programs {
            let mut standing = self.standing(id);
            let heard_at = self.seen(|seen| seen.programs.get(id).copied());
            let (folders, hidden) =
                shown(&program.folders, &standing.folders, reader).await;
            let last = standing.last.as_ref();
            if let Some(path) = last.and_then(|last| last.path.as_deref())
                && reader.theirs.hide_use(path).await
            {
                standing.last = None;
            }
            all.push(shared::Program {
                id: id.clone(),
                name: program.name.clone(),
                brings: standing.brings(),
                version: standing.version,
                address: program.address.clone(),
                reach: program.reach.clone(),
                folders,
                hidden,
                heard_at: heard_at
                    .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
                heard_of: standing.last.and_then(|last| last.told(reader)),
                problem: standing.trouble.map(|trouble| trouble.why),
            });
        }
        all.sort_by_key(|program| program.name.to_lowercase());
        all
    }
}

/// What somebody may know of the libraries here.
#[derive(Debug)]
pub struct Reader {
    /// Those that they may see.
    libraries: Vec<Library>,
    /// Where the others have their files.
    theirs: LibraryFolders,
}

impl Reader {
    pub async fn of(
        state: &AppState,
        may_see: &AuthorizedCorpus,
    ) -> AppResult<Self> {
        let all = state.unit_of_work().libraries.list_libraries().await?;
        let seen = |library: &Library| may_see.permits_library(library.id);
        let database = state.postgres();
        let theirs = LibraryFolders::load(database.pool(), may_see).await?;
        Ok(Self {
            libraries: all.into_iter().filter(seen).collect(),
            theirs,
        })
    }
}

/// Its folders, also those that nobody has found here, and how many are left
/// out. Those belong to libraries that the reader may not see, and a path
/// tells as much of them as a name.
async fn shown(
    known: &Folders,
    there: &[String],
    reader: &Reader,
) -> (Vec<Folder>, usize) {
    let new = there.iter().filter(|there| is_unknown(known, there));
    let new = new.map(|there| (there, None));
    let known = known.iter().map(|(there, here)| (there, Some(here)));
    let (mut all, mut hidden) = (Vec::new(), 0);
    for (there, here) in known.chain(new) {
        // One that nobody knows here may have the same name on both sides.
        if reader.theirs.hide_use(here.unwrap_or(there).as_ref()).await {
            hidden += 1;
            continue;
        }
        all.push(Folder {
            there: there.clone(),
            here: here.cloned(),
            library: here.and_then(|here| {
                let library = library_at(&reader.libraries, Path::new(here));
                library.map(str::to_owned)
            }),
        });
    }
    all.sort_by(|one, other| one.there.cmp(&other.there));
    (all, hidden)
}

/// Whether nobody knows what a folder is called here.
fn is_unknown(known: &Folders, there: &str) -> bool {
    place(known, there) == Place::Unknown
}

/// The library that a folder belongs to. It may also hold several.
fn library_at<'a>(libraries: &'a [Library], here: &Path) -> Option<&'a str> {
    if here.as_os_str().is_empty() {
        return None;
    }
    let mut all = libraries.iter().filter(|library| {
        let mut folders = library.paths.iter();
        folders.any(|one| here.starts_with(one) || one.starts_with(here))
    });
    all.next().map(|library| library.name.as_str())
}

/// Programs that somebody has to look at.
pub(super) fn needs(all: &Connections) -> Vec<Found> {
    let contents = all.now();
    let found = contents.programs.iter().filter_map(|(id, program)| {
        let standing = all.standing(id);
        let (name, what) = (&program.name, standing.titles());
        let trouble = standing.trouble.filter(|one| one.needs_somebody);
        let (title, detail) = if let Some(trouble) = trouble {
            let title = format!("The connection to {name} does not work");
            let detail = format!(
                "{}. New {what} still get into the library, but only with \
                 the regular scans.",
                trouble.why
            );
            (title, detail)
        } else {
            // Others may tell of things that were never meant for Ferrex.
            let there = standing.folders.iter();
            let mut there = there.filter(|_| !program.is_by_hand());
            let there =
                there.find(|there| is_unknown(&program.folders, there))?;
            let title = format!("{name} has a folder that Ferrex cannot find");
            let detail = format!(
                "Nobody knows what {there} is called here. Enter it in the \
                 connection. Until then, only the regular scans find new \
                 {what} in there."
            );
            (title, detail)
        };
        Some(Found {
            key: format!("connection:{id}"),
            weight: Weight::Attention,
            title,
            detail,
            remedy: super::opens(Part::Program, id),
            unnamed: None,
        })
    });
    found.collect()
}

/// What a look at a program finds.
struct Look {
    api: Api,
    version: String,
    lists: Lists,
    /// Its folders, as it calls them.
    there: Vec<String>,
    folders: Folders,
}

/// Looks at the program that somebody wants to connect. `before` is what the
/// connection is now, if there is one.
async fn look(
    state: &AppState,
    before: Option<&Program>,
    wanted: &WantedProgram,
    reader: &Reader,
) -> Result<Look, ChangeError> {
    let by_hand = before.filter(|before| before.is_by_hand());
    let before = before.filter(|before| !before.is_by_hand());
    let key = key_for(before, wanted)?;
    let refused = |why: Failure| ChangeError::Refused(why.told());
    let found = Api::find(&wanted.address, &key).await;
    let at_home = reach::web_address(&wanted.address)
        .is_ok_and(|address| address::means_itself(&address));
    let found = found.map_err(|why| match before {
        // One that is there already worked at its address.
        None if at_home && why.passes => Failure::passing(AT_HOME),
        _ => why,
    });
    let (api, version) = found.map_err(refused)?;
    let lists = api.lists().await.map_err(refused)?;
    let there = api.folders().await.map_err(refused)?;
    api.can_tell().await.map_err(refused)?;
    // At another address may be another program with the same folders.
    let same = before.filter(|before| before.address == api.address);
    let same = same.or(by_hand);
    let mut folders = same.map(|b| b.folders.clone()).unwrap_or_default();
    folders.retain(|name, _| there.contains(name));
    let corrected = wanted.folders.iter();
    let corrected =
        corrected.map(|(there, here)| (there.clone(), here.trim().to_owned()));
    folders.extend(corrected);
    // Whoever had a look before sends along what it found, but not what they
    // were not told of.
    let known = there.iter().all(|name| folders.contains_key(name));
    let had_a_look = !wanted.folders.is_empty() && reader.theirs.is_empty();
    if !known
        && !had_a_look
        && let Ok(titles) = timeout(TITLES, api.titles(lists)).await
    {
        let has = Has {
            lists,
            folders: &there,
            titles: &titles.map_err(refused)?,
        };
        find_folders(state, before, &api, has, &mut folders).await;
    }
    Ok(Look {
        api,
        version,
        lists,
        there,
        folders,
    })
}

/// The key that opens the program. The one that is known already is only
/// sent to where it was sent before.
fn key_for(
    before: Option<&Program>,
    wanted: &WantedProgram,
) -> Result<String, ChangeError> {
    let typed = wanted.key.as_deref().map(str::trim).unwrap_or_default();
    if !typed.is_empty() {
        return Ok(typed.to_owned());
    }
    let Some(before) = before else {
        return Err(ChangeError::refused(
            "It needs the key of the program. It is in its settings, often \
             under General",
        ));
    };
    let address = reach::web_address(&wanted.address);
    let address = address.map_err(ChangeError::Refused)?;
    let same = reach::web_address(&before.address)
        .is_ok_and(|known| reach::same_place(&known, &address));
    if !same {
        return Err(ChangeError::refused(
            "Enter the key again, because it would go to another address now",
        ));
    }
    Ok(before.key.clone())
}

/// What a program has.
#[derive(Clone, Copy)]
struct Has<'a> {
    lists: Lists,
    folders: &'a [String],
    titles: &'a [Title],
}

/// Works out what those folders are called here that nobody told us about.
/// `own` is the connection of the program, if there is one already.
async fn find_folders(
    state: &AppState,
    own: Option<&Program>,
    api: &Api,
    Has {
        lists,
        folders: there,
        titles,
    }: Has<'_>,
    known: &mut Folders,
) {
    let new = there.iter().filter(|name| !known.contains_key(*name));
    let new: Vec<String> = new.cloned().collect();
    if new.is_empty() {
        return;
    }
    let libraries = libraries(state).await.into_iter();
    let libraries = libraries.filter(|library| match library.library_type {
        LibraryType::Movies => lists.films,
        LibraryType::Series => lists.series,
    });
    let libraries: Vec<_> = libraries.flat_map(|one| one.paths).collect();
    let taken = taken(&state.connections().now().programs, own);
    let alone = there.len() == 1;
    let search = async move {
        let mut inside = Vec::new();
        for there in new {
            // If it does not tell, the names have to do.
            let files = api.files_in(&there, titles).await;
            inside.push((there, files.unwrap_or_default()));
        }
        let search = spawn_blocking(move || {
            let found = inside.into_iter().filter_map(|(there, files)| {
                let here =
                    folders::guess(&there, alone, &files, &libraries, &taken)?;
                Some((there, here.to_str()?.to_owned()))
            });
            found.collect::<Vec<_>>()
        });
        search.await
    };
    if let Ok(Ok(found)) = timeout(DISK, search).await {
        known.extend(found);
    }
}

/// The places here that other programs than `own` fill. A script that
/// somebody runs can bring something to every place, so it fills none.
fn taken(all: &Entries<Program>, own: Option<&Program>) -> Vec<PathBuf> {
    let others = all.values().filter(|one| {
        !one.is_by_hand() && own.is_none_or(|own| own.address != one.address)
    });
    let places = others.flat_map(|one| one.folders.values());
    places.map(PathBuf::from).collect()
}

/// The libraries that may be scanned. Somebody else tells of a database that
/// does not answer.
async fn libraries(state: &AppState) -> Vec<Library> {
    let all = state.unit_of_work().libraries.list_libraries().await;
    let all = all.unwrap_or_default().into_iter();
    all.filter(|library| library.enabled).collect()
}

/// Looks at a program for somebody who is about to connect it. `found_at` is
/// where they found this server themselves. Without an address, it only tells
/// where a program may find this server.
pub async fn look_at(
    state: &AppState,
    id: Option<&str>,
    wanted: &WantedProgram,
    found_at: Option<String>,
    reader: &Reader,
) -> Result<Sight, ChangeError> {
    let before = known(state.connections(), id)?;
    if wanted.address.trim().is_empty() {
        let known = [before.map(|before| before.reach), found_at];
        let places = places(state, None, known).await;
        return Ok(Sight {
            reach: places.into_iter().next().unwrap_or_default(),
            ..Sight::default()
        });
    }
    let look = look(state, before.as_ref(), wanted, reader).await?;
    let reach = match entered(wanted)? {
        Some(entered) => entered,
        None => {
            let known = [before.map(|before| before.reach), found_at];
            let places = places(state, Some(&look.api), known).await;
            places.into_iter().next().unwrap_or_default()
        }
    };
    let (folders, hidden) = shown(&look.folders, &look.there, reader).await;
    let mut standing = Standing::default();
    standing.can_list(look.lists);
    Ok(Sight {
        brings: standing.brings(),
        name: look.api.name,
        version: look.version,
        address: look.api.address,
        reach,
        folders,
        hidden,
    })
}

fn known(
    all: &Connections,
    id: Option<&str>,
) -> Result<Option<Program>, ChangeError> {
    let Some(id) = id else { return Ok(None) };
    let known = all.now().programs.get(id).cloned();
    known.map(Some).ok_or(ChangeError::Gone)
}

/// Where the program finds this server, if somebody entered that.
fn entered(wanted: &WantedProgram) -> Result<Option<String>, ChangeError> {
    let entered = wanted.reach.as_deref().unwrap_or_default().trim();
    if entered.is_empty() {
        return Ok(None);
    }
    let address = reach::web_address(entered);
    let address = address.map_err(|_| ChangeError::refused(WHERE))?;
    Ok(Some(address::plain(address)))
}

/// Where the program may find this server, the most likely first. If nobody
/// knows where the program is, somebody chooses one of them.
async fn places(
    state: &AppState,
    api: Option<&Api>,
    known: [Option<String>; 2],
) -> Vec<String> {
    let mut places: Vec<String> = Vec::new();
    let there = api.map_or(ELSEWHERE, |api| &api.address);
    let way = way_to(state, there).await;
    let web = address::web(&state.settings());
    let others = if api.is_some() {
        // A program in a container knows nothing of a VPN through which its
        // machine answers. Both are often at home in the same network.
        [way, way_to(state, ELSEWHERE).await, web]
    } else {
        // The machine only knows its own part of the way to somewhere else.
        [web, way, None]
    };
    for place in known.into_iter().chain(others).flatten() {
        // What somebody wrote into the file can be any text.
        let place = reach::web_address(&place).map_or(place, address::plain);
        if !place.is_empty() && !places.contains(&place) {
            places.push(place);
        }
    }
    places
}

/// The address of this machine on the way to the program. Between two
/// containers, that is often the only one that works.
async fn way_to(state: &AppState, address: &str) -> Option<String> {
    let url = reach::web_address(address).ok()?;
    let port = url.port_or_known_default()?;
    let there: SocketAddr = match url.host()? {
        Host::Ipv4(address) => (address, port).into(),
        Host::Ipv6(address) => (address, port).into(),
        Host::Domain(name) => {
            tokio::net::lookup_host((name, port)).await.ok()?.next()?
        }
    };
    let any: IpAddr = if there.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    // Nothing is sent. The machine only chooses the way.
    let socket = UdpSocket::bind((any, 0)).await.ok()?;
    socket.connect(there).await.ok()?;
    let here = socket.local_addr().ok()?.ip();
    let here = SocketAddr::new(here, state.config().server.port);
    Some(format!("{}://{here}", address::scheme(state)))
}

/// What became of a connection that somebody made or changed.
#[derive(Debug)]
pub struct Connected {
    /// The id of the connection.
    pub id: String,
    /// What is different now.
    pub change: Option<Change>,
    /// Where the program has to send its messages, with the key, if somebody
    /// has to enter that there. Nobody can find it out again.
    pub enter: Option<String>,
    /// What the connection was before.
    before: Option<Program>,
}

impl Connected {
    /// Takes it all back, if nobody could be told what to enter.
    pub fn undo(self, all: &Connections) -> Result<(), ChangeError> {
        let Self { id, before, .. } = self;
        let is_new = before.is_none();
        all.change(|all| {
            match before {
                Some(before) => all.programs.insert(id.clone(), before),
                None => all.programs.remove(&id),
            };
            Ok(())
        })?;
        if is_new {
            all.forget_program(&id);
        }
        Ok(())
    }
}

/// Connects a program, or changes the connection with this id. A program that
/// can be set up from here is only told where this server is after it has got
/// through to it once.
pub async fn connect(
    state: &AppState,
    id: Option<&str>,
    wanted: &WantedProgram,
    found_at: Option<String>,
    reader: &Reader,
) -> Result<Connected, ChangeError> {
    let all = state.connections();
    let turn = all.0.programs.turn.lock().await;
    let before = known(all, id)?;
    if wanted.address.trim().is_empty()
        && before.as_ref().is_none_or(Program::is_by_hand)
    {
        return by_hand(state, id, before, wanted, found_at).await;
    }
    let look = look(state, before.as_ref(), wanted, reader).await?;
    let (name, address) = (wanted.name.trim(), look.api.address.clone());
    let mut program = Program {
        name: match (name, &before) {
            ("", Some(before)) => before.name.clone(),
            ("", None) => free_name(&all.now().programs, id, &look.api.name),
            (name, _) => name.to_owned(),
        },
        address,
        key: key_for(before.as_ref(), wanted)?,
        reach: String::new(),
        hash: String::new(),
        folders: look.folders.clone(),
    };
    program.check().map_err(ChangeError::Refused)?;
    unique(&all.now().programs, id, &program)?;
    let id = id_for(all, id, &program);
    // As long as something is wrong, a webhook has to show that it works.
    let kept = match all.standing(&id).trouble {
        Some(_) => None,
        None => stays(&id, &look.api, before.as_ref(), wanted).await,
    };
    let expected = if let Some(before) = kept {
        program.reach.clone_from(&before.reach);
        program.hash.clone_from(&before.hash);
        None
    } else {
        // Nobody lets the program in with a key that cannot be saved.
        all.can_change()?;
        let places = match entered(wanted)? {
            Some(entered) => vec![entered],
            None => {
                let before = before.as_ref().map(|b| b.reach.clone());
                places(state, Some(&look.api), [before, found_at]).await
            }
        };
        let registered = register(all, &look.api, &id, &places).await;
        let (reach, expected) = registered.map_err(|no| {
            // The webhook that worked so far may be gone.
            all.look_soon();
            no.told()
        })?;
        program.reach = reach;
        program.hash.clone_from(&expected.hash);
        Some(expected)
    };
    let saved = all.change(|all| {
        unique(&all.programs, Some(&id), &program)?;
        all.programs.insert(id.clone(), program.clone());
        Ok(())
    });
    // From now on, the file says whose key it is.
    let has_new_key = expected.is_some();
    drop(expected);
    if let Err(why) = saved {
        if has_new_key {
            // Nobody would let it in with that key.
            let _ = look.api.stop_telling(&id).await;
            all.look_soon();
        }
        return Err(why);
    }
    all.stands(&id, |standing| {
        let learned = learned(before.as_ref(), standing, &program, wanted);
        let tried = if has_new_key {
            Some(Checked::now(program.webhook(), DAY))
        } else {
            standing.tried.take()
        };
        *standing = Standing {
            version: Some(look.version.clone()),
            folders: look.there.clone(),
            learned,
            tried,
            ..Standing::default()
        };
        standing.can_list(look.lists);
    });
    // It reads which title lies in which folder. Nobody has to wait for it.
    all.look_soon();
    let name = &program.name;
    let change = match &before {
        Some(before) => described::changed(&id, before, &program, |what| {
            format!("Changed the connection to {name}: {what}")
        }),
        None => {
            let words = format!("Connected {name}");
            Some(described::added(&id, &program, words))
        }
    };
    let moved = before.as_ref().filter(|b| b.address != program.address);
    if let Some(before) = moved {
        let left = part(&id, before).await;
        if let Err(why) = left {
            warn!(name = before.name, "its old webhook is left: {}", why.why);
        }
        // The same program may answer at both addresses. Then that was the
        // new webhook, and it needs another one.
        drop(turn);
        if let Err(why) = watch::listen(state, &id, &look.api).await {
            warn!(name = program.name, "it has no webhook yet: {}", why.why);
        }
    }
    Ok(Connected {
        id,
        change,
        enter: None,
        before,
    })
}

fn id_for(all: &Connections, id: Option<&str>, program: &Program) -> String {
    let taken = |id: &str| all.now().programs.contains_key(id);
    let new = || super::new_id(&program.name, taken);
    id.map_or_else(new, str::to_owned)
}

/// Which names of folders the server found out itself. What came with the
/// form was seen by somebody, so it counts as entered.
fn learned(
    before: Option<&Program>,
    standing: &Standing,
    program: &Program,
    wanted: &WantedProgram,
) -> Folders {
    let mut learned = program.folders.clone();
    learned.retain(|there, here| {
        let was = before.and_then(|before| before.folders.get(there));
        let same = was.is_none() || standing.learned.get(there) == Some(here);
        same && !wanted.folders.contains_key(there)
    });
    learned
}

/// Connects a program that somebody has send its messages here, or changes
/// such a connection.
async fn by_hand(
    state: &AppState,
    id: Option<&str>,
    before: Option<Program>,
    wanted: &WantedProgram,
    found_at: Option<String>,
) -> Result<Connected, ChangeError> {
    let all = state.connections();
    let known = before.as_ref();
    let reach = match entered(wanted)? {
        Some(entered) => entered,
        None => {
            let known = [known.map(|known| known.reach.clone()), found_at];
            let places = places(state, None, known).await;
            let first = places.into_iter().next();
            first.ok_or_else(|| ChangeError::refused(WHERE))?
        }
    };
    let new = known.is_none() || wanted.renew;
    let key = new.then(keys::make_up);
    let hash = key.as_deref().map(keys::hash);
    let mut folders = known.map(|b| b.folders.clone()).unwrap_or_default();
    let entered = wanted.folders.iter();
    folders.extend(
        entered.map(|(there, here)| (there.clone(), here.trim().to_owned())),
    );
    let name = match (wanted.name.trim(), known) {
        ("", Some(known)) => known.name.clone(),
        (name, _) => name.to_owned(),
    };
    let program = Program {
        name,
        address: String::new(),
        key: String::new(),
        reach,
        hash: hash
            .or_else(|| known.map(|known| known.hash.clone()))
            .unwrap_or_default(),
        folders,
    };
    program.check().map_err(ChangeError::Refused)?;
    let id = id_for(all, id, &program);
    all.change(|all| {
        unique(&all.programs, Some(&id), &program)?;
        all.programs.insert(id.clone(), program.clone());
        Ok(())
    })?;
    if key.is_some() {
        // Only a message to the new address shows that it was entered.
        all.note(|seen| seen.programs.remove(&id).is_some());
    }
    all.stands(&id, |standing| {
        standing.learned = learned(known, standing, &program, wanted);
        let folders = &mut standing.folders;
        folders.retain(|there| is_unknown(&program.folders, there));
        if key.is_some() {
            standing.last = None;
        }
    });
    let name = &program.name;
    let change = match known {
        Some(known) => described::changed(&id, known, &program, |what| {
            format!("Changed the connection to {name}: {what}")
        }),
        None => {
            let words = format!("Connected {name}");
            Some(described::added(&id, &program, words))
        }
    };
    let enter = key.map(|key| {
        let events = EVENTS.replace("{id}", &id);
        format!("{}{events}?apikey={key}", program.reach)
    });
    Ok(Connected {
        id,
        change,
        enter,
        before,
    })
}

/// The connection as it was, if its webhook can go on as it is.
async fn stays<'a>(
    id: &str,
    api: &Api,
    before: Option<&'a Program>,
    wanted: &WantedProgram,
) -> Option<&'a Program> {
    let same_reach = |before: &Program| {
        let entered = entered(wanted);
        entered.is_ok_and(|one| one.is_none_or(|one| one == before.reach))
    };
    let same = before.filter(|before| {
        before.address == api.address
            && !before.hash.is_empty()
            && same_reach(before)
    })?;
    let hooks = api.hooks(id).await.ok()?;
    let mut hooks = hooks.iter();
    hooks.any(|hook| goes_by(hook, &same.reach)).then_some(same)
}

/// Why a program does not tell this server what it does.
enum Unheard {
    /// It cannot reach this server at any address that Ferrex knows. This says
    /// for each of them what happened there.
    CutOff { name: String, tried: Vec<String> },
    /// Something else, which no other address would change.
    Other(Failure),
}

impl Unheard {
    /// Everything about it and what to do, for whoever is connecting the
    /// program.
    fn told(self) -> ChangeError {
        let why = self.why();
        let Self::CutOff { name, tried } = self else {
            return ChangeError::Refused(why.told());
        };
        let mut told = format!(
            "{}. Under \"{REACH}\", enter an address of this server that \
             works from where {name} runs, such as http://192.168.1.5:3000, \
             or http://ferrex:3000 between containers",
            why.why
        );
        for place in tried {
            told.push_str(".\n");
            told.push_str(&place);
        }
        ChangeError::CutOff(told)
    }

    /// The same for somebody who finds out later.
    fn told_later(self) -> Failure {
        let why = self.why();
        if let Self::Other(_) = self {
            return why;
        }
        let told = format!(
            "{}. Change the connection and enter another address under \
             \"{REACH}\"",
            why.why
        );
        Failure { why: told, ..why }
    }

    fn why(&self) -> Failure {
        match self {
            Self::Other(why) => why.clone(),
            Self::CutOff { tried, .. } if tried.is_empty() => {
                Failure::lasting("Ferrex does not know its own address")
            }
            Self::CutOff { name, .. } => {
                Failure::passing(format!("{name} cannot reach this server"))
            }
        }
    }
}

/// What a program says about a place that it cannot reach, without the place.
/// Many name it again at the end.
fn without_place<'a>(says: &'a str, place: &Url) -> &'a str {
    let host = place.host_str().unwrap_or_default();
    let port = place.port_or_known_default().unwrap_or_default();
    let again = format!(" ({host}:{port})");
    says.strip_suffix(&again).unwrap_or(says)
}

/// Has the program tell this server what it does, with a key of its own.
/// Returns the first of the places at which it gets through.
async fn register<'a>(
    all: &'a Connections,
    api: &Api,
    id: &'a str,
    places: &[String],
) -> Result<(String, Expected<'a>), Unheard> {
    let (begin, mut tried) = (Instant::now(), Vec::new());
    for (place, left) in places.iter().zip((1..=places.len() as u32).rev()) {
        let url = reach::web_address(place);
        let url = url.map_err(|why| Unheard::Other(Failure::lasting(why)))?;
        // What one of them leaves over is there for the others.
        let patience = PLACES.saturating_sub(begin.elapsed()) / left;
        let patience = patience.clamp(LEAST, PLACE);
        // The program tries the key at once, before it can be in the file. A
        // message to an earlier place may still come, and has another one.
        let key = keys::make_up();
        let expected = all.expect(id, &key);
        let (says, otherwise) = match api.tell(id, place, &key, patience).await
        {
            Ok(()) if expected.came() => {
                return Ok((place.clone(), expected));
            }
            Ok(()) => {
                // Another program was glad to hear of it.
                let _ = api.stop_telling(id).await;
                (None, "something else answers")
            }
            Err(Untold::NoWay(says)) => (says, "it gets no answer"),
            // It sends the message before it does anything else.
            Err(Untold::Fails(why)) if !expected.came() => {
                (why.more, "it fails and does not say why")
            }
            Err(Untold::Fails(why) | Untold::Other(why)) => {
                return Err(Unheard::Other(why));
            }
        };
        tried.push(match says {
            Some(says) => {
                let says = without_place(&says, &url);
                format!("At {place} it says: {says}")
            }
            None => format!("At {place} {otherwise}"),
        });
    }
    Err(Unheard::CutOff {
        name: api.name.clone(),
        tried,
    })
}

/// Keeps which title lies in which folder here, and says how long that will
/// do.
async fn remember_titles(
    state: &AppState,
    id: &str,
    folders: &Folders,
    titles: &[Title],
) -> Duration {
    let titles = titles.iter().map(|one| (one.path.clone(), one.ids()));
    let titles: Vec<(String, TitleIds)> = titles.collect();
    let (folders, libraries) = (folders.clone(), libraries(state).await);
    let find = spawn_blocking(move || {
        let shelves = Shelves::of(&libraries);
        let here = titles.into_iter().filter_map(|(there, ids)| {
            let Place::Here(path) = folders::place(&folders, &there) else {
                return None;
            };
            // Two libraries can share a folder, and then it is the same one.
            let stored = shelves.find(&path).pop().map(|spot| spot.stored);
            let stored = stored.or_else(|| to_come(&folders, &shelves, &path));
            Some((stored?, ids))
        });
        here.collect::<Vec<_>>()
    });
    // Nobody waits for this, and it can be thousands of titles.
    let Ok(Ok(here)) = timeout(8 * DISK, find).await else {
        warn!("cannot look where the titles of a program are here");
        // Each time, a thread waits until the disk answers.
        return HOUR;
    };
    let hints = MatchHints::new(state.postgres().pool().clone(), id);
    if let Err(error) = hints.hint_all(&here).await {
        warn!(%error, "cannot keep what a program knows about its titles");
        return Duration::ZERO;
    }
    DAY
}

/// A title that is in no library yet, as the scanner will write it down. If
/// somebody adds one for it, the first scan starts at once.
fn to_come(
    folders: &Folders,
    shelves: &Shelves,
    path: &Path,
) -> Option<PathBuf> {
    // What is known about a path counts for everything in there, so it must
    // not be a whole folder of titles.
    let mut own = folders.values().map(Path::new);
    if shelves.is_whole(path) || own.any(|folder| folder.starts_with(path)) {
        return None;
    }
    let path = as_it_lies(Path::new("/"), path);
    Some(normalize_path(&path).ok()?.into())
}

/// What it calls itself, or that with a number if the name is taken.
fn free_name(all: &Entries<Program>, id: Option<&str>, name: &str) -> String {
    let taken = |name: &str| {
        let mut others = all.iter().filter(|(one, _)| Some(one.as_str()) != id);
        others.any(|(_, one)| super::same(&one.name, name))
    };
    let numbered = (2..).map(|number| format!("{name} {number}"));
    let mut names = std::iter::once(name.to_owned()).chain(numbered);
    names
        .find(|name| !taken(name))
        .expect("there is always a next number")
}

fn unique(
    all: &Entries<Program>,
    id: Option<&str>,
    new: &Program,
) -> Result<(), ChangeError> {
    for (_, one) in all.iter().filter(|(one, _)| Some(one.as_str()) != id) {
        if super::same(&one.name, &new.name) {
            let why = format!("There is one called {} already", new.name);
            return Err(ChangeError::Refused(why));
        }
        if !new.is_by_hand() && one.address == new.address {
            let why = format!("{} is at this address already", one.name);
            return Err(ChangeError::Refused(why));
        }
    }
    Ok(())
}

/// Takes the webhook away that leads here. If somebody has made it by hand,
/// nobody else can.
async fn part(id: &str, program: &Program) -> Result<(), Failure> {
    if program.is_by_hand() {
        return Ok(());
    }
    let Program {
        name, address, key, ..
    } = program;
    Api::known(name, address, key).stop_telling(id).await
}

/// Finds out whether a connection works, and puts right what it can.
pub async fn try_out(state: &AppState, id: &str) -> Result<(), ChangeError> {
    let all = state.connections();
    if let Some(program) = known(all, Some(id))?.filter(Program::is_by_hand) {
        return Err(ChangeError::Refused(format!(
            "Ferrex cannot ask {} for a message. Have it send one from \
             there. Here you see when it came",
            program.name
        )));
    }
    // Whoever asks wants to know whether it still gets through.
    all.stands(id, |standing| standing.tried = None);
    watch::look_after(state, id, false).await;
    match all.standing(id).trouble {
        Some(trouble) => Err(ChangeError::Refused(trouble.why)),
        None => Ok(()),
    }
}

/// Ends a connection. The answer says what somebody has to do in the program,
/// if anything.
pub async fn disconnect(
    state: &AppState,
    id: &str,
) -> Result<(Program, Option<String>), ChangeError> {
    let all = state.connections();
    let _turn = all.0.programs.turn.lock().await;
    let program = known(all, Some(id))?.ok_or(ChangeError::Gone)?;
    all.change(|all| all.programs.remove(id).ok_or(ChangeError::Gone))?;
    let left = leave(state, id, &program).await.err();
    let name = &program.name;
    let left = match left {
        Some(why) => Some(format!(
            "{name} still has a webhook to this server, because it could not \
             be told. {}. Delete the webhook in the settings of {name}. It is \
             called {HOOK} there, or {HOOK} 2 if something else had that name",
            why.why
        )),
        None if program.is_by_hand() => Some(format!(
            "{name} does not know that yet. Delete the address of this \
             server there as well. It leads nowhere now"
        )),
        None => None,
    };
    Ok((program, left))
}

/// Parts from a program that was removed, and forgets what it said. If the
/// database cannot do that now, the next look tries it again.
async fn leave(
    state: &AppState,
    id: &str,
    program: &Program,
) -> Result<(), Failure> {
    let parted = part(id, program).await;
    let all = state.connections();
    all.forget_program(id);
    let hints = MatchHints::new(state.postgres().pool().clone(), id);
    if let Err(error) = hints.forget().await {
        warn!(%error, "cannot forget what a program said about its titles");
    } else {
        lock(&all.0.programs.leaving).remove(id);
    }
    parted
}

/// Takes in what a program tells, in the address and in the body of its
/// message. Whoever sends it does not wait until that is done.
pub fn hear(state: &AppState, id: &str, address: Option<&str>, body: Bytes) {
    let all = state.connections();
    // One that is just being connected only tries whether it gets through.
    if !all.now().programs.contains_key(id) {
        return;
    }
    all.note(|seen| {
        seen.programs.insert(id.to_owned(), Utc::now());
        true
    });
    let address = address.map(str::to_owned);
    let (state, id) = (state.clone(), id.to_owned());
    tokio::spawn(async move {
        let read = move || Message::read(address.as_deref(), &body);
        if let Ok(Some(message)) = spawn_blocking(read).await {
            return arrivals::take_in(&state, &id, message).await;
        }
        // A program that is refused tells nothing at all for a while.
        warn!(id, "a program told something that Ferrex cannot read");
        state.connections().stands(&id, |standing| {
            standing.last = Some(Last::only("something that nobody can read"));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const HASH: &str = "sha256:0123456789abcdef0123456789abcdef\
                        0123456789abcdef0123456789abcdef";

    /// A program with these lines, as somebody wrote it into the file.
    fn written(home: &Path, lines: &str) -> Connections {
        let text = format!("[programs.films]\nname = \"Film finder\"\n{lines}");
        fs::write(home.join("connections.toml"), text).unwrap();
        Connections::open(home)
    }

    fn connected(home: &Path, folders: &str) -> Connections {
        let lines = format!(
            "address = \"http://nas:8080\"\nkey = \"abc\"\n\
             folders = {folders}\n"
        );
        written(home, &lines)
    }

    #[test]
    fn whoever_hears_that_a_program_is_cut_off_learns_what_to_do() {
        let tried = ["At http://ferrex.home it gets no answer"; 2];
        for (tried, begins) in [
            (&tried[..], "Film finder cannot reach this server. "),
            (&[], "Ferrex does not know its own address. "),
        ] {
            let no = || Unheard::CutOff {
                name: "Film finder".into(),
                tried: tried.iter().map(ToString::to_string).collect(),
            };
            let ChangeError::CutOff(told) = no().told() else {
                panic!("the console would not know which field helps");
            };
            let mut lines = told.split(".\n");
            let first = lines.next().unwrap();
            let todo = format!("{begins}Under \"{REACH}\", enter an address");
            assert!(first.starts_with(&todo), "{first}");
            assert_eq!(lines.collect::<Vec<_>>(), tried);
            let later = no().told_later().why;
            let todo = format!("{begins}Change the connection and enter");
            assert!(later.starts_with(&todo), "{later}");
        }
    }

    #[test]
    fn only_what_needs_somebody_outlives_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let start = Utc::now();
        let fails = |all: &Connections, minutes| {
            let now = start + TimeDelta::minutes(minutes);
            all.stands("films", |standing| {
                let before = standing.trouble.take();
                let trouble = Trouble::after(Failure::silent(), before, now);
                standing.trouble = Some(trouble);
            });
            needs(all).len()
        };
        let restart = |all: Connections| {
            all.write_down();
            Connections::open(home.path())
        };
        let all = connected(home.path(), "{ \"/movies\" = \"/mnt/films\" }");
        assert_eq!((fails(&all, 0), fails(&all, 9)), (0, 0));
        // Both were off for a night, and the program takes longer to start.
        let all = restart(all);
        assert_eq!((fails(&all, 600), fails(&all, 609)), (0, 0));
        assert_eq!(fails(&all, 610), 1);

        // Now somebody was told, so it is over when it answers and not before.
        let all = restart(all);
        let title = |all: &Connections| needs(all)[0].title.clone();
        let broken = "The connection to Film finder does not work";
        assert_eq!(title(&all), broken);
        assert_eq!((fails(&all, 700), title(&all)), (1, broken.into()));
        all.stands("films", |standing| standing.trouble = None);
        assert_eq!(needs(&all).len(), 0);

        let there = || ["/kids", "/movies"].map(str::to_owned).into();
        all.stands("films", |standing| standing.folders = there());
        let unknown = "Film finder has a folder that Ferrex cannot find";
        assert_eq!(title(&restart(all)), unknown);

        // Somebody has it send messages by hand. Some may be about folders
        // that are none of Ferrex's business.
        let all = written(home.path(), &format!("hash = \"{HASH}\"\n"));
        all.stands("films", |standing| standing.folders = there());
        assert_eq!(needs(&all).len(), 0);
    }

    #[test]
    fn a_script_takes_no_folder_from_a_program() {
        let home = tempfile::tempdir().unwrap();
        let films = [PathBuf::from("/mnt/films")];
        let folders = "{ \"/movies\" = \"/mnt/films\" }";
        let all = connected(home.path(), folders).now();
        assert_eq!(taken(&all.programs, None), films);
        assert!(taken(&all.programs, all.programs.get("films")).is_empty());
        let lines = format!("hash = \"{HASH}\"\nfolders = {folders}\n");
        let all = written(home.path(), &lines).now();
        assert_eq!(all.programs.len(), 1);
        assert!(taken(&all.programs, None).is_empty());
    }

    #[test]
    fn a_folder_that_is_wrong_is_named_and_not_repeated() {
        let home = tempfile::tempdir().unwrap();
        for (folders, what) in [
            (
                "{ \"/movies\" = \"films\" }",
                "What /movies is called here has to be a whole path, such as \
                 /mnt/films",
            ),
            (
                "{ \"/movies\" = 5 }",
                "`folders./movies` has to be text in quotes",
            ),
            ("\"/mnt/films\"", "`folders` has to be a table"),
        ] {
            let all = connected(home.path(), folders);
            let problems = all.problems().into_iter().map(|one| one.message);
            let wanted = format!("`programs.films`: {what}");
            assert_eq!(problems.collect::<Vec<_>>(), [wanted]);
        }
    }

    #[test]
    fn an_address_with_a_key_is_enough_and_so_is_a_hash() {
        let home = tempfile::tempdir().unwrap();
        let hash = format!("hash = \"{HASH}\"\n");
        let whole = "address = \"http://nas:8080\"\nkey = \"abc\"\n";
        for (lines, by_hand) in [(whole, false), (&hash, true)] {
            let all = written(home.path(), lines);
            assert_eq!(all.problems(), [], "{lines}");
            assert_eq!(all.now().programs["films"].is_by_hand(), by_hand);
        }
        for (lines, why) in [
            ("", "or the `hash`"),
            ("address = \"http://nas:8080\"\n", "Its key"),
            ("key = \"abc\"\n", "It needs an address"),
            ("hash = \"abc\"\n", "`hash` has to be"),
        ] {
            let problem = written(home.path(), lines).problems().remove(0);
            assert!(problem.message.contains(why), "{}", problem.message);
        }
    }

    #[test]
    fn what_came_with_the_form_counts_as_entered() {
        let folders = |all: &[(&str, &str)]| -> Folders {
            let all = all.iter().map(|(a, b)| ((*a).into(), (*b).into()));
            all.collect()
        };
        let program = |all: &[(&str, &str)]| Program {
            name: "Film finder".into(),
            address: String::new(),
            key: String::new(),
            reach: String::new(),
            hash: String::new(),
            folders: folders(all),
        };
        let before = program(&[("/a", "/1"), ("/b", "/2"), ("/c", "/3")]);
        let standing = Standing {
            learned: folders(&[("/a", "/1"), ("/b", "/2"), ("/c", "/9")]),
            ..Standing::default()
        };
        let wanted = WantedProgram {
            folders: folders(&[("/b", "/2")]),
            ..WantedProgram::default()
        };
        let after = [("/a", "/1"), ("/b", "/2"), ("/c", "/3"), ("/d", "/4")];
        let after = program(&after);
        // The last one is new, and nobody but the server has found it.
        let known = learned(Some(&before), &standing, &after, &wanted);
        assert_eq!(known, folders(&[("/a", "/1"), ("/d", "/4")]));
        // Somebody wrote it into the file, or its notes are lost.
        let known =
            learned(Some(&before), &Standing::default(), &before, &wanted);
        assert!(known.is_empty());
    }
}
