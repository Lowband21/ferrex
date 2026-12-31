//! Knows what the server needs from its operator.
//!
//! Every few moments the server looks at what it depends on. What is wrong
//! is kept, with the time it began, until it is right again, so that nobody
//! has to find it in the log. What takes long to answer does not keep the
//! rest from being told.

use crate::infra::keep::Trouble;
use crate::infra::{
    app_state::AppState,
    backup::{self, Places, missed},
    config::models::Replaced,
    connections,
    database::Database,
    folders::{MISSING, PATIENCE, SILENT, Wrong},
    origins,
};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use ferrex_console::{
    capital,
    clock::many,
    health::{Need, Remedy, Weight},
    libraries::Disk,
};
use ferrex_core::{
    database::repositories::{
        library_facts,
        media_problems::MediaProblems,
        reviews::{Reviews, Unseen},
    },
    domain::scan::orchestration::ProblemCode,
    infra::media::providers::tmdb_api_provider::ProviderError,
    types::{Library, LibraryId},
};
use ferrex_settings::{
    Problem, Setting, Settings,
    catalog::{self, folders, metadata::TMDB_KEY},
    write_size,
};
use ferrexctl::util::goes_with_the_container;
use futures::future::join_all;
use sqlx::PgPool;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::{sync::watch, task::spawn_blocking, time::timeout};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Between two looks.
const PAUSE: Duration = Duration::from_secs(30);
/// A database takes longer than a folder when many ask it at once.
pub(crate) const DATABASE_PATIENCE: Duration = Duration::from_secs(20);
/// A key that worked keeps working, unless a scan learns otherwise.
const KEY_TRUSTED: TimeDelta = TimeDelta::hours(6);
/// A key that was refused may be allowed again.
const REFUSAL_TRUSTED: TimeDelta = TimeDelta::minutes(5);
/// So often files are tried again at most as long as the key is accepted.
const TRY_AGAIN_EVERY: TimeDelta = TimeDelta::hours(1);
/// Below this, a disk fills up within days.
const LITTLE_ROOM: u64 = 5 << 30;
/// Below this, the server cannot work for long.
const NO_ROOM: u64 = 500 << 20;

/// Something that was found to be wrong.
#[derive(Debug, Clone)]
pub(crate) struct Found {
    /// What it is about, a colon, and what sets it apart from others.
    pub key: String,
    pub weight: Weight,
    pub title: String,
    pub detail: String,
    pub remedy: Option<Remedy>,
    /// The library that this names, and what to tell somebody who may not see
    /// that one.
    pub unnamed: Option<(LibraryId, Box<Found>)>,
}

impl Found {
    fn or(self, library: LibraryId, unnamed: Self) -> Self {
        Self {
            unnamed: Some((library, Box::new(unnamed))),
            ..self
        }
    }
}

/// What the server needs from its operator.
#[derive(Debug, Clone, Default)]
pub struct Needs(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    all: Mutex<BTreeMap<String, (Found, DateTime<Utc>)>>,
    /// Whether the server's own folder goes with the container. What is
    /// mapped stays the same while it runs, so the folder is asked once, and
    /// not when it is on a share that hangs.
    goes: OnceLock<bool>,
    /// How often somebody asked for another look.
    asked: watch::Sender<u64>,
    /// Up to which of these each part was looked at.
    done: watch::Sender<BTreeMap<Part, u64>>,
}

/// Everything that the server looks at, each for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Home,
    Settings,
    Database,
    Metadata,
    Folder,
    Room,
    Backup,
    Kept,
    Conversion,
    Jobs,
    Match,
    Connection,
    Source,
}

impl Part {
    const ALL: [Self; 13] = [
        Self::Home,
        Self::Settings,
        Self::Database,
        Self::Metadata,
        Self::Folder,
        Self::Room,
        Self::Backup,
        Self::Kept,
        Self::Conversion,
        Self::Jobs,
        Self::Match,
        Self::Connection,
        Self::Source,
    ];

    /// How the keys of what it needs begin.
    const fn name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Settings => "settings",
            Self::Database => "database",
            Self::Metadata => "metadata",
            Self::Folder => "folder",
            Self::Room => "room",
            Self::Backup => "backup",
            Self::Kept => "kept",
            Self::Conversion => "conversion",
            Self::Jobs => "jobs",
            Self::Match => "match",
            Self::Connection => "connection",
            Self::Source => "source",
        }
    }
}

impl Needs {
    /// The heaviest first, and the oldest first among equals. Only a library
    /// that the reader `sees` is named.
    pub fn list(&self, sees: impl Fn(LibraryId) -> bool) -> Vec<Need> {
        let all = lock(&self.0.all);
        let mut all: Vec<_> = all.values().cloned().collect();
        all.sort_by_key(|(found, since)| {
            (std::cmp::Reverse(found.weight), *since)
        });
        all.into_iter()
            .map(|(found, since)| {
                let found = match found.unnamed {
                    Some((library, unnamed)) if !sees(library) => *unnamed,
                    _ => found,
                };
                Need {
                    key: found.key,
                    weight: found.weight,
                    since: since.to_rfc3339_opts(SecondsFormat::Secs, true),
                    title: found.title,
                    detail: found.detail,
                    remedy: found.remedy,
                }
            })
            .collect()
    }

    /// Something changed that may help, so it is time for another look.
    pub fn soon(&self) {
        self.0.asked.send_modify(|asked| *asked += 1);
    }

    /// Looks again right now, and waits a moment for the result. A look that
    /// had begun before does not count.
    pub async fn look_again(&self) {
        let mut done = self.0.done.subscribe();
        self.soon();
        let asked = *self.0.asked.borrow();
        let all = done.wait_for(|done| {
            done.len() == Part::ALL.len()
                && done.values().all(|to| *to >= asked)
        });
        let _ = timeout(PATIENCE + Duration::from_secs(2), all).await;
    }

    /// Somebody has seen to this, and nobody has to look for it again.
    pub fn over(&self, about: &str) {
        self.report(about, Vec::new());
    }

    /// Replaces everything that one look said before.
    fn report(&self, about: &str, found: Vec<Found>) {
        let mut all = lock(&self.0.all);
        let gone: Vec<String> = all
            .keys()
            .filter(|key| key.split(':').next() == Some(about))
            .filter(|key| found.iter().all(|one| one.key != **key))
            .cloned()
            .collect();
        for key in gone {
            if let Some((was, _)) = all.remove(&key) {
                info!("no longer: {}", was.title);
            }
        }
        for one in found {
            debug_assert_eq!(one.key.split(':').next(), Some(about));
            let since = all.get(&one.key).map(|(_, since)| *since);
            if since.is_none() {
                warn!("{}. {}", one.title, one.detail);
            }
            let since = since.unwrap_or_else(Utc::now);
            all.insert(one.key.clone(), (one, since));
        }
    }
}

/// Looks at everything until the server stops.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let all = join_all(Part::ALL.map(|part| keep_looking(&state, part)));
    stop.run_until_cancelled(all).await;
}

async fn keep_looking(state: &AppState, part: Part) {
    let needs = state.needs();
    let mut asked = needs.0.asked.subscribe();
    // Only the key has to be remembered from one look to the next.
    let mut key = KeyCheck::default();
    loop {
        let to = *asked.borrow_and_update();
        let found = match part {
            Part::Home => Some(home(state)),
            Part::Settings => Some(settings(state)),
            Part::Database => Some(database(state).await),
            Part::Metadata => Some(key.look(state).await),
            Part::Folder => library_folders(state).await,
            Part::Room => Some(room(state).await),
            Part::Backup => Some(backups(state).await),
            Part::Kept => Some(kept(state)),
            Part::Conversion => Some(conversions(state)),
            Part::Jobs => jobs(state).await,
            Part::Match => matches(state).await,
            Part::Connection => connections::needs(state).await,
            Part::Source => origins::needs::needs(state).await,
        };
        // While nobody can tell, what was wrong before still is.
        if let Some(found) = found {
            needs.report(part.name(), found);
        }
        needs.0.done.send_modify(|done| {
            done.insert(part, to);
        });
        if timeout(PAUSE, asked.changed()).await.is_err() {
            continue;
        }
        // Somebody asked, perhaps after a repair.
        match (part, state.keeper()) {
            (Part::Metadata, _) => key.again(),
            (Part::Kept, Some(keeper)) => keeper.try_again().await,
            _ => {}
        }
    }
}

/// What the database says, or nothing if it does not answer.
pub(crate) async fn stored<T, E>(
    asked: impl Future<Output = Result<T, E>>,
) -> Option<T> {
    timeout(DATABASE_PATIENCE, asked).await.ok()?.ok()
}

/// Whether the database answers. The others leave it to this to tell.
async fn database(state: &AppState) -> Vec<Found> {
    let postgres = state.postgres();
    // Nobody gets a connection before it was tried.
    let tried = timeout(DATABASE_PATIENCE, postgres.pool().acquire()).await;
    let why = match tried {
        Ok(Ok(_)) => return Vec::new(),
        Ok(Err(error)) => format!(" {error}"),
        Err(_) => String::new(),
    };
    vec![Found {
        key: "database:silent".into(),
        weight: Weight::Trouble,
        title: "The database does not answer".into(),
        detail: format!("Nobody can browse or sign in.{why}"),
        remedy: Some(Remedy::LookAgain),
        unnamed: None,
    }]
}

/// Whether what the server keeps outlives the container it runs in.
fn home(state: &AppState) -> Vec<Found> {
    let home = state.settings_store().home();
    let goes = &state.needs().0.goes;
    let goes = goes.get_or_init(|| goes_with_the_container(home));
    Vec::from_iter(goes.then(|| lost_with_the_container(home)))
}

/// What an update takes along. A backup is not brought back into a database
/// that is there already, so whoever has one elsewhere needs other help.
fn lost_with_the_container(home: &Path) -> Found {
    let is_everything = Database::is_in(home);
    let home = home.display();
    let (what, detail) = if is_everything {
        (
            "Everything is",
            format!(
                "No folder of the machine is mapped to {home}, so accounts, \
                 history and settings are inside the container. Make a backup \
                 and download it. Then set the container up again with a \
                 folder for {home}, and put the backup into `backups` in \
                 there before it starts."
            ),
        )
    } else {
        (
            "Settings are",
            format!(
                "No folder of the machine is mapped to {home}, so settings, \
                 keys and backups are inside the container. Copy that folder \
                 to the machine, for example with `docker cp`. Then set the \
                 container up again with the copy for {home}."
            ),
        )
    };
    Found {
        key: "home:container".into(),
        weight: Weight::Trouble,
        title: format!("{what} lost when the container is updated"),
        detail,
        remedy: None,
        unnamed: None,
    }
}

fn settings(state: &AppState) -> Vec<Found> {
    let problems = state.settings_store().problems().into_iter();
    let waiting = not_in_use(&state.config().settings, &state.settings());
    problems.map(misread).chain(waiting).collect()
}

/// What was changed since the start and only counts after the next one.
fn not_in_use(started: &Settings, now: &Settings) -> Option<Found> {
    let waiting = now.waiting(started);
    let titles: Vec<_> = waiting.iter().map(|one| one.title).collect();
    let (title, detail) = match titles[..] {
        [] => return None,
        [one] => (
            "A changed setting waits for a restart".into(),
            format!(
                "{one} counts after the next restart. Until then the server \
                 goes on with the old value."
            ),
        ),
        [first, second, ref more @ ..] => {
            let names = match more {
                [] => format!("{first} and {second}"),
                [third] => format!("{first}, {second} and {third}"),
                _ => format!("{first}, {second} and {} more", more.len()),
            };
            (
                format!("{} changed settings wait for a restart", titles.len()),
                format!(
                    "{names} count after the next restart. Until then the \
                     server goes on with the old values."
                ),
            )
        }
    };
    Some(Found {
        key: "settings:restart".into(),
        weight: Weight::Notice,
        title,
        detail,
        remedy: Some(Remedy::OpenSetting {
            key: waiting[0].key.into(),
        }),
        unnamed: None,
    })
}

/// A setting that cannot be used.
fn misread(Problem { place, message }: Problem) -> Found {
    // It stays the same one when somebody adds a line above it.
    let file = place.split(", line ").next().unwrap_or_default();
    Found {
        key: format!("settings:{file}:{message}"),
        weight: Weight::Attention,
        title: format!("A setting in {place} cannot be used"),
        detail: format!(
            "It {}. The server goes on with the value it had.",
            message.trim_end_matches('.')
        ),
        remedy: None,
        unnamed: None,
    }
}

/// Whether the last backup could be made, and whether all are still there.
async fn backups(state: &AppState) -> Vec<Found> {
    let answers = backup::closed(state).await != Some(SILENT);
    let places = Places::of(state.settings_store());
    let missed = spawn_blocking(move || missed::look(&places, answers));
    let missed = missed.await.ok().flatten().map(|missed| Found {
        key: "backup:missed".into(),
        weight: missed.weight,
        title: missed.title.into(),
        detail: missed.detail,
        remedy: Some(Remedy::OpenBackups),
        unnamed: None,
    });
    let failed = state.backups().failed().map(|failed| Found {
        key: "backup:failed".into(),
        weight: Weight::Attention,
        title: "The last backup could not be made".into(),
        detail: failed.told(),
        remedy: Some(Remedy::OpenSetting {
            key: catalog::backup::FOLDER.name().into(),
        }),
        unnamed: None,
    });
    missed.into_iter().chain(failed).collect()
}

/// Whether accounts and libraries would outlive the database.
fn kept(state: &AppState) -> Vec<Found> {
    let found = state.keeper().and_then(|keeper| {
        not_kept(&keeper.trouble()?, keeper.started().is_err())
    });
    found.into_iter().collect()
}

fn not_kept(trouble: &Trouble, at_start: bool) -> Option<Found> {
    let why = match trouble {
        // A database that does not answer is told already. But if it only
        // failed at the start, nothing is kept until the next one.
        Trouble::Database(_) if at_start => {
            format!("{trouble}. Restart the server to try again.")
        }
        Trouble::Database(_) => return None,
        _ => trouble.to_string(),
    };
    let tries_again = matches!(trouble, Trouble::Unwritten { .. });
    Some(Found {
        key: "kept:trouble".into(),
        weight: Weight::Attention,
        title: "Accounts and libraries are not kept outside the database"
            .into(),
        detail: format!(
            "{why} If the database is lost now, recent changes to accounts \
             and libraries go with it."
        ),
        remedy: tries_again.then_some(Remedy::LookAgain),
        unnamed: None,
    })
}

/// Work that the server itself could not finish. Files that cannot be used
/// are no such thing: those are listed where files are.
async fn jobs(state: &AppState) -> Option<Vec<Found>> {
    let postgres = state.postgres();
    let crash = stored(library_facts::crashes(postgres.pool())).await?;
    let failed = state.regular().list().into_iter().filter(|task| {
        // A backup says more about itself.
        task.failed && task.task != "backup"
    });
    let mut found: Vec<_> = failed
        .map(|task| Found {
            key: format!("jobs:{}", task.task),
            weight: Weight::Attention,
            title: format!("{} failed", task.title),
            detail: format!(
                "{}. The server tries again by itself.",
                capital(task.result.unwrap_or_default().trim_end_matches('.'))
            ),
            remedy: Some(Remedy::OpenJobs),
            unnamed: None,
        })
        .collect();
    if let Some(crash) = crash {
        let crashed = Found {
            key: "jobs:crashed".into(),
            weight: Weight::Attention,
            title: match crash.count {
                1 => "The server could not finish a job".into(),
                count => format!("The server could not finish {count} jobs"),
            },
            detail: format!(
                "The latest was about {}. {}",
                crash.path, crash.message
            ),
            remedy: Some(Remedy::OpenJobs),
            unnamed: None,
        };
        let unnamed = Found {
            detail: "The latest was about a file in a library that you may \
                     not see."
                .into(),
            ..crashed.clone()
        };
        found.push(crashed.or(LibraryId(crash.library), unnamed));
    }
    Some(found)
}

/// Files without a title or with a doubtful one, if there are any that nobody
/// has seen in the list of them.
async fn matches(state: &AppState) -> Option<Vec<Found>> {
    let postgres = state.postgres();
    let reviews = Reviews::new(postgres.pool().clone());
    let unseen = stored(reviews.unseen()).await?;
    Some(waiting(unseen).into_iter().collect())
}

fn waiting(Unseen { new, all }: Unseen) -> Option<Found> {
    let more = if new < all { "more " } else { "" };
    let title = match new {
        0 => return None,
        1 if all > 1 => "One more file waits for a decision".into(),
        1 => "A file waits for a decision".into(),
        new => format!("{new} {more}files wait for a decision"),
    };
    Some(Found {
        key: "match:waiting".into(),
        weight: Weight::Notice,
        title,
        detail: "Ferrex found no title that fits, or is not sure that it has \
                 the right one."
            .into(),
        remedy: Some(Remedy::OpenReview),
        unnamed: None,
    })
}

/// Films that broke while they were converted. Several of them usually have
/// one cause, so they are told together.
fn conversions(state: &AppState) -> Vec<Found> {
    let mut broken = state.playbacks().broken();
    let count = broken.len();
    let Some(last) = broken.pop() else {
        return Vec::new();
    };
    let (title, last_one) = match count {
        1 => ("A film could not be converted".to_owned(), "It"),
        _ => (
            format!("{count} films could not be converted"),
            "The last one",
        ),
    };
    let advice = "If other films stop as well, test the hardware.";
    let why = capital(last.why.trim_end_matches('.'));
    let found = Found {
        key: "conversion:broken".into(),
        weight: Weight::Attention,
        title,
        detail: format!(
            "{} stopped for {}. {why}. {advice}",
            last.title, last.user
        ),
        remedy: Some(Remedy::OpenPlayback),
        unnamed: None,
    };
    let unnamed = Found {
        detail: format!(
            "{last_one} is in a library that you may not see. {advice}"
        ),
        ..found.clone()
    };
    vec![found.or(last.library, unnamed)]
}

/// What the metadata provider said about the key, and when.
#[derive(Default)]
struct KeyCheck {
    last: Option<(String, DateTime<Utc>, Answer)>,
    /// One lost connection is not worth telling.
    lost: u32,
    /// When files were last tried again.
    tried: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Accepted,
    Refused,
    Unknown,
}

impl KeyCheck {
    fn again(&mut self) {
        self.last = None;
    }

    /// What was said about this key, for as long as that counts. That a key
    /// was accepted does not count once a scan was `refused` with it.
    fn known(
        &self,
        key: &str,
        refused: Option<DateTime<Utc>>,
    ) -> Option<Answer> {
        let (about, at, answer) = self.last.as_ref()?;
        let holds = match answer {
            Answer::Accepted if refused.is_some_and(|when| when > *at) => {
                return None;
            }
            Answer::Accepted => KEY_TRUSTED,
            Answer::Refused => REFUSAL_TRUSTED,
            Answer::Unknown => return None,
        };
        (about == key && Utc::now() - *at < holds).then_some(*answer)
    }

    /// Whether it is time to try the files again that TMDB refused because of
    /// the key, now that it accepts it. If it refuses one for another reason,
    /// that must not go on forever.
    fn goes_on(&self) -> bool {
        let was_fine = matches!(self.last, Some((_, _, Answer::Accepted)));
        let long_ago = |at: DateTime<Utc>| Utc::now() - at > TRY_AGAIN_EVERY;
        !was_fine || self.tried.is_none_or(long_ago)
    }

    async fn look(&mut self, state: &AppState) -> Vec<Found> {
        let remedy = Some(Remedy::OpenSetting {
            key: TMDB_KEY.name().into(),
        });
        let Some(key) = state.settings().get(&TMDB_KEY) else {
            self.last = None;
            return vec![Found {
                key: "metadata:missing".into(),
                weight: Weight::Attention,
                title: "There is no key for titles and artwork".into(),
                detail: "New films and series get no artwork, description or \
                         cast from TMDB until you supply a key in Metadata."
                    .into(),
                remedy,
                unnamed: None,
            }];
        };
        let postgres = state.postgres();
        let refused = library_facts::key_refused(postgres.pool());
        let refused = stored(refused).await.flatten();
        let answer = match self.known(&key, refused) {
            Some(answer) => answer,
            None => {
                let asked = Utc::now();
                let answer = match state.metadata_provider().try_key(&key).await
                {
                    Ok(()) => Answer::Accepted,
                    Err(ProviderError::InvalidApiKey) => Answer::Refused,
                    Err(_) => Answer::Unknown,
                };
                if answer == Answer::Accepted
                    && refused.is_some()
                    && self.goes_on()
                {
                    self.tried = Some(asked);
                    try_again(postgres.pool()).await;
                }
                self.last = Some((key.clone(), asked, answer));
                self.lost = match answer {
                    Answer::Unknown => self.lost.saturating_add(1),
                    _ => 0,
                };
                answer
            }
        };
        // While TMDB says nothing, a key that it refused stays refused.
        let says = match answer {
            Answer::Accepted => Some(false),
            Answer::Refused => Some(true),
            Answer::Unknown => None,
        };
        let refuses = state.connections().tmdb_refuses(&key, says);
        match answer {
            _ if refuses => vec![Found {
                key: "metadata:refused".into(),
                weight: Weight::Attention,
                title: "TMDB does not accept the key".into(),
                detail: "New films and series get no artwork, description or \
                         cast. Copy the API key from your TMDB account again."
                    .into(),
                remedy,
                unnamed: None,
            }],
            Answer::Unknown if self.lost >= 3 => vec![Found {
                key: "metadata:unreachable".into(),
                weight: Weight::Notice,
                title: "TMDB cannot be reached".into(),
                detail: "New titles wait for their artwork and details. \
                         Everything in the library keeps working."
                    .into(),
                remedy: Some(Remedy::LookAgain),
                unnamed: None,
            }],
            _ => Vec::new(),
        }
    }
}

/// Goes on with everything that only failed because TMDB refused the key.
async fn try_again(pool: &PgPool) {
    let problems = MediaProblems::new(pool.clone());
    match problems.try_again(ProblemCode::ProviderKeyRefused).await {
        Ok(0) => {}
        Ok(files) => info!(
            "TMDB accepts the key now, so {} looked up again",
            many(files, "file is", "files are")
        ),
        Err(error) => {
            warn!(%error, "files that TMDB refused are not looked up again");
        }
    }
}

async fn library_folders(state: &AppState) -> Option<Vec<Found>> {
    let repository = &state.unit_of_work().libraries;
    let libraries = stored(repository.list_libraries()).await?;
    if libraries.is_empty() {
        return Some(vec![Found {
            key: "folder:none".into(),
            weight: Weight::Notice,
            title: "There is no library yet".into(),
            detail: "Add one with your films or series, so that there is \
                     something to watch."
                .into(),
            remedy: Some(Remedy::OpenLibrary { id: String::new() }),
            unnamed: None,
        }]);
    }
    let enabled = libraries.iter().filter(|library| library.enabled);
    let folders = enabled.flat_map(|library| {
        let paths = library.paths.iter().enumerate();
        paths.map(move |(at, path)| async move {
            let said = state.folders().ask(path).await;
            said.wrong.map(|why| unusable(library, at, why))
        })
    });
    Some(join_all(folders).await.into_iter().flatten().collect())
}

/// The folder number `at` of a library cannot be used.
fn unusable(library: &Library, at: usize, why: Wrong) -> Found {
    let id = library.id;
    let of = |library: &str, folder: &str| Found {
        key: format!("folder:{id}:{at}"),
        weight: Weight::Attention,
        title: format!("A folder of {library} {why}"),
        detail: format!(
            "{folder} cannot be scanned. Its titles stay in the library for \
             now, but they do not play. Titles of a folder that you took out \
             stay until this one can be scanned."
        ),
        remedy: None,
        unnamed: None,
    };
    let unnamed = of("a library that you may not see", "It");
    let named = Found {
        remedy: Some(Remedy::OpenLibrary { id: id.to_string() }),
        ..of(&library.name, &library.paths[at].display().to_string())
    };
    named.or(id, unnamed)
}

/// A folder that the server writes to.
struct Own {
    name: &'static str,
    path: PathBuf,
    /// The folder in there that has to be the server's, if somebody else may
    /// own the one around it.
    inside: Option<PathBuf>,
    /// What the server keeps there.
    keeps: &'static str,
    remedy: Remedy,
}

/// Whether the disks with the server's own files answer and have room.
async fn room(state: &AppState) -> Vec<Found> {
    let (store, config) = (state.settings_store(), state.config());
    let setting = |key: &str| Remedy::OpenSetting { key: key.into() };
    let own = |name, path: &Path, keeps, remedy| Own {
        name,
        path: path.to_owned(),
        inside: None,
        keeps,
        remedy,
    };
    let all = [
        own(
            "the server's own folder",
            store.home(),
            "settings, history and artwork",
            Remedy::LookAgain,
        ),
        Own {
            inside: Some(config.cache.review()),
            ..own(
                "the cache folder",
                config.cache_root(),
                "artwork and converted films",
                setting(folders::CACHE.name()),
            )
        },
        own(
            "the artwork folder",
            config.image_cache_dir(),
            "artwork",
            setting(folders::IMAGES.name()),
        ),
        own(
            "the folder for converted films",
            config.transcode_cache_dir(),
            "converted films",
            setting(folders::CONVERTED.name()),
        ),
        own(
            "the backup folder",
            &Places::of(store).folder,
            "backups",
            setting(catalog::backup::FOLDER.name()),
        ),
    ];
    let said = all.iter().map(|one| {
        let path = one.inside.as_ref().unwrap_or(&one.path);
        state.folders().disk(path)
    });
    let said = join_all(said).await;
    let mut found = lacking(all.into_iter().zip(said));
    let now = state.settings();
    let replaced = config.cache.replaced.iter();
    found.extend(replaced.filter_map(|one| {
        let setting = one.setting?;
        let is_chosen = now.value(setting) == config.settings.value(setting);
        Some(unusable_since_start(one, setting, is_chosen))
    }));
    found
}

/// A folder that somebody chose and that did not work at the start.
fn unusable_since_start(
    one: &Replaced,
    setting: &Setting,
    is_chosen: bool,
) -> Found {
    let help = if is_chosen {
        one.advice()
    } else {
        "Restart the server to use the folder that was chosen since".into()
    };
    Found {
        key: format!("room:{}:replaced", setting.key),
        weight: Weight::Attention,
        title: format!("The {} cannot be used", setting.title.to_lowercase()),
        detail: format!("{}. {help}.", one.told()),
        remedy: Some(Remedy::OpenSetting {
            key: setting.key.into(),
        }),
        unnamed: None,
    }
}

/// The places that cannot be used, and those whose disk is full, or nearly.
/// Often they are all on one disk, or in one folder, which is told once.
fn lacking(
    places: impl Iterator<Item = (Own, Result<(u64, Disk), Wrong>)>,
) -> Vec<Found> {
    let (mut disks, mut found) = (Vec::new(), Vec::new());
    let mut closed: Vec<PathBuf> = Vec::new();
    for (own, said) in places {
        let (name, path) = (own.name, own.path.display());
        let (key, weight, title, detail) = match said {
            // The server makes one when it has something to put there.
            Err(MISSING) => continue,
            Err(_) if closed.iter().any(|one| own.path.starts_with(one)) => {
                continue;
            }
            Err(why) => {
                closed.push(own.path.clone());
                (
                    format!("room:{path}:closed"),
                    Weight::Trouble,
                    format!("{} {why}", capital(name)),
                    format!(
                        "Ferrex keeps {} in {path}. Check the disk or the \
                         share that it is on, and who may use it.",
                        own.keeps
                    ),
                )
            }
            Ok((disk, _)) if disks.contains(&disk) => continue,
            Ok((disk, Disk { free, .. })) => {
                disks.push(disk);
                let weight = match free {
                    free if free < NO_ROOM => Weight::Trouble,
                    free if free < LITTLE_ROOM => Weight::Attention,
                    _ => continue,
                };
                (
                    format!("room:{path}"),
                    weight,
                    format!("The disk of {name} is almost full"),
                    format!(
                        "{path} has {} left. Make room there, because \
                         Ferrex keeps {} on that disk.",
                        write_size(free >> 20 << 20),
                        own.keeps
                    ),
                )
            }
        };
        found.push(Found {
            key,
            weight,
            title,
            detail,
            remedy: Some(own.remedy),
            unnamed: None,
        });
    }
    found
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(key: &str, weight: Weight) -> Found {
        Found {
            key: key.into(),
            weight,
            title: key.into(),
            detail: String::new(),
            remedy: None,
            unnamed: None,
        }
    }

    #[test]
    fn a_wrong_setting_is_the_same_on_another_line() {
        let read = |text: &str| {
            let reading = ferrex_settings::file::read(text, "ferrex.toml");
            let problems = reading.unwrap().problems.into_iter();
            let found = problems.map(misread).map(|one| (one.key, one.title));
            found.collect::<Vec<_>>()
        };
        let title = |line| {
            format!("A setting in ferrex.toml, line {line} cannot be used")
        };
        let text = "[scanning.watch]\nevery = \"often\"\nslowest = \"never\"\n";
        let first = read(text);
        let below = read(&format!("# For the old disks.\n{text}"));
        assert_eq!((first.len(), below.len()), (2, 2));
        for (line, (one, same)) in (2..).zip(first.iter().zip(&below)) {
            assert_eq!(one.0, same.0);
            assert_eq!((&one.1, &same.1), (&title(line), &title(line + 1)));
        }
        assert_ne!(first[0].0, first[1].0);

        // Two variables can be wrong in the same way.
        let key = |place: &str| {
            let (place, message) = (place.into(), "has to be on or off".into());
            misread(Problem { place, message }).key
        };
        assert_ne!(key("FERREX__A"), key("FERREX__B"));
    }

    #[test]
    fn what_waits_for_a_restart_is_told_until_then() {
        use ferrex_settings::{
            Layer, Value,
            catalog::{metadata, network, scanning},
        };
        let with = |all: &[(&'static Setting, &str)]| {
            let mut set = Layer::default();
            for (setting, value) in all {
                let value = setting.kind.check(&Value::Text((*value).into()));
                set.set(setting, Some(value.unwrap()));
            }
            Settings::default().with_set(set)
        };
        let started = with(&[(network::LISTEN.setting(), "127.0.0.1")]);
        let told = |now: &Settings| {
            let found = not_in_use(&started, now)?;
            assert_eq!(found.key, "settings:restart");
            assert_eq!(found.weight, Weight::Notice);
            Some((found.title, found.detail, found.remedy))
        };
        assert_eq!(told(&started), None);

        let mut all = vec![
            (network::LISTEN.setting(), "127.0.0.1"),
            (metadata::LANGUAGE.setting(), "de-DE"),
        ];
        assert_eq!(told(&with(&all)), None, "a language counts at once");
        all.push((scanning::WATCH_EVERY.setting(), "5m"));
        let one = (
            "A changed setting waits for a restart".to_owned(),
            "Time between checks counts after the next restart. Until then \
             the server goes on with the old value."
                .to_owned(),
            Some(Remedy::OpenSetting {
                key: "scanning.watch.every".into(),
            }),
        );
        assert_eq!(told(&with(&all)), Some(one));
        // What was set at the start counts as well once it is taken back.
        let (title, detail, _) = told(&with(&all[1..])).unwrap();
        assert_eq!(title, "2 changed settings wait for a restart");
        assert!(
            detail.starts_with("Time between checks and Listen on count"),
            "{detail}"
        );
    }

    #[test]
    fn a_scan_that_was_refused_ends_the_trust_in_a_key() {
        let ago = |minutes| Utc::now() - TimeDelta::minutes(minutes);
        let said = |answer| KeyCheck {
            last: Some(("key".into(), ago(10), answer)),
            ..KeyCheck::default()
        };
        let accepted = said(Answer::Accepted);
        assert_eq!(accepted.known("key", None), Some(Answer::Accepted));
        let before = accepted.known("key", Some(ago(20)));
        assert_eq!(before, Some(Answer::Accepted), "it was corrected since");
        assert_eq!(accepted.known("key", Some(ago(1))), None);
        assert_eq!(accepted.known("another", None), None);
        let refused = said(Answer::Refused).known("key", None);
        assert_eq!(refused, None, "it may be allowed again");
    }

    #[test]
    fn files_are_tried_again_when_the_key_works_but_not_forever() {
        let ago = |hours| Utc::now() - TimeDelta::hours(hours);
        let mut check = KeyCheck::default();
        assert!(check.goes_on(), "nobody knows what was before");
        check.tried = Some(ago(0));
        check.last = Some(("key".into(), ago(0), Answer::Refused));
        assert!(check.goes_on(), "it is accepted at last");
        check.last = Some(("key".into(), ago(0), Answer::Accepted));
        assert!(!check.goes_on(), "the reason is another one");
        check.tried = Some(ago(2));
        assert!(check.goes_on());
    }

    #[test]
    fn a_full_disk_is_told_once_with_what_to_do() {
        let on = |disk, free| {
            let (place, size) = ("/".into(), 1 << 40);
            Ok((disk, Disk { place, size, free }))
        };
        let look = |cache| {
            let home = ("the server's own folder", "/config", "settings");
            let cached = ("the cache folder", "/cache", "artwork");
            let own = |(name, path, keeps): (_, &str, _)| Own {
                name,
                path: path.into(),
                inside: None,
                keeps,
                remedy: Remedy::LookAgain,
            };
            let all = [(own(home), on(1, NO_ROOM - 1)), (own(cached), cache)];
            let found = lacking(all.into_iter()).into_iter();
            let found = found.map(|one| (one.weight, one.title, one.detail));
            found.collect::<Vec<_>>()
        };
        let full = (
            Weight::Trouble,
            "The disk of the server's own folder is almost full".to_owned(),
            "/config has 499 MB left. Make room there, because Ferrex keeps \
             settings on that disk."
                .to_owned(),
        );
        assert_eq!(look(on(1, NO_ROOM - 1)), [full.clone()], "one disk");
        assert_eq!(look(on(2, LITTLE_ROOM)), [full.clone()], "enough");
        assert_eq!(look(Err(MISSING)), [full.clone()], "nothing to keep yet");
        let two = look(on(2, LITTLE_ROOM - 1));
        assert_eq!(two[1].0, Weight::Attention, "{two:?}");
        let closed = (
            Weight::Trouble,
            "The cache folder does not answer".to_owned(),
            "Ferrex keeps artwork in /cache. Check the disk or the share \
             that it is on, and who may use it."
                .to_owned(),
        );
        assert_eq!(look(Err("does not answer")), [full, closed]);
    }

    #[test]
    fn an_update_only_takes_along_what_is_in_the_container() {
        let home = tempfile::tempdir().unwrap();
        let lost = || lost_with_the_container(home.path());
        assert_eq!(
            lost().title,
            "Settings are lost when the container is updated"
        );
        assert!(!lost().detail.contains("accounts"));
        std::fs::create_dir(home.path().join("postgres")).unwrap();
        assert_eq!(
            lost().title,
            "Everything is lost when the container is updated"
        );
        assert!(lost().detail.contains("accounts, history and settings"));
    }

    #[test]
    fn a_chosen_folder_that_does_not_work_says_what_helps() {
        let replaced = Replaced {
            setting: None,
            chosen: "/ssd/cache".into(),
            used: "/config/cache".into(),
            why: "/ssd/cache cannot be written to: Permission denied".into(),
        };
        let cache = folders::CACHE.setting();
        let found = |is_chosen| {
            let one = unusable_since_start(&replaced, cache, is_chosen);
            assert_eq!(one.key, "room:folders.cache:replaced");
            assert_eq!(one.title, "The cache folder cannot be used");
            one.detail
        };
        let now = "/ssd/cache cannot be written to: Permission denied. Ferrex \
                   uses /config/cache until the next start.";
        assert_eq!(
            found(true),
            format!(
                "{now} Connect the disk or let Ferrex write there, and \
                 restart the server. Or choose another folder."
            )
        );
        assert_eq!(
            found(false),
            format!(
                "{now} Restart the server to use the folder that was chosen \
                 since."
            )
        );
    }

    #[test]
    fn a_folder_that_is_gone_is_told_without_those_in_it() {
        let gone = |path: &str| {
            let own = Own {
                name: "the folder",
                path: path.into(),
                inside: None,
                keeps: "artwork",
                remedy: Remedy::LookAgain,
            };
            (own, Err("does not answer"))
        };
        let all = ["/cache", "/cache/images", "/cache/transcode", "/art"];
        let found = lacking(all.into_iter().map(gone)).into_iter();
        let keys = found.map(|one| one.key).collect::<Vec<_>>();
        assert_eq!(keys, ["room:/cache:closed", "room:/art:closed"]);
    }

    #[tokio::test]
    async fn only_a_look_that_began_afterwards_counts() {
        let needs = Needs::default();
        let done = |part: Part, to: u64| {
            needs.0.done.send_modify(|done| {
                done.insert(part, to);
            });
        };
        for part in Part::ALL {
            done(part, 0);
        }
        let mut looked = std::pin::pin!(needs.look_again());
        let moment = Duration::from_millis(20);
        assert!(timeout(moment, &mut looked).await.is_err());
        for part in Part::ALL.into_iter().skip(1) {
            done(part, 1);
        }
        assert!(timeout(moment, &mut looked).await.is_err(), "one is left");
        done(Part::Home, 1);
        timeout(moment, looked).await.unwrap();
    }

    #[test]
    fn only_what_nobody_has_seen_is_told() {
        let title =
            |new, all| waiting(Unseen { new, all }).map(|found| found.title);
        for (new, all, said) in [
            (0, 0, None),
            (0, 7, None),
            (1, 1, Some("A file waits for a decision")),
            (1, 7, Some("One more file waits for a decision")),
            (3, 3, Some("3 files wait for a decision")),
            (3, 7, Some("3 more files wait for a decision")),
        ] {
            assert_eq!(title(new, all).as_deref(), said, "{new} of {all}");
        }
    }

    #[test]
    fn a_need_keeps_its_beginning_until_it_is_over() {
        let needs = Needs::default();
        let keys = |needs: &Needs| {
            let all = needs.list(|_| true).into_iter();
            all.map(|need| need.key).collect::<Vec<_>>()
        };
        needs.report("folder", vec![found("folder:/a", Weight::Attention)]);
        let since = lock(&needs.0.all)["folder:/a"].1;
        needs.report("room", vec![found("room:/config", Weight::Trouble)]);
        assert_eq!(keys(&needs), ["room:/config", "folder:/a"]);

        let both = ["folder:/a", "folder:/b"];
        let both = both.map(|key| found(key, Weight::Attention)).to_vec();
        needs.report("folder", both);
        assert_eq!(lock(&needs.0.all)["folder:/a"].1, since);
        needs.report("folder", Vec::new());
        assert_eq!(keys(&needs), ["room:/config"], "other looks stay");
    }

    #[test]
    fn files_that_fall_behind_are_told_with_what_helps() {
        let full = Trouble::Unwritten {
            path: "/config/people.json".into(),
            why: "No space left on device".into(),
        };
        let found = not_kept(&full, false).unwrap();
        assert_eq!(
            found.detail,
            "/config/people.json cannot be written: No space left on device. \
             The server tries again by itself. If the database is lost now, \
             recent changes to accounts and libraries go with it."
        );
        assert_eq!(found.remedy, Some(Remedy::LookAgain));

        let gone = Trouble::Database("the connection was closed".into());
        assert!(not_kept(&gone, false).is_none(), "it is told already");
        let found = not_kept(&gone, true).unwrap();
        let start = "The database reports: the connection was closed. \
                     Restart the server to try again. If the database";
        assert!(found.detail.starts_with(start), "{}", found.detail);
        assert_eq!(found.remedy, None);
    }
}
