//! What connects this server to other programs.
//!
//! What people decided about it lies in `connections.toml` in the server's
//! home, beside the settings, so that it outlives the database. What the
//! server noticed by itself, such as when a key was used last, lies in
//! `connections-seen.json`.

mod described;
pub mod file;
pub mod keys;
pub mod notify;
pub mod programs;
mod reach;

pub use described::restored_keys;

use crate::infra::{
    app_state::AppState, config::store::replace, errors::AppError, log,
    needs::Found,
};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use ferrex_console::{
    capital,
    connections::{LONGEST_NAME, Part},
    health::{Remedy, Weight},
};
use ferrex_core::domain::server_changes::Author;
use ferrex_settings::Problem;
use file::Contents;
use keys::{LETTERS, Use};
use notify::{
    Target,
    post::{Delivery, Letter},
    watch::Told,
};
use programs::{Live, Standing};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};
use thiserror::Error;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

const FILE: &str = "connections.toml";
const SEEN: &str = "connections-seen.json";
/// How often the server looks whether someone edited the file.
const LOOK: Duration = Duration::from_secs(2);
/// After so many looks it writes down what it noticed.
const LOOKS: u32 = 30;

/// Everything that is connected, and the files it lies in.
#[derive(Debug, Clone)]
pub struct Connections(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    home: PathBuf,
    /// Held while the notes are written. Everybody who writes them uses the
    /// same file beside them, and an older text must not come last.
    writing: Mutex<()>,
    state: Mutex<State>,
    seen: Mutex<Notes>,
    programs: Live,
}

#[derive(Debug, Clone, Default)]
struct State {
    now: Arc<Contents>,
    problems: Vec<Problem>,
    /// Tells whether someone touched the file.
    touched: Option<(SystemTime, u64)>,
    /// What was in the file before and after somebody edited it, until that
    /// is on record.
    edits: Vec<[Arc<Contents>; 2]>,
}

#[derive(Debug, Default)]
struct Notes {
    seen: Seen,
    /// Whether the file does not have all of it yet.
    new: bool,
}

/// What the server noticed. Losing it does no harm.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    /// When each key was used last.
    keys: BTreeMap<String, Use>,
    /// Messages that did not arrive yet, the oldest first.
    letters: Vec<Letter>,
    /// How it goes with each place that messages go to.
    deliveries: BTreeMap<String, Delivery>,
    /// What needed somebody and was told, by the key of the need.
    told: BTreeMap<String, Told>,
    /// Sign-ins up to then were told.
    devices_until: Option<DateTime<Utc>>,
    /// New titles up to then were told.
    titles_until: Option<DateTime<Utc>>,
    /// When each program told of something last.
    programs: BTreeMap<String, DateTime<Utc>>,
    /// How it goes with each of them.
    standing: BTreeMap<String, Standing>,
    /// The key that TMDB refused last, as a hash. It lies beside what was
    /// told, so that nobody hears that this is over because of a start.
    refused_key: Option<String>,
}

/// Why nothing was changed.
#[derive(Debug, Error)]
pub enum ChangeError {
    /// It makes no sense. This is for the person who wants it.
    #[error("{0}")]
    Refused(String),
    /// Somebody else removed it in the meantime.
    #[error("It is not there any more")]
    Gone,
    /// The file was edited by hand and is not readable at the moment.
    #[error("Correct {} first: it {}", .0.place, .0.message)]
    Broken(Problem),
    /// The file cannot be written.
    #[error("It cannot be saved, because {path} cannot be written: {source}")]
    Files {
        /// The file.
        path: String,
        /// What went wrong.
        source: io::Error,
    },
}

impl ChangeError {
    fn refused(why: &str) -> Self {
        Self::Refused(why.into())
    }
}

impl From<ChangeError> for AppError {
    fn from(error: ChangeError) -> Self {
        let status = match &error {
            ChangeError::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ChangeError::Gone => StatusCode::NOT_FOUND,
            ChangeError::Broken(_) => StatusCode::CONFLICT,
            ChangeError::Files { .. } => StatusCode::INSUFFICIENT_STORAGE,
        };
        Self::new(status, error.to_string())
    }
}

impl Connections {
    /// Reads the files in the server's home. One that is missing or broken
    /// is no reason to fail: the server has to start so that someone can see
    /// what is wrong.
    pub fn open(home: &Path) -> Self {
        let seen = fs::read(home.join(SEEN)).ok();
        let seen = seen.and_then(|text| serde_json::from_slice(&text).ok());
        let seen = Notes {
            seen: seen.unwrap_or_default(),
            new: false,
        };
        let all = Self(Arc::new(Inner {
            home: home.to_path_buf(),
            writing: Mutex::default(),
            state: Mutex::default(),
            seen: Mutex::new(seen),
            programs: Live::default(),
        }));
        all.read(&mut all.state());
        all
    }

    /// The file that people may edit.
    pub fn path(&self) -> PathBuf {
        self.0.home.join(FILE)
    }

    /// Everything as it is now. Do not keep it: it can change.
    pub fn now(&self) -> Arc<Contents> {
        Arc::clone(&self.state().now)
    }

    /// What in the file cannot be used.
    pub fn problems(&self) -> Vec<Problem> {
        self.state().problems.clone()
    }

    /// Changes something and writes it down, or does neither.
    pub fn change<T>(
        &self,
        how: impl FnOnce(&mut Contents) -> Result<T, ChangeError>,
    ) -> Result<T, ChangeError> {
        let mut state = self.state();
        // A hand edit that nobody noticed yet must not be written over.
        self.take_edits(&mut state);
        let mut new = Contents::clone(&state.now);
        let done = how(&mut new)?;
        if new == *state.now {
            return Ok(done);
        }
        let path = self.path();
        let failed = |source| {
            let path = path.display().to_string();
            ChangeError::Files { path, source }
        };
        let old = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(failed(error)),
        };
        let text = file::rewrite(&old, FILE, &state.now, &new)
            .map_err(ChangeError::Broken)?;
        fs::create_dir_all(&self.0.home).map_err(failed)?;
        replace(&path, &text).map_err(failed)?;
        state.touched = None;
        self.read(&mut state);
        Ok(done)
    }

    /// Notices when someone edited the file, and says whether that changed
    /// anything.
    pub fn refresh(&self) -> bool {
        // A disk can take minutes to answer. So the file is read into a copy,
        // and nobody who needs a connection waits for it.
        let mut copy = self.state().clone();
        let before = Arc::clone(&copy.now);
        let edited = self.take_edits(&mut copy);
        let mut state = self.state();
        if Arc::ptr_eq(&state.now, &before) {
            *state = copy;
            return edited;
        }
        // What was changed meanwhile is newer than the copy, and the log has
        // to learn its keys and passwords once more.
        state.touched = None;
        self.take_edits(&mut state)
    }

    /// Reads the file if somebody edited it, and remembers what that changed.
    fn take_edits(&self, state: &mut State) -> bool {
        let before = Arc::clone(&state.now);
        let edited = self.read(state);
        if edited {
            state.edits.push([before, Arc::clone(&state.now)]);
        }
        edited
    }

    /// Reads the file if it is not the one it knows.
    fn read(&self, state: &mut State) -> bool {
        let path = self.path();
        let about = fs::metadata(&path).ok();
        let touched = about.and_then(|a| Some((a.modified().ok()?, a.len())));
        if touched == state.touched {
            return false;
        }
        state.touched = touched;
        let read = match fs::read_to_string(&path) {
            Ok(text) => {
                keep_private(&path);
                file::read(&text, FILE, &state.now)
            }
            // Whoever removes the file is rid of everything in it.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Ok(Default::default())
            }
            Err(error) => Err(Problem {
                place: FILE.into(),
                message: format!("cannot be read: {error}"),
            }),
        };
        match read {
            Ok((new, problems)) => {
                state.problems = problems;
                let changed = new != *state.now;
                state.now = Arc::new(new);
                let keys = state.now.programs.values().map(|one| &*one.key);
                let secrets = state.now.targets.values();
                let secrets = secrets.flat_map(Target::secrets).chain(keys);
                log::remember("connections", secrets.map(str::to_owned));
                changed
            }
            // What was there before is still what people chose.
            Err(problem) => {
                state.problems = vec![problem];
                false
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.0.state)
    }

    /// Looks at what the server noticed.
    fn seen<T>(&self, look: impl FnOnce(&Seen) -> T) -> T {
        look(&lock(&self.0.seen).seen)
    }

    /// Adds to what the server noticed, if `how` finds anything to add.
    fn note(&self, how: impl FnOnce(&mut Seen) -> bool) {
        let mut notes = lock(&self.0.seen);
        let new = how(&mut notes.seen);
        notes.new |= new;
    }

    /// Whether TMDB refuses this key, as far as anybody knows. `says` is what
    /// it answers right now. Without an answer, what it said last still
    /// counts, also after a start.
    pub(crate) fn tmdb_refuses(&self, key: &str, says: Option<bool>) -> bool {
        let key = keys::hash(key);
        let mut refused = false;
        self.note(|seen| {
            refused = says.unwrap_or(seen.refused_key.as_ref() == Some(&key));
            let now = refused.then_some(key);
            let new = seen.refused_key != now;
            seen.refused_key = now;
            new
        });
        refused
    }

    /// Writes down what was noticed since the last time.
    pub fn write_down(&self) {
        let _writing = lock(&self.0.writing);
        let text = {
            let mut notes = lock(&self.0.seen);
            if !std::mem::take(&mut notes.new) {
                return;
            }
            serde_json::to_string_pretty(&notes.seen)
        };
        let home = &self.0.home;
        let written = text
            .map_err(io::Error::from)
            .and_then(|text| fs::create_dir_all(home).map(|()| text))
            .and_then(|text| replace(&home.join(SEEN), &text));
        if let Err(error) = written {
            warn!(%error, "cannot write {SEEN}");
            lock(&self.0.seen).new = true;
        }
    }
}

/// Notices edits of the file until the server stops, and writes down now and
/// then what the server noticed.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let all = state.connections().clone();
    let mut looks = tokio::time::interval(LOOK);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    for look in 1_u32.. {
        tokio::select! {
            () = stop.cancelled() => break,
            _ = looks.tick() => {}
        }
        if all.refresh() {
            info!("{FILE} was edited");
            all.0.programs.changed.notify_one();
        }
        record_edits(&state).await;
        if look % LOOKS == 0 {
            all.write_down();
        }
    }
    all.write_down();
}

/// Puts on record what somebody changed in the file by hand.
async fn record_edits(state: &AppState) {
    let edits = std::mem::take(&mut state.connections().state().edits);
    let changes = edits
        .iter()
        .flat_map(|[before, after]| described::by_hand(before, after));
    let database = state.postgres();
    for change in changes.collect::<Vec<_>>() {
        // Nobody knows who it was, and nobody waits for an answer. The log
        // has it when this fails.
        let _ = Author::default().record(database.pool(), change).await;
    }
}

/// What needs somebody, if the database answers.
pub(crate) async fn needs(state: &AppState) -> Option<Vec<Found>> {
    let problems = state.connections().problems().into_iter();
    let mut found: Vec<_> = problems
        .map(|problem| Found {
            // It stays the same one when a line is added above it.
            key: format!("connection:{}", problem.message),
            weight: Weight::Attention,
            title: format!("{} has a mistake", problem.place),
            detail: format!(
                "{}. The server goes on with what it had.",
                capital(&problem.message)
            ),
            remedy: Some(Remedy::OpenConnections { one: None }),
            unnamed: None,
        })
        .collect();
    found.extend(keys::needs(state).await?);
    found.extend(notify::post::needs(state.connections()));
    found.extend(programs::needs(state.connections()));
    Some(found)
}

/// Leads to a connection in the console.
fn opens(part: Part, id: &str) -> Option<Remedy> {
    Some(Remedy::OpenConnections {
        one: Some((part, id.to_owned())),
    })
}

/// Whether people would take two names for the same.
fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

fn check_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("It needs a name".into());
    }
    if name.chars().count() > LONGEST_NAME {
        return Err(format!("Its name is longer than {LONGEST_NAME} letters"));
    }
    if name.chars().any(char::is_control) {
        return Err("Its name has to be a single line".into());
    }
    Ok(())
}

/// A name for addresses and for the file. It says what it is about, and
/// what comes later never has the same one.
fn new_id(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let name = name.to_lowercase();
    let words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let words: String = words.join("-").chars().take(24).collect();
    let mut random = rand::rng();
    loop {
        let mark: String = (0..4)
            .map(|_| LETTERS[random.random_range(0..LETTERS.len())] as char)
            .collect();
        let id = match words.trim_end_matches('-') {
            "" => mark,
            words => format!("{words}-{mark}"),
        };
        if !taken(&id) {
            return id;
        }
    }
}

/// A file that somebody made by hand may be open to others, and it holds
/// what opens doors.
fn keep_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).map(|about| about.permissions().mode());
        if mode.is_ok_and(|mode| mode & 0o077 != 0) {
            let private = fs::Permissions::from_mode(0o600);
            if let Err(error) = fs::set_permissions(path, private) {
                warn!(%error, "others can read {}", path.display());
            }
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::config::store::Author;
    use ferrex_console::connections::{May, WantedKey};

    fn wanted(name: &str) -> WantedKey {
        WantedKey {
            name: name.into(),
            may: May::Look,
        }
    }

    fn anna() -> Author {
        Author {
            id: None,
            name: "Anna".into(),
        }
    }

    fn edit(all: &Connections, text: &str) {
        fs::write(all.path(), text).unwrap();
        // Some file systems only know whole seconds.
        let file = fs::File::options().append(true).open(all.path()).unwrap();
        file.set_modified(SystemTime::now() + LOOK).unwrap();
    }

    #[test]
    fn a_key_outlives_everything_but_being_revoked() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted(" Homepage "), anna()).unwrap();
        assert!(made.id.starts_with("homepage-"), "{}", made.id);
        let again = all.make_key(&wanted("HOMEPAGE"), anna());
        assert!(matches!(again, Err(ChangeError::Refused(_))));
        let text = fs::read_to_string(all.path()).unwrap();
        assert!(!text.contains(&made.key), "only its hash is kept");
        let now = Utc::now();
        let how = Use {
            at: now,
            from: None,
            by: Some("curl/8".into()),
        };
        all.key_was_used(&made.id, how.clone());
        all.write_down();

        let later = Connections::open(home.path());
        let (id, key) = later.find_key(&made.key).unwrap();
        assert_eq!((id, &*key.name), (made.id.clone(), "Homepage"));
        assert_eq!(later.last_use(&made.id), Some(how));
        assert!(later.find_key(&made.key[1..]).is_none());
        later.revoke_key(&made.id).unwrap();
        assert!(later.find_key(&made.key).is_none());
        assert_eq!(later.last_use(&made.id), None);
        // The first one did not hear of it, as after an edit by hand.
        assert!(all.refresh() && all.find_key(&made.key).is_none());
        let gone = all.revoke_key(&made.id);
        assert!(matches!(gone, Err(ChangeError::Gone)));
    }

    /// A pipe says nothing until somebody writes into it, like a disk that
    /// hangs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_key_stays_revoked_however_long_the_disk_takes() {
        use rustix::fs::{CWD, Mode, mkfifoat};
        use std::io::Write;
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        let path = all.path();
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        mkfifoat(CWD, &path, Mode::RWXU).unwrap();
        std::thread::scope(|threads| {
            let looks = threads.spawn(|| all.refresh());
            // Goes on once the other one waits for what is in the file.
            let mut pipe = fs::File::options().write(true).open(&path).unwrap();
            assert!(all.0.state.try_lock().is_ok(), "everybody has to wait");
            fs::remove_file(&path).unwrap();
            edit(&all, &text);
            all.revoke_key(&made.id).unwrap();
            pipe.write_all(text.as_bytes()).unwrap();
            drop(pipe);
            assert!(!looks.join().unwrap());
        });
        assert!(all.find_key(&made.key).is_none());
    }

    #[test]
    fn what_was_noticed_gets_into_the_file_in_the_end() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        let used = |by: &str| {
            let how = Use {
                at: Utc::now(),
                from: None,
                by: Some(by.into()),
            };
            all.key_was_used(&made.id, how.clone());
            Some(how)
        };
        let written = || Connections::open(home.path()).last_use(&made.id);
        // Something is in the way, and nothing new happens after that.
        let how = used("curl/8");
        let way = home.path().join(SEEN).with_extension("new");
        fs::create_dir(&way).unwrap();
        all.write_down();
        assert_eq!(written(), None);
        fs::remove_dir(&way).unwrap();
        all.write_down();
        assert_eq!(written(), how);

        // Whoever waits for another one writes what is true after that.
        let writing = lock(&all.0.writing);
        used("curl/9");
        let last = std::thread::scope(|scope| {
            scope.spawn(|| all.write_down());
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(written(), how);
            let last = used("curl/10");
            drop(writing);
            last
        });
        assert_eq!(written(), last);
    }

    #[test]
    fn a_refused_key_stays_refused_until_tmdb_says_otherwise() {
        let home = tempfile::tempdir().unwrap();
        let start = || Connections::open(home.path());
        let (key, another) = ("the-first-key", "another-key");
        let all = start();
        assert!(!all.tmdb_refuses(key, None), "nobody has asked yet");
        assert!(all.tmdb_refuses(key, Some(true)));
        assert!(all.tmdb_refuses(key, None));
        all.write_down();
        let text = fs::read_to_string(home.path().join(SEEN)).unwrap();
        assert!(!text.contains(key), "{text}");

        let all = start();
        assert!(all.tmdb_refuses(key, None), "a start is no answer");
        assert!(!all.tmdb_refuses(another, None), "it may be the right one");
        let all = start();
        assert!(!all.tmdb_refuses(key, Some(false)));
        assert!(!all.tmdb_refuses(key, None));
    }

    #[test]
    fn a_mistake_in_the_file_changes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        let text = fs::read_to_string(all.path()).unwrap();

        edit(&all, &text.replacen(']', "", 1));
        assert!(!all.refresh());
        assert!(all.find_key(&made.key).is_some());
        assert_eq!(all.problems().len(), 1);
        let other = all.make_key(&wanted("Script"), anna());
        assert!(matches!(other, Err(ChangeError::Broken(_))), "{other:?}");

        edit(&all, &text);
        all.make_key(&wanted("Script"), anna()).unwrap();
        assert_eq!(all.problems(), []);
        assert_eq!(all.now().keys.len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let open = fs::Permissions::from_mode(0o644);
            fs::set_permissions(all.path(), open).unwrap();
            edit(&all, &text);
            assert!(all.refresh());
            let about = fs::metadata(all.path()).unwrap();
            assert_eq!(about.permissions().mode() & 0o777, 0o600);
        }
    }
}
