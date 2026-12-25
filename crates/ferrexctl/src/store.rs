//! The server's settings on disk.
//!
//! What must outlive the database lies in one folder, the server's home:
//!
//! - `ferrex.toml` has what was set in the console or by hand
//! - `secrets.toml` has keys and passwords, readable only for the server
//! - `history.jsonl` has who changed what, and when
//!
//! The server keeps more there, such as `connections.toml`.
//!
//! What the system around the server declares is never written here. It is
//! read from the environment and from the file `FERREX_DECLARED_SETTINGS`
//! names.

use crate::older;
use chrono::{DateTime, Utc};
use ferrex_settings::{
    Declared, Layer, Problem, Setting, Settings, Value, catalog,
    change::{self, Change, Checked, Refusal},
    environment, file,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, ErrorKind, Write},
    mem,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError},
    time::SystemTime,
};
use thiserror::Error;
use uuid::Uuid;

const SETTINGS: &str = "ferrex.toml";
const SECRETS: &str = "secrets.toml";
const HISTORY: &str = "history.jsonl";
/// What the server uses, for a start with a mistake in the first two.
const IN_USE: &str = ".settings-in-use.toml";
/// Older entries go once there are twice as many.
const HISTORY_LENGTH: usize = 1_000;

/// The folder for everything that must outlive the database.
///
/// `FERREX_CONFIG_DIR` names it. Otherwise it is the state folder systemd
/// gives the service, or `/config` in a container.
pub fn home() -> PathBuf {
    let named = |name| env::var_os(name).filter(|path| !path.is_empty());
    if let Some(path) = named("FERREX_CONFIG_DIR") {
        return path.into();
    }
    if let Some(folders) = named("STATE_DIRECTORY")
        && let Some(first) = env::split_paths(&folders).next()
    {
        return first;
    }
    let container = Path::new("/config");
    if container.is_dir() {
        return container.into();
    }
    let user = named("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| named("HOME").map(|home| Path::new(&home).join(".config")));
    user.unwrap_or_default().join("ferrex-server")
}

/// Who changed something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    /// The account, if it was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    /// What to call them.
    pub name: String,
}

/// Changes that were made together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Its number, which only grows.
    pub id: u64,
    /// When it happened.
    pub at: DateTime<Utc>,
    /// Who did it.
    pub by: Author,
    /// What changed.
    pub steps: Vec<Step>,
}

/// One setting before and after. `None` means it was not set, so that the
/// system's value or the default held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// The setting.
    pub key: String,
    /// What was set before.
    pub from: Option<Value>,
    /// What was set afterwards.
    pub to: Option<Value>,
    /// Set for a secret, whose values are left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

/// Why nothing was changed.
#[derive(Debug, Error)]
pub enum ChangeError {
    /// Someone else changed the settings in the meantime.
    #[error("the settings changed in the meantime")]
    Outdated,
    /// Someone edited the files, and that is not known yet. After
    /// [`Store::refresh`] it is.
    #[error("the settings files were edited in the meantime")]
    Edited,
    /// Some of the changes cannot be made.
    #[error("{} of the changes cannot be made", .0.len())]
    Refused(Vec<Refusal>),
    /// There is nothing with this number to undo.
    #[error("this change cannot be undone: {0}")]
    NotUndone(&'static str),
    /// The files could not be written.
    #[error("cannot write {path}: {source}")]
    Files {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The file was edited by hand and is not readable at the moment.
    #[error("{} {}", .0.place, .0.message)]
    Broken(Problem),
}

/// The settings of this server and the files they come from.
#[derive(Debug)]
pub struct Store {
    home: PathBuf,
    declared_problems: Vec<Problem>,
    /// Held by whoever writes, however long the disk takes for it.
    writing: Mutex<InUse>,
    /// Held only for a moment, so that nobody waits for a disk who needs a
    /// setting.
    state: Mutex<State>,
}

/// What is written down as being in use.
#[derive(Debug)]
struct InUse {
    /// Nothing, if nobody knows.
    written: Option<Layer>,
    /// Whether the log says already that it cannot be written.
    told: bool,
}

#[derive(Debug, Clone)]
struct State {
    settings: Arc<Settings>,
    problems: Vec<Problem>,
    revision: u64,
    /// Nothing before the first look, and after one that failed.
    seen: Option<Seen>,
    next: u64,
}

/// Tells whether someone touched the files.
type Seen = [Option<(SystemTime, u64)>; 2];

impl Store {
    /// Reads everything. Files that are missing or broken are no reason to
    /// fail: the server has to start so that someone can see what is wrong.
    pub fn open(home: PathBuf) -> Self {
        let (declared, declared_problems) = declared();
        Self::with(home, declared, declared_problems)
    }

    fn with(
        home: PathBuf,
        declared: Declared,
        declared_problems: Vec<Problem>,
    ) -> Self {
        let next = 1 + read_history(&home).last().map_or(0, |entry| entry.id);
        let start = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let written = last_in_use(&home);
        let set = written.clone().unwrap_or_default();
        let state = State {
            settings: Arc::new(Settings::new(declared, set)),
            problems: Vec::new(),
            // Larger than any that an earlier run gave out.
            revision: start.map_or(1, |time| time.as_millis() as u64),
            seen: None,
            next,
        };
        let store = Self {
            home,
            declared_problems,
            writing: Mutex::new(InUse {
                written,
                told: false,
            }),
            state: Mutex::new(state),
        };
        store.read_files(&mut store.state());
        store
    }

    /// The folder the files are in.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The settings as they are now.
    pub fn settings(&self) -> Arc<Settings> {
        Arc::clone(&self.state().settings)
    }

    /// Grows with every change.
    pub fn revision(&self) -> u64 {
        self.state().revision
    }

    /// Everything that could not be used from files and the environment.
    pub fn problems(&self) -> Vec<Problem> {
        let mut problems = self.declared_problems.clone();
        problems.extend(self.state().problems.iter().cloned());
        problems
    }

    /// Checks changes without making them.
    pub fn check(&self, changes: &[Change]) -> Result<Checked, Vec<Refusal>> {
        change::check(&self.settings(), changes)
    }

    /// Makes changes and writes them down. `seen` is the revision that the
    /// person looked at. If someone edited the files, nothing is changed until
    /// [`Self::refresh`] has told what is different in there.
    pub fn change(
        &self,
        seen: Option<u64>,
        changes: &[Change],
        by: &Author,
    ) -> Result<Checked, ChangeError> {
        let _alone = lock(&self.writing);
        let state = self.state().clone();
        if seen.is_some_and(|seen| seen != state.revision) {
            return Err(ChangeError::Outdated);
        }
        self.write(state, changes, by)
    }

    /// Only for whoever holds `writing`.
    fn write(
        &self,
        mut state: State,
        changes: &[Change],
        by: &Author,
    ) -> Result<Checked, ChangeError> {
        let checked = change::check(&state.settings, changes)
            .map_err(ChangeError::Refused)?;
        let before = state.settings.set();
        let after = checked.settings.set();
        let steps: Vec<Step> = checked
            .written
            .iter()
            .filter(|(setting, _)| {
                before.get(setting.key) != after.get(setting.key)
            })
            .map(|(setting, _)| step(setting, before, after))
            .collect();
        if steps.is_empty() {
            return Ok(checked);
        }

        let secret = |setting: &Setting| setting.kind.is_secret();
        let mut plain = Vec::new();
        let mut secrets = Vec::new();
        for (setting, value) in &checked.written {
            if secret(setting) {
                secrets.push((*setting, value.clone()));
                // It may have been written into the wrong file by hand.
                plain.push((*setting, None));
            } else {
                plain.push((*setting, value.clone()));
                secrets.push((*setting, None));
            }
        }
        // Without its file, everything that was set has to be written again.
        let all = |wanted: bool| {
            catalog::settings()
                .filter(|setting| secret(setting) == wanted)
                .filter_map(|setting| {
                    let value = after.get(setting.key)?.clone();
                    Some((setting, Some(value)))
                })
                .collect::<Vec<_>>()
        };
        fs::create_dir_all(&self.home).map_err(|source| {
            ChangeError::Files {
                path: self.home.clone(),
                source,
            }
        })?;
        let mut new = Vec::new();
        for (name, some, wanted) in
            [(SETTINGS, plain, false), (SECRETS, secrets, true)]
        {
            let path = self.home.join(name);
            let old = match fs::read_to_string(&path) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == ErrorKind::NotFound => None,
                Err(source) => return Err(ChangeError::Files { path, source }),
            };
            let written = match &old {
                Some(text) => file::rewrite(text, &some),
                None => file::rewrite("", &all(wanted)),
            };
            let mut problem = |mut problem: Problem| {
                problem.place = format!("{name}{}", problem.place);
                ChangeError::Broken(problem)
            };
            let text = written.map_err(&mut problem)?;
            if old.as_deref().unwrap_or_default() != text {
                new.push((path, text));
            }
        }
        if Some(self.look()) != state.seen {
            return Err(ChangeError::Edited);
        }
        for (path, text) in new {
            replace(&path, &text)
                .map_err(|source| ChangeError::Files { path, source })?;
        }

        state.settings = Arc::new(checked.settings.clone());
        state.revision += 1;
        state.seen = Some(self.look());
        let entry = Entry {
            id: state.next,
            at: Utc::now(),
            by: by.clone(),
            steps,
        };
        state.next += 1;
        *self.state() = state;
        // The change is made. A full disk must not make it look undone.
        if let Err(error) = append_history(&self.home, &entry) {
            tracing::warn!(%error, "could not write the settings' history");
        }
        Ok(checked)
    }

    /// Takes back changes that were made together, unless one of the
    /// settings was changed again since.
    pub fn undo(&self, id: u64, by: &Author) -> Result<Checked, ChangeError> {
        let _alone = lock(&self.writing);
        let state = self.state().clone();
        let entry = read_history(&self.home)
            .into_iter()
            .find(|entry| entry.id == id)
            .ok_or(ChangeError::NotUndone("it is no longer recorded"))?;
        if entry.steps.iter().any(|step| step.secret) {
            let why = "keys and passwords are not kept, so enter it again";
            return Err(ChangeError::NotUndone(why));
        }
        let set = state.settings.set();
        if entry
            .steps
            .iter()
            .any(|step| set.get(&step.key) != step.to.as_ref())
        {
            return Err(ChangeError::NotUndone("it was changed again since"));
        }
        let back: Vec<_> = entry
            .steps
            .into_iter()
            .map(|step| Change {
                key: step.key,
                value: step.from,
            })
            .collect();
        self.write(state, &back, by)
    }

    /// What was changed, the latest first, for one setting or for all.
    pub fn history(&self, key: Option<&str>) -> Vec<Entry> {
        let concerns = |entry: &Entry| {
            key.is_none_or(|key| entry.steps.iter().any(|step| step.key == key))
        };
        let entries = read_history(&self.home).into_iter();
        let mut entries: Vec<_> = entries.filter(concerns).collect();
        entries.reverse();
        entries
    }

    /// Notices when someone edited the files, and returns the settings that
    /// changed by it. Call it every few seconds.
    pub fn refresh(&self) -> Vec<&'static Setting> {
        // A disk can take minutes to answer. So the files are read into a
        // copy, and nobody who needs a setting waits for them.
        let before = self.state().clone();
        let mut after = before.clone();
        self.read_files(&mut after);
        // What is being changed or was changed meanwhile is newer than the
        // copy. If the files say yet something else, the next look finds it.
        let mut in_use = match self.writing.try_lock() {
            Err(TryLockError::WouldBlock) => return Vec::new(),
            Err(TryLockError::Poisoned(lock)) => lock.into_inner(),
            Ok(lock) => lock,
        };
        let mut state = self.state();
        if !Arc::ptr_eq(&state.settings, &before.settings) {
            return Vec::new();
        }
        let changed = before.settings.differences(&after.settings);
        *state = after;
        let settings = Arc::clone(&state.settings);
        drop(state);
        self.write_in_use(&mut in_use, settings.set());
        changed
    }

    /// Writes down what is in use, if something else is written there.
    fn write_in_use(&self, in_use: &mut InUse, now: &Layer) {
        if in_use.written.as_ref() == Some(now) {
            return;
        }
        let path = self.home.join(IN_USE);
        let head = "# The server keeps this for itself. Edit ferrex.toml.\n";
        match replace(&path, &file::write_all(head, now)) {
            Ok(()) => {
                *in_use = InUse {
                    written: Some(now.clone()),
                    told: false,
                };
            }
            Err(error) => {
                // What was removed since must not come back from there.
                let _ = fs::remove_file(&path);
                in_use.written = None;
                if !mem::replace(&mut in_use.told, true) {
                    tracing::warn!(
                        %error,
                        "cannot write {IN_USE}. If the server starts with a \
                         mistake in {SETTINGS}, it does not know what was \
                         there"
                    );
                }
            }
        }
    }

    /// Reads the files if they are not the ones it knows.
    fn read_files(&self, state: &mut State) {
        let mut seen = Some(self.look());
        if state.seen == seen {
            return;
        }
        let mut set = Layer::default();
        let mut problems = Vec::new();
        for name in [SETTINGS, SECRETS] {
            let reading = match fs::read_to_string(self.home.join(name)) {
                Ok(text) => file::read(&text, name),
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(error) => {
                    // Nobody knows what is in it, so the next look tries
                    // again.
                    seen = None;
                    Err(Problem {
                        place: name.into(),
                        message: format!("cannot be read: {error}"),
                    })
                }
            };
            match reading {
                Ok(reading) => {
                    set.cover_with(reading.layer);
                    problems.extend(reading.problems);
                    // What a bad line was meant for keeps its value.
                    for key in reading.refused {
                        let setting = catalog::find(key).expect("it was found");
                        let kept = state.settings.set().get(key).cloned();
                        if set.get(key).is_none() {
                            set.set(setting, kept);
                        }
                    }
                }
                Err(problem) => {
                    problems.push(problem);
                    // The rest of a broken file is still what people chose.
                    let secrets = name == SECRETS;
                    for (key, value) in state.settings.set().iter() {
                        let setting = catalog::find(key).expect("it is set");
                        if setting.kind.is_secret() == secrets {
                            set.set(setting, Some(value.clone()));
                        }
                    }
                }
            }
        }
        if set != *state.settings.set() {
            state.revision += 1;
        }
        state.settings = Arc::new(state.settings.with_set(set));
        state.problems = problems;
        state.seen = seen;
    }

    fn look(&self) -> Seen {
        [SETTINGS, SECRETS].map(|name| {
            let about = fs::metadata(self.home.join(name)).ok()?;
            Some((about.modified().ok()?, about.len()))
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

/// What the server used last, or nothing, if nobody can tell.
fn last_in_use(home: &Path) -> Option<Layer> {
    let text = match fs::read_to_string(home.join(IN_USE)) {
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        text => text.ok()?,
    };
    file::read(&text, IN_USE).ok().map(|reading| reading.layer)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn step(setting: &Setting, before: &Layer, after: &Layer) -> Step {
    let secret = setting.kind.is_secret();
    let shown =
        |layer: &Layer| layer.get(setting.key).cloned().filter(|_| !secret);
    Step {
        key: setting.key.into(),
        from: shown(before),
        to: shown(after),
        secret,
    }
}

/// What the system around the server says.
fn declared() -> (Declared, Vec<Problem>) {
    let variable = |name: &str| env::var(name).ok();
    let given =
        |name: &str| variable(name).filter(|text| !text.trim().is_empty());
    let (mut layer, mut problems) = older::scanner_settings();
    let mut locked = BTreeSet::new();
    let mut file_says = Layer::default();

    if let Some(path) = given("FERREX_DECLARED_SETTINGS") {
        let text = fs::read_to_string(&path).map_err(|error| Problem {
            place: path.clone(),
            message: format!("cannot be read: {error}"),
        });
        match text.and_then(|text| file::read(&text, &path)) {
            Ok(reading) => {
                file_says = reading.layer;
                locked.extend(reading.locked);
                problems.extend(reading.problems);
            }
            Err(problem) => problems.push(problem),
        }
    }

    let environment =
        environment::read(variable, |path| fs::read_to_string(path));
    problems.extend(environment.problems);
    // Whoever writes variables into a container's settings expects them to
    // hold. A system such as NixOS says that its values are only the base,
    // and its variables also carry defaults that nobody chose.
    let by = match given("FERREX_DECLARED_BY") {
        Some(by) => {
            layer.cover_with(environment.layer);
            layer.cover_with(file_says);
            by
        }
        None => {
            locked.extend(environment.names.keys());
            layer.cover_with(file_says);
            layer.cover_with(environment.layer);
            "the environment".into()
        }
    };
    (Declared { by, layer, locked }, problems)
}

/// Replaces a file in one step, so that nobody ever sees half of it. Only the
/// server's own user can read it afterwards.
pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    if let Some(folder) = path.parent() {
        // Not every file system can do this, and the file is in place.
        let _ = fs::File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

fn read_history(home: &Path) -> Vec<Entry> {
    let text = fs::read_to_string(home.join(HISTORY)).unwrap_or_default();
    // A line that a power cut left half written is no loss.
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn append_history(home: &Path, entry: &Entry) -> io::Result<()> {
    let path = home.join(HISTORY);
    let line = |entry: &Entry| serde_json::to_string(entry).map(|l| l + "\n");
    let entries = read_history(home);
    if entries.len() >= 2 * HISTORY_LENGTH {
        let kept = &entries[entries.len() - HISTORY_LENGTH..];
        let mut text = String::new();
        for entry in kept.iter().chain([entry]) {
            text.push_str(&line(entry)?);
        }
        return replace(&path, &text);
    }
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(line(entry)?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::catalog::{
        metadata::TMDB_KEY,
        scanning::{WATCH_EVERY, WATCH_MODE},
    };
    use std::time::Duration;
    use tempfile::TempDir;

    fn store(home: &TempDir) -> Store {
        Store::with(home.path().into(), Declared::default(), Vec::new())
    }

    fn anna() -> Author {
        Author {
            id: None,
            name: "Anna".into(),
        }
    }

    fn change(key: &str, value: &str) -> Change {
        Change {
            key: key.into(),
            value: Some(Value::Text(value.into())),
        }
    }

    fn edit(home: &TempDir, name: &str, text: &str) {
        // Some file systems only know whole seconds.
        fs::write(home.path().join(name), text).unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        let file = fs::File::options()
            .append(true)
            .open(home.path().join(name))
            .unwrap();
        file.set_modified(later).unwrap();
    }

    #[test]
    fn what_is_set_is_there_after_a_restart_and_secrets_lie_apart() {
        let home = TempDir::new().unwrap();
        let every = WATCH_EVERY.name();
        let key = "0123456789abcdef-secret";
        let changes = [change(every, "5m"), change(TMDB_KEY.name(), key)];
        store(&home).change(None, &changes, &anna()).unwrap();

        let again = store(&home);
        let settings = again.settings();
        assert_eq!(settings.get(&WATCH_EVERY), Duration::from_secs(300));
        assert_eq!(settings.get(&TMDB_KEY).as_deref(), Some(key));
        assert!(again.problems().is_empty());
        let read = |name| fs::read_to_string(home.path().join(name)).unwrap();
        assert!(!read(SETTINGS).contains(key));
        assert!(read(SECRETS).contains(key));
        assert!(!read(HISTORY).contains(key));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let about = fs::metadata(home.path().join(SECRETS)).unwrap();
            assert_eq!(about.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_hand_edit_is_noticed_and_never_written_over() {
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let every = WATCH_EVERY.name();
        store.change(None, &[change(every, "5m")], &anna()).unwrap();
        let seen = store.revision();
        assert!(store.refresh().is_empty(), "its own writing is no edit");

        edit(&home, SETTINGS, "[scanning.watch]\nevery = \"7m\" # mine\n");
        let mode = [change(WATCH_MODE.name(), "timer")];
        // It has to be put to work and on record first.
        let edited = store.change(Some(seen), &mode, &anna());
        assert!(matches!(edited, Err(ChangeError::Edited)));
        assert_eq!(store.refresh().len(), 1);
        let outdated = store.change(Some(seen), &mode, &anna());
        assert!(matches!(outdated, Err(ChangeError::Outdated)));
        store
            .change(Some(store.revision()), &mode, &anna())
            .unwrap();
        let text = fs::read_to_string(home.path().join(SETTINGS)).unwrap();
        assert!(text.contains("every = \"7m\" # mine"), "{text}");
        assert!(text.contains("mode = \"timer\""), "{text}");
    }

    #[test]
    fn a_file_written_by_hand_after_the_start_counts_as_a_change() {
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let seen = store.revision();
        edit(&home, SETTINGS, "scanning.watch.every = \"7m\"");
        store.refresh();
        let six = [change(WATCH_EVERY.name(), "6m")];
        let outdated = store.change(Some(seen), &six, &anna());
        assert!(matches!(outdated, Err(ChangeError::Outdated)));
        let seven = Duration::from_secs(420);
        assert_eq!(store.settings().get(&WATCH_EVERY), seven);
    }

    #[test]
    fn a_mistake_in_the_file_changes_nothing() {
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let every = [change(WATCH_EVERY.name(), "5m")];
        store.change(None, &every, &anna()).unwrap();
        let five = Duration::from_secs(300);

        edit(&home, SETTINGS, "[scanning.watch]\nevery = \"soon\"\n");
        assert!(store.refresh().is_empty());
        assert_eq!(store.settings().get(&WATCH_EVERY), five);
        assert_eq!(store.problems()[0].place, "ferrex.toml, line 2");

        edit(&home, SETTINGS, "[scanning.watch\n");
        assert!(store.refresh().is_empty());
        assert_eq!(store.settings().get(&WATCH_EVERY), five);
        let broken = store.change(None, &every, &anna());
        assert!(broken.is_ok(), "nothing to write, so nothing is lost");
        let four = [change(WATCH_EVERY.name(), "4m")];
        let broken = store.change(None, &four, &anna());
        assert!(matches!(broken, Err(ChangeError::Broken(_))));

        // Whoever deletes the file gets it back with the next change.
        fs::remove_file(home.path().join(SETTINGS)).unwrap();
        store.refresh();
        let mode = [change(WATCH_MODE.name(), "timer")];
        store.change(None, &mode, &anna()).unwrap();
        assert!(store.problems().is_empty());
    }

    #[test]
    fn a_mistake_changes_nothing_after_a_restart_either() {
        let home = TempDir::new().unwrap();
        let key = "0123456789abcdef-secret";
        let every = change(WATCH_EVERY.name(), "5m");
        let changes = [every, change(TMDB_KEY.name(), key)];
        let first = store(&home);
        first.change(None, &changes, &anna()).unwrap();
        first.refresh();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let about = fs::metadata(home.path().join(IN_USE)).unwrap();
            assert_eq!(about.permissions().mode() & 0o777, 0o600);
        }

        let wrong = "[scanning.watch]\nevery = \"soon\"\nmode = \"timer\"\n";
        edit(&home, SETTINGS, wrong);
        edit(&home, SECRETS, "[metadata\n");
        let again = store(&home);
        let settings = again.settings();
        assert_eq!(again.problems().len(), 2);
        assert_eq!(settings.get(&WATCH_EVERY), Duration::from_secs(300));
        assert_eq!(settings.get(&TMDB_KEY).as_deref(), Some(key));
        // The other line counts.
        assert!(settings.set().get(WATCH_MODE.name()).is_some());

        // Whoever removes something does not want it any more.
        edit(&home, SETTINGS, "");
        fs::remove_file(home.path().join(SECRETS)).unwrap();
        assert!(store(&home).settings().set().is_empty());
    }

    #[test]
    fn an_edit_that_could_not_be_read_is_read_later() {
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let path = home.path().join(SETTINGS);
        let right = b"scanning.watch.every = \"7m\"";
        // Text of the same length that is none, as from a disk with a fault.
        fs::write(&path, vec![0xff; right.len()]).unwrap();
        let at = fs::metadata(&path).unwrap().modified().unwrap();
        assert!(store.refresh().is_empty());
        assert!(store.problems()[0].message.starts_with("cannot be read"));
        let three = [change(WATCH_EVERY.name(), "3m")];
        let unread = store.change(None, &three, &anna());
        assert!(matches!(unread, Err(ChangeError::Files { .. })));

        fs::write(&path, right).unwrap();
        let file = fs::File::options().append(true).open(&path).unwrap();
        file.set_modified(at).unwrap();
        assert_eq!(store.refresh().len(), 1);
        let seven = Duration::from_secs(420);
        assert_eq!(store.settings().get(&WATCH_EVERY), seven);
        assert!(store.problems().is_empty());
    }

    #[test]
    fn whoever_removes_a_file_that_nobody_can_read_is_rid_of_it() {
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let five = [change(WATCH_EVERY.name(), "5m")];
        store.change(None, &five, &anna()).unwrap();
        let path = home.path().join(SETTINGS);
        fs::write(&path, [0xff]).unwrap();
        assert!(store.refresh().is_empty());
        assert_eq!(store.problems().len(), 1);

        fs::remove_file(path).unwrap();
        assert_eq!(store.refresh().len(), 1);
        assert!(store.settings().set().is_empty());
        assert!(store.problems().is_empty());
    }

    #[test]
    fn what_was_removed_does_not_come_back_from_what_was_in_use() {
        let home = TempDir::new().unwrap();
        let first = store(&home);
        let key = change(TMDB_KEY.name(), "0123456789abcdef-secret");
        first.change(None, &[key], &anna()).unwrap();
        first.refresh();
        let in_use = home.path().join(IN_USE);
        // Something keeps the server from writing it down.
        let in_the_way = in_use.with_extension("new");
        fs::create_dir(&in_the_way).unwrap();
        let none = Change {
            key: TMDB_KEY.name().into(),
            value: None,
        };
        first.change(None, &[none], &anna()).unwrap();
        first.refresh();
        edit(&home, SECRETS, "[metadata\n");
        assert!(store(&home).settings().set().is_empty());

        // It tries again until it can.
        fs::remove_dir(in_the_way).unwrap();
        first.refresh();
        assert!(in_use.exists());
    }

    /// A pipe says nothing until somebody writes into it, like a disk that
    /// hangs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_disk_that_hangs_holds_up_nobody_and_undoes_nothing() {
        use rustix::fs::{CWD, Mode, mkfifoat};
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let path = home.path().join(SETTINGS);
        mkfifoat(CWD, &path, Mode::RWXU).unwrap();
        std::thread::scope(|threads| {
            let looks = threads.spawn(|| store.refresh());
            // Goes on once the other one waits for what is in the file.
            let mut pipe = fs::File::options().write(true).open(&path).unwrap();
            assert!(store.state.try_lock().is_ok(), "everybody has to wait");
            fs::remove_file(&path).unwrap();
            let five = [change(WATCH_EVERY.name(), "5m")];
            store.change(None, &five, &anna()).unwrap();
            pipe.write_all(b"scanning.watch.every = \"7m\"").unwrap();
            drop(pipe);
            assert!(looks.join().unwrap().is_empty());
        });
        let every = || store.settings().get(&WATCH_EVERY);
        assert_eq!(every(), Duration::from_secs(300));

        edit(&home, SETTINGS, "scanning.watch.every = \"6m\"");
        assert_eq!(store.refresh().len(), 1);
        assert_eq!(every(), Duration::from_secs(360));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nobody_waits_for_a_setting_while_another_one_is_saved() {
        use rustix::fs::{CWD, Mode, mkfifoat};
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let path = home.path().join(HISTORY);
        mkfifoat(CWD, &path, Mode::RWXU).unwrap();
        let five = [change(WATCH_EVERY.name(), "5m")];
        std::thread::scope(|threads| {
            let saves = threads.spawn(|| store.change(None, &five, &anna()));
            // Goes on once the other one waits for what is in the file.
            let pipe = fs::File::options().write(true).open(&path).unwrap();
            assert!(store.state.try_lock().is_ok(), "everybody has to wait");
            assert!(store.refresh().is_empty(), "its own writing is no edit");
            fs::remove_file(&path).unwrap();
            drop(pipe);
            saves.join().unwrap().unwrap();
        });
        assert_eq!(store.history(None).len(), 1);
        assert!(store.refresh().is_empty(), "its own writing is no edit");
    }

    #[test]
    fn a_change_can_be_undone_until_someone_changes_it_again() {
        let home = TempDir::new().unwrap();
        let store = store(&home);
        let every = WATCH_EVERY.name();
        let default = store.settings().get(&WATCH_EVERY);
        store.change(None, &[change(every, "3m")], &anna()).unwrap();
        store.change(None, &[change(every, "4m")], &anna()).unwrap();
        let entries = store.history(Some(every));
        assert_eq!(entries.len(), 2);
        let (latest, first) = (entries[0].id, entries[1].id);
        assert!(matches!(
            store.undo(first, &anna()),
            Err(ChangeError::NotUndone(_))
        ));
        store.undo(latest, &anna()).unwrap();
        store.undo(first, &anna()).unwrap();
        assert_eq!(store.settings().get(&WATCH_EVERY), default);
        assert_eq!(store.history(None).len(), 4, "undoing is a change too");
    }
}
