//! What connects this server to other programs.
//!
//! What people decided about it lies in `connections.toml` in the server's
//! home, beside the settings, so that it outlives the database. What the
//! server noticed by itself, such as when a key was used last, lies in
//! `connections-seen.json`. It also keeps what it uses in
//! `.connections-in-use.toml`, and goes on with that when it starts and
//! somebody has made a mistake in the first one.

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
    connections::{CUT_OFF, LONGEST_NAME, Part},
    health::{Remedy, Weight},
};
use ferrex_core::domain::server_changes::Author;
use ferrex_settings::Problem;
use ferrexctl::util::is_mapped_itself;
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
use tokio::{task::spawn_blocking, time::MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// What people decided.
pub const FILE: &str = "connections.toml";
/// What the server uses, for a start with a mistake in that one.
pub const IN_USE: &str = ".connections-in-use.toml";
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
    /// Held by whoever changes something, however long the disk takes.
    changing: Mutex<InUse>,
    /// Held only for a moment, so that nobody who needs a connection waits
    /// for a disk.
    state: Mutex<State>,
    /// What was in the file before and after somebody edited it, until that
    /// is on record.
    edits: Mutex<Vec<[Arc<Contents>; 2]>>,
    seen: Mutex<Notes>,
    programs: Live,
}

/// What is written down as being in use.
#[derive(Debug)]
struct InUse {
    /// Nothing, if nobody knows.
    written: Option<Contents>,
    /// Whether the log says already that it cannot be written.
    told: bool,
}

#[derive(Debug, Clone, Default)]
struct State {
    now: Arc<Contents>,
    problems: Vec<Problem>,
    /// Whether the file says nothing at all because of a mistake.
    unread: bool,
    /// Tells whether someone touched the file. Before the first look, and
    /// after one that failed, nobody knows.
    touched: Option<Touched>,
}

/// When a file was written and how long it is. Nothing, if there is none.
type Touched = Option<(SystemTime, u64)>;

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
    /// A program cannot reach this server at any address that is known. This
    /// is for the person who can enter another one.
    #[error("{0}")]
    CutOff(String),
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
            ChangeError::Refused(_) | ChangeError::CutOff(_) => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            ChangeError::Gone => StatusCode::NOT_FOUND,
            ChangeError::Broken(_) => StatusCode::CONFLICT,
            ChangeError::Files { .. } => StatusCode::INSUFFICIENT_STORAGE,
        };
        let code = matches!(error, ChangeError::CutOff(_));
        Self {
            code: code.then_some(CUT_OFF),
            ..Self::new(status, error.to_string())
        }
    }
}

impl Connections {
    /// Reads the files in the server's home. One that is missing or broken
    /// is no reason to fail: the server has to start so that someone can see
    /// what is wrong. What has a mistake stays as it was in use before.
    pub fn open(home: &Path) -> Self {
        let seen = fs::read(home.join(SEEN)).ok();
        let seen = seen.and_then(|text| serde_json::from_slice(&text).ok());
        let seen = Notes {
            seen: seen.unwrap_or_default(),
            new: false,
        };
        let written = last_in_use(home);
        let mut state = State {
            now: Arc::new(written.clone().unwrap_or_default()),
            ..State::default()
        };
        let all = Self(Arc::new(Inner {
            home: home.to_path_buf(),
            writing: Mutex::default(),
            changing: Mutex::new(InUse {
                written,
                told: false,
            }),
            state: Mutex::default(),
            edits: Mutex::default(),
            seen: Mutex::new(seen),
            programs: Live::default(),
        }));
        // First as it was, so that it shows what has gone from the file since.
        all.keep(state.clone(), false);
        all.read(&mut state);
        all.keep(state, false);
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

    /// The same, for whoever can correct it.
    fn mistakes(&self) -> Vec<Found> {
        let state = self.state().clone();
        let until = if state.unread {
            // Nobody can tell what was removed.
            "everything goes on as before, even if it was removed from the \
             file"
        } else {
            "the server goes on with what it had"
        };
        let problems = state.problems.into_iter();
        let found = problems.map(|problem| Found {
            // It stays the same one when a line is added above it.
            key: format!("connection:{}", problem.message),
            weight: Weight::Attention,
            title: format!("{} has a mistake", problem.place),
            detail: format!(
                "{}. Until that is corrected, {until}.",
                capital(&problem.message)
            ),
            remedy: Some(Remedy::OpenConnections { one: None }),
            unnamed: None,
        });
        found.collect()
    }

    /// Changes something and writes it down, or does neither.
    pub fn change<T>(
        &self,
        how: impl FnOnce(&mut Contents) -> Result<T, ChangeError>,
    ) -> Result<T, ChangeError> {
        self.save(how, false)
    }

    /// Writes down what the server found out by itself. What somebody edited
    /// in the same entry stays, even if it does not count because of a mistake.
    fn learn<T>(
        &self,
        how: impl FnOnce(&mut Contents) -> Result<T, ChangeError>,
    ) -> Result<T, ChangeError> {
        self.save(how, true)
    }

    /// Finds out whether anything can be changed, before somebody touches
    /// another program for it.
    fn can_change(&self) -> Result<(), ChangeError> {
        let mounts = fs::read_to_string("/proc/self/mountinfo");
        self.can_change_with(&mounts.unwrap_or_default())
    }

    /// The same, going by what is mapped into this container.
    fn can_change_with(&self, mounts: &str) -> Result<(), ChangeError> {
        let _changing = lock(&self.0.changing);
        let path = self.path();
        if !path.exists() {
            return Ok(());
        }
        let now = self.now();
        self.rewritten(&now, &now, false)?;
        let home = self.0.home.canonicalize();
        if home.is_ok_and(|home| is_mapped_itself(mounts, &home.join(FILE))) {
            let why = "only this file is mapped. Map its whole folder instead";
            return Err(failed(&path, io::Error::other(why)));
        }
        // Whoever has the file open must not hear that it is another one now.
        let path = self.0.home.join(IN_USE);
        let kept = file::in_use(&self.kept());
        replace(&path, &kept).map_err(|why| failed(&path, why))
    }

    fn save<T>(
        &self,
        how: impl FnOnce(&mut Contents) -> Result<T, ChangeError>,
        by_itself: bool,
    ) -> Result<T, ChangeError> {
        let mut in_use = lock(&self.0.changing);
        let mut state = self.state().clone();
        // A hand edit that nobody noticed yet must not be written over.
        let edited = self.read(&mut state);
        self.keep(state.clone(), edited);
        let mut new = Contents::clone(&state.now);
        let done = how(&mut new)?;
        if new == *state.now {
            return Ok(done);
        }
        let text = self.rewritten(&state.now, &new, by_itself)?;
        let path = self.path();
        fs::create_dir_all(&self.0.home)
            .and_then(|()| replace(&path, &text))
            .map_err(|why| failed(&path, why))?;
        // It counts from now on, whatever the disk says next.
        state.now = Arc::new(new);
        self.keep(state.clone(), false);
        state.touched = None;
        let edited = self.read(&mut state);
        self.keep(state, edited);
        self.write_in_use(&mut in_use);
        Ok(done)
    }

    /// The text of the file with what is different in `to`.
    fn rewritten(
        &self,
        from: &Contents,
        to: &Contents,
        by_itself: bool,
    ) -> Result<String, ChangeError> {
        let path = self.path();
        let old = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(failed(&path, error)),
        };
        file::rewrite(&old, FILE, from, to, by_itself)
            .map_err(ChangeError::Broken)
    }

    /// Notices when someone edited the file, and says whether that changed
    /// anything.
    pub fn refresh(&self) -> bool {
        // A disk can take minutes to answer. So the file is read into a copy,
        // and nobody who needs a connection waits for it.
        let mut state = self.state().clone();
        let before = Arc::clone(&state.now);
        let edited = self.read(&mut state);
        // Whoever changed something meanwhile has read the file as well, and
        // what they wrote is no edit.
        let mut in_use = lock(&self.0.changing);
        if !Arc::ptr_eq(&self.state().now, &before) {
            return false;
        }
        self.keep(state, edited);
        self.write_in_use(&mut in_use);
        edited
    }

    /// What is in use, and the programs that the server still has to part
    /// from. If it stops before that, it does so after the next start.
    fn kept(&self) -> Contents {
        let mut all = Contents::clone(&self.now());
        all.programs.extend(lock(&self.0.programs.leaving).clone());
        all
    }

    /// Writes that down, if something else is written there.
    fn write_in_use(&self, in_use: &mut InUse) {
        let kept = self.kept();
        if in_use.written.as_ref() == Some(&kept) {
            return;
        }
        let path = self.0.home.join(IN_USE);
        match replace(&path, &file::in_use(&kept)) {
            Ok(()) => {
                *in_use = InUse {
                    written: Some(kept),
                    told: false,
                };
            }
            Err(error) => {
                // A key that was revoked since must not come back from there.
                let _ = fs::remove_file(&path);
                in_use.written = None;
                if !std::mem::replace(&mut in_use.told, true) {
                    warn!(
                        %error,
                        "cannot write {IN_USE}. If the server starts with a \
                         mistake in {FILE}, it does not know what was there"
                    );
                }
            }
        }
    }

    /// Lets everybody have what was read. If somebody `edited` it by hand,
    /// that still has to get on record.
    fn keep(&self, new: State, edited: bool) {
        let mut state = self.state();
        if !Arc::ptr_eq(&state.now, &new.now) {
            let keys = new.now.programs.values().map(|one| &*one.key);
            let secrets = new.now.targets.values();
            let secrets = secrets.flat_map(Target::secrets).chain(keys);
            log::remember("connections", secrets.map(str::to_owned));
            let mut leaving = lock(&self.0.programs.leaving);
            leaving.extend(state.now.programs.clone());
            leaving.retain(|id, _| !new.now.programs.contains_key(id));
        }
        if edited {
            let edit = [Arc::clone(&state.now), Arc::clone(&new.now)];
            lock(&self.0.edits).push(edit);
        }
        *state = new;
    }

    /// Reads the file if it is not the one it knows, and says whether that
    /// changed anything.
    fn read(&self, state: &mut State) -> bool {
        let path = self.path();
        let about = fs::metadata(&path).ok();
        let touched = about.and_then(|a| Some((a.modified().ok()?, a.len())));
        if state.touched == Some(touched) {
            return false;
        }
        state.touched = Some(touched);
        let read = match fs::read_to_string(&path) {
            Ok(text) => {
                keep_private(&path);
                file::read(&text, FILE, &state.now)
            }
            // Whoever removes the file is rid of everything in it.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Ok(Default::default())
            }
            Err(error) => {
                // Nobody knows what is in it, so the next look tries again.
                state.touched = None;
                Err(Problem {
                    place: FILE.into(),
                    message: format!("cannot be read: {error}"),
                })
            }
        };
        state.unread = read.is_err();
        match read {
            Ok((new, problems)) => {
                state.problems = problems;
                let changed = new != *state.now;
                state.now = Arc::new(new);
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

/// What the server used last, or nothing, if nobody can tell.
fn last_in_use(home: &Path) -> Option<Contents> {
    let text = match fs::read_to_string(home.join(IN_USE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        text => text.ok()?,
    };
    let last = file::read(&text, IN_USE, &Contents::default());
    last.ok().map(|(all, _)| all)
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
        aside(&all, Connections::refresh).await;
        take_in_edits(&state).await;
        if look % LOOKS == 0 {
            aside(&all, Connections::write_down).await;
        }
    }
    aside(&all, Connections::write_down).await;
}

/// Works on the files where nobody else has to wait for the disk.
async fn aside<T: Send + 'static>(
    all: &Connections,
    work: fn(&Connections) -> T,
) {
    let all = all.clone();
    // If it breaks off, the log has it already.
    let _ = spawn_blocking(move || work(&all)).await;
}

/// Goes on from what somebody changed in the file by hand, and puts it on
/// record.
async fn take_in_edits(state: &AppState) {
    let all = state.connections();
    let edits = std::mem::take(&mut *lock(&all.0.edits));
    if edits.is_empty() {
        return;
    }
    info!("{FILE} was edited");
    all.look_soon();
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
    let mut found = state.connections().mistakes();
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

fn failed(path: &Path, source: io::Error) -> ChangeError {
    let path = path.display().to_string();
    ChangeError::Files { path, source }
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

    /// Does something while the disk hangs, and something else `meanwhile`.
    /// A pipe says nothing until somebody writes into it.
    #[cfg(target_os = "linux")]
    fn while_the_disk_hangs<T: Send>(
        all: &Connections,
        slow: impl FnOnce() -> T + Send,
        meanwhile: impl FnOnce(),
    ) -> T {
        use rustix::fs::{CWD, Mode, mkfifoat};
        use std::io::Write;
        let path = all.path();
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        mkfifoat(CWD, &path, Mode::RWXU).unwrap();
        std::thread::scope(|threads| {
            let slow = threads.spawn(slow);
            // Goes on once the other one waits for what is in the file.
            let mut pipe = fs::File::options().write(true).open(&path).unwrap();
            fs::remove_file(&path).unwrap();
            edit(all, &text);
            assert!(all.0.state.try_lock().is_ok(), "everybody has to wait");
            meanwhile();
            pipe.write_all(text.as_bytes()).unwrap();
            drop(pipe);
            slow.join().unwrap()
        })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_key_stays_revoked_however_long_the_disk_takes() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        let revoke = || all.revoke_key(&made.id).map(drop).unwrap();
        assert!(!while_the_disk_hangs(&all, || all.refresh(), revoke));
        assert!(all.find_key(&made.key).is_none());

        // Whoever revokes it waits for the disk, and nobody else does.
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        while_the_disk_hangs(&all, || all.revoke_key(&made.id), || ()).unwrap();
        assert!(all.find_key(&made.key).is_none());
    }

    #[test]
    fn what_the_server_writes_is_no_edit() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        // The file says it already, and the server has not got further.
        let changing = lock(&all.0.changing);
        edit(&all, "");
        std::thread::scope(|threads| {
            let looks = threads.spawn(|| all.refresh());
            std::thread::sleep(Duration::from_millis(50));
            assert!(all.find_key(&made.key).is_some(), "not yet");
            let mut state = all.state().clone();
            all.read(&mut state);
            all.keep(state, false);
            drop(changing);
            assert!(!looks.join().unwrap());
        });
        assert!(all.find_key(&made.key).is_none());
        assert_eq!(lock(&all.0.edits).len(), 0);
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
    fn a_file_that_could_not_be_read_is_read_later() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        let text = fs::read(all.path()).unwrap();
        let at = SystemTime::now() + LOOK;
        let write = |text: &[u8]| {
            fs::write(all.path(), text).unwrap();
            let file = fs::File::options().append(true).open(all.path());
            file.unwrap().set_modified(at).unwrap();
        };
        // As long as before, but no text, as from a disk with a fault.
        write(&vec![0xff; text.len()]);
        assert!(!all.refresh());
        let why = all.problems().remove(0).message;
        assert!(why.starts_with("cannot be read"), "{why}");
        assert!(all.find_key(&made.key).is_some(), "nobody revoked it");

        write(&text);
        all.refresh();
        assert_eq!(all.problems(), []);

        // Whoever removes one that nobody can read is rid of it as well.
        write(&vec![0xff; text.len()]);
        let later = Connections::open(home.path());
        assert!(later.find_key(&made.key).is_some());
        fs::remove_file(all.path()).unwrap();
        assert!(later.refresh());
        assert!(later.find_key(&made.key).is_none());
        assert_eq!(later.problems(), []);
    }

    #[test]
    fn a_mistake_changes_nothing_after_a_restart_either() {
        let home = tempfile::tempdir().unwrap();
        let start = || Connections::open(home.path());
        let all = start();
        let make = |name: &str| all.make_key(&wanted(name), anna()).unwrap();
        let (kept, revoked) = (make("Homepage"), make("Script"));
        let in_use = home.path().join(IN_USE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let about = fs::metadata(&in_use).unwrap();
            assert_eq!(about.permissions().mode() & 0o777, 0o600);
        }

        // One entry has a mistake, and the other one is gone.
        let text = fs::read_to_string(all.path()).unwrap();
        let (first, _) = text.split_once("[keys.script-").unwrap();
        edit(&all, &first.replace("\"look\"", "\"lok\""));
        let later = start();
        let (_, key) = later.find_key(&kept.key).unwrap();
        assert_eq!(key.made_by, Some(anna()), "it still falls with her");
        assert!(later.find_key(&revoked.key).is_none());
        let what = later.mistakes().remove(0).detail;
        assert!(what.ends_with("goes on with what it had."), "{what}");

        // It stays gone when the file as a whole is of no use.
        later.refresh();
        edit(&all, "[keys");
        let later = start();
        assert!(later.find_key(&kept.key).is_some());
        assert!(later.find_key(&revoked.key).is_none());
        let what = later.mistakes().remove(0).detail;
        assert!(what.ends_with("was removed from the file."), "{what}");

        // Whoever removes the file is rid of everything in it.
        fs::remove_file(all.path()).unwrap();
        let later = start();
        assert!(later.find_key(&kept.key).is_none());
        assert_eq!(later.problems(), []);
        later.refresh();
        let text = fs::read_to_string(in_use).unwrap();
        assert!(!text.contains("sha256"), "{text}");
    }

    #[test]
    fn a_full_disk_brings_back_no_key_that_was_revoked() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let made = all.make_key(&wanted("Homepage"), anna()).unwrap();
        let in_use = home.path().join(IN_USE);
        assert!(in_use.exists());
        // Something is in the way.
        let way = in_use.with_extension("new");
        fs::create_dir(&way).unwrap();
        all.revoke_key(&made.id).unwrap();
        edit(&all, "[keys");
        let later = Connections::open(home.path());
        assert!(later.find_key(&made.key).is_none());
        // It is written as soon as that works again.
        fs::remove_dir(&way).unwrap();
        all.refresh();
        assert!(in_use.exists());
    }

    #[test]
    fn a_file_that_is_mapped_by_itself_cannot_be_changed() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        all.make_key(&wanted("Homepage"), anna()).unwrap();
        let folder = home.path().canonicalize().unwrap();
        let mapped = |place: &Path| {
            let place = place.display();
            all.can_change_with(&format!(
                "1207 1201 259:2 /srv/x {place} rw - ext4 /dev/sda2 rw\n"
            ))
        };
        mapped(&folder).unwrap();
        let why = mapped(&folder.join(FILE)).unwrap_err().to_string();
        assert!(why.ends_with("Map its whole folder instead"), "{why}");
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
