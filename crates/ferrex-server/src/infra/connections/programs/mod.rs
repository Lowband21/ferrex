//! Programs that put films and series into the library.
//!
//! Each of them can tell this server what it does, at an address with a key
//! of its own. It does not matter which program it is, or what its messages
//! look like: they only have to name a folder or a file. The scanner then
//! looks at the folder of that one title, long before it would come by
//! itself.
//!
//! Somebody enters in the program where to send them, and the messages show
//! what its folders are called here.

mod arrivals;
mod folders;
mod message;

use super::{
    ChangeError, Connections,
    file::{Entries, Entry},
    keys, reach,
};
use crate::infra::{
    app_state::AppState, errors::AppResult, folders::LibraryFolders,
};
use arrivals::Arrivals;
use axum::body::Bytes;
use chrono::{SecondsFormat, Utc};
use ferrex_console::{
    connections::{self as shared, EVENTS, Folder, Heard, WantedProgram},
    libraries::Kind,
};
use ferrex_core::{
    database::repositories::match_hints::MatchHints,
    domain::content_access::AuthorizedCorpus,
    types::{Library, LibraryId},
};
use ferrex_settings::catalog::network;
use folders::{Folders, Place, place};
use message::Message;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};
use tokio::{net::UdpSocket, task::spawn_blocking};
use tracing::warn;
use url::{Host, Url};

/// An address that belongs to no machine. The way there leads out of here.
const ELSEWHERE: &str = "http://192.0.2.1";

/// One of the programs, as the file has it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// What people call it.
    pub name: String,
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

impl Entry for Program {
    const GROUP: &'static str = "programs";

    fn check(&self) -> Result<(), String> {
        super::check_name(&self.name)?;
        if self.hash.is_empty() {
            return Err("It needs the `hash` of the key that it sends".into());
        }
        if !self.reach.is_empty() {
            reach::web_address(&self.reach)?;
        }
        keys::check_hash(&self.hash)?;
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
}

/// What the server knows about them while it runs.
#[derive(Debug, Default)]
pub(super) struct Live {
    arrivals: Arrivals,
    /// Two at once could take the same id.
    turn: tokio::sync::Mutex<()>,
}

/// What it has told so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Standing {
    /// Whether it brings films and series, as far as anybody knows.
    films: bool,
    series: bool,
    /// Folders that nobody has found here.
    folders: Vec<String>,
    /// What the server found out itself about their names here. What somebody
    /// entered counts more, so it has to tell the two apart.
    learned: Folders,
    last: Option<Last>,
}

impl Standing {
    /// What it brings, as far as anybody knows.
    fn brings(&self) -> Vec<Kind> {
        let films = self.films.then_some(Kind::Films);
        let series = self.series.then_some(Kind::Series);
        films.into_iter().chain(series).collect()
    }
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

impl Connections {
    /// Whether a key belongs to the program of this connection.
    pub fn is_program(&self, id: &str, key: &str) -> bool {
        let hash = keys::hash(key);
        self.now()
            .programs
            .get(id)
            .is_some_and(|one| one.hash == hash)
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
                version: None,
                address: String::new(),
                reach: program.reach.clone(),
                folders,
                hidden,
                heard_at: heard_at
                    .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
                heard_of: standing.last.and_then(|last| last.told(reader)),
                problem: None,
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

/// The libraries that may be scanned. Somebody else tells of a database that
/// does not answer.
async fn libraries(state: &AppState) -> Vec<Library> {
    let all = state.unit_of_work().libraries.list_libraries().await;
    let all = all.unwrap_or_default().into_iter();
    all.filter(|library| library.enabled).collect()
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
fn entered(wanted: &WantedProgram) -> Option<String> {
    let entered = wanted.reach.as_deref()?.trim().trim_end_matches('/');
    (!entered.is_empty()).then(|| entered.to_owned())
}

/// Where the program may find this server, the most likely first.
async fn places(state: &AppState, known: [Option<String>; 2]) -> Vec<String> {
    let mut places: Vec<String> = Vec::new();
    let way = way_to(state, ELSEWHERE).await;
    for place in known.into_iter().chain([way]).flatten() {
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
    Some(format!("{}://{here}", scheme(state)))
}

/// Whether an address means the machine itself that uses it, as `localhost`
/// does. In a container, that is only the container.
pub fn means_itself(address: &Url) -> bool {
    match address.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

/// Whether this server itself speaks `http` or `https`.
pub fn scheme(state: &AppState) -> &'static str {
    let certificate = state.settings().get(&network::CERTIFICATE);
    if certificate.is_some() {
        "https"
    } else {
        "http"
    }
}

/// What became of a connection that somebody made or changed.
#[derive(Debug)]
pub struct Connected {
    /// The id of the connection.
    pub id: String,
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
/// such a connection. `found_at` is where they found this server themselves.
pub async fn connect(
    state: &AppState,
    id: Option<&str>,
    wanted: &WantedProgram,
    found_at: Option<String>,
) -> Result<Connected, ChangeError> {
    let all = state.connections();
    let _turn = all.0.programs.turn.lock().await;
    let before = known(all, id)?;
    let known = before.as_ref();
    let reach = match entered(wanted) {
        Some(entered) => entered,
        None => {
            let known = [known.map(|known| known.reach.clone()), found_at];
            let places = places(state, known).await;
            places.into_iter().next().ok_or_else(|| {
                ChangeError::refused(
                    "Enter where the program finds Ferrex, such as \
                     http://192.168.1.5:3000",
                )
            })?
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
    let enter = key.map(|key| {
        let events = EVENTS.replace("{id}", &id);
        format!("{}{events}?apikey={key}", program.reach)
    });
    Ok(Connected { id, enter, before })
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
    }
    Ok(())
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
    forget(state, id).await;
    let left = format!(
        "{} does not know that yet. Delete the address of this server there \
         as well. It leads nowhere now",
        program.name
    );
    Ok((program, Some(left)))
}

async fn forget(state: &AppState, id: &str) {
    state.connections().forget_program(id);
    let hints = MatchHints::new(state.postgres().pool().clone(), id);
    if let Err(error) = hints.forget().await {
        warn!(%error, "cannot forget what a program said about its titles");
    }
}

/// Takes in what a program tells, in the address and in the body of its
/// message. Whoever sends it does not wait until that is done.
pub fn hear(state: &AppState, id: &str, address: Option<&str>, body: Bytes) {
    let all = state.connections();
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
            let lines = format!("hash = \"{HASH}\"\nfolders = {folders}\n");
            let all = written(home.path(), &lines);
            let problems = all.problems().into_iter().map(|one| one.message);
            let wanted = format!("`programs.films`: {what}");
            assert_eq!(problems.collect::<Vec<_>>(), [wanted]);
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
