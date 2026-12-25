//! Knows what the server needs from its operator.
//!
//! Every few moments the server looks at what it depends on. What is wrong
//! is kept, with the time it began, until it is right again, so that nobody
//! has to find it in the log.

use crate::infra::keep::Trouble;
use crate::infra::{
    app_state::AppState, connections, folders::PATIENCE, machine,
};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use ferrex_console::{
    clock::many,
    health::{Need, Remedy, Weight},
};
use ferrex_core::{
    database::repositories::{
        library_facts,
        media_problems::MediaProblems,
        reviews::{Reviews, Unseen},
    },
    domain::scan::orchestration::ProblemCode,
    infra::media::providers::tmdb_api_provider::ProviderError,
    types::LibraryId,
};
use ferrex_settings::{
    catalog::{self, folders, metadata::TMDB_KEY},
    write_size,
};
use sqlx::PgPool;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{sync::Notify, time::timeout};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Between two looks.
const PAUSE: Duration = Duration::from_secs(30);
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
    look: Notify,
    looked: Notify,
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
        self.0.look.notify_one();
    }

    /// Looks again right now, and waits a moment for the result.
    pub async fn look_again(&self) {
        let looked = self.0.looked.notified();
        self.soon();
        let _ = timeout(PATIENCE + Duration::from_secs(2), looked).await;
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
    let needs = state.needs().clone();
    let mut key = KeyCheck::default();
    loop {
        needs.report("home", home(&state));
        needs.report("settings", settings(&state));
        needs.report("metadata", key.look(&state).await);
        needs.report("folder", library_folders(&state).await);
        needs.report("room", room(&state));
        needs.report("backup", backups(&state));
        needs.report("kept", kept(&state));
        needs.report("conversion", conversions(&state));
        needs.report("jobs", jobs(&state).await);
        needs.report("match", matches(&state).await);
        needs.report("connection", connections::needs(&state).await);
        needs.0.looked.notify_waiters();
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(PAUSE) => {}
            () = needs.0.look.notified() => {
                key.again();
                if let Some(keeper) = state.keeper() {
                    keeper.try_again().await;
                }
            }
        }
    }
}

/// Whether what the server keeps outlives the container it runs in.
fn home(state: &AppState) -> Vec<Found> {
    let home = state.settings_store().home();
    if !machine::goes_with_the_container(home) {
        return Vec::new();
    }
    let home = home.display();
    vec![Found {
        key: "home:container".into(),
        weight: Weight::Trouble,
        title: "Everything is lost when the container is updated".into(),
        detail: format!(
            "No folder of the machine is mapped to {home}, so accounts, \
             history and settings are inside the container. Make a backup \
             and download it. Then set the container up again with a folder \
             for {home}, and put the backup into `backups` in there before \
             it starts."
        ),
        remedy: None,
        unnamed: None,
    }]
}

fn settings(state: &AppState) -> Vec<Found> {
    let problems = state.settings_store().problems().into_iter();
    problems
        .map(|problem| Found {
            key: format!("settings:{}", problem.place),
            weight: Weight::Attention,
            title: format!("A setting in {} cannot be used", problem.place),
            detail: format!(
                "It {}. The server goes on with the value it had.",
                problem.message.trim_end_matches('.')
            ),
            remedy: None,
            unnamed: None,
        })
        .collect()
}

fn backups(state: &AppState) -> Vec<Found> {
    let failed = state.backups().failed().map(|why| Found {
        key: "backup:failed".into(),
        weight: Weight::Attention,
        title: "The last backup could not be made".into(),
        detail: format!("{why}. The server tries again in an hour."),
        remedy: Some(Remedy::OpenSetting {
            key: catalog::backup::FOLDER.name().into(),
        }),
        unnamed: None,
    });
    failed.into_iter().collect()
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
async fn jobs(state: &AppState) -> Vec<Found> {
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
                task.result.unwrap_or_default().trim_end_matches('.')
            ),
            remedy: Some(Remedy::OpenJobs),
            unnamed: None,
        })
        .collect();
    let postgres = state.postgres();
    let crash = library_facts::crashes(postgres.pool()).await;
    // A database that does not answer is told already.
    if let Ok(Some(crash)) = crash {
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
    found
}

/// Files without a title or with a doubtful one, if there are any that nobody
/// has seen in the list of them.
async fn matches(state: &AppState) -> Vec<Found> {
    let postgres = state.postgres();
    let reviews = Reviews::new(postgres.pool().clone());
    // A database that does not answer is told already.
    let unseen = reviews.unseen().await.unwrap_or_default();
    waiting(unseen).into_iter().collect()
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
    let why = last.why.trim_end_matches('.');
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
                         cast until you add a TMDB key. It is free."
                    .into(),
                remedy,
                unnamed: None,
            }];
        };
        let postgres = state.postgres();
        // A database that does not answer is told already.
        let refused = library_facts::key_refused(postgres.pool()).await;
        let refused = refused.unwrap_or_default();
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
                self.last = Some((key, asked, answer));
                self.lost = match answer {
                    Answer::Unknown => self.lost.saturating_add(1),
                    _ => 0,
                };
                answer
            }
        };
        match answer {
            Answer::Refused => vec![Found {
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

async fn library_folders(state: &AppState) -> Vec<Found> {
    let libraries = state.unit_of_work().libraries.list_libraries().await;
    let libraries = match libraries {
        Ok(libraries) => libraries,
        Err(error) => {
            return vec![Found {
                key: "folder:database".into(),
                weight: Weight::Trouble,
                title: "The database does not answer".into(),
                detail: format!("Nobody can browse or sign in. {error}"),
                remedy: Some(Remedy::LookAgain),
                unnamed: None,
            }];
        }
    };
    if libraries.is_empty() {
        return vec![Found {
            key: "folder:none".into(),
            weight: Weight::Notice,
            title: "There is no library yet".into(),
            detail: "Add one with your films or series, so that there is \
                     something to watch."
                .into(),
            remedy: Some(Remedy::OpenLibrary { id: String::new() }),
            unnamed: None,
        }];
    }
    let mut found = Vec::new();
    for library in libraries.iter().filter(|library| library.enabled) {
        for (at, path) in library.paths.iter().enumerate() {
            let Some(why) = state.folders().ask(path).await.wrong else {
                continue;
            };
            let id = library.id;
            let of = |library: &str, folder: &str| Found {
                key: format!("folder:{id}:{at}"),
                weight: Weight::Attention,
                title: format!("A folder of {library} {why}"),
                detail: format!(
                    "{folder} cannot be scanned. Its titles stay in the \
                     library for now, but they do not play."
                ),
                remedy: None,
                unnamed: None,
            };
            let unnamed = of("a library that you may not see", "It");
            let named = Found {
                remedy: Some(Remedy::OpenLibrary { id: id.to_string() }),
                ..of(&library.name, &path.display().to_string())
            };
            found.push(named.or(id, unnamed));
        }
    }
    found
}

/// Whether the disks with the server's own files have room.
fn room(state: &AppState) -> Vec<Found> {
    let places = [
        (
            "the server's own folder",
            state.settings_store().home(),
            Remedy::LookAgain,
        ),
        (
            "the cache folder",
            state.config().cache_root(),
            Remedy::OpenSetting {
                key: folders::CACHE.name().into(),
            },
        ),
    ];
    full(places, free)
}

/// The places whose disk is full, or nearly. Often they are all on one disk,
/// which is told once.
fn full(
    places: [(&str, &Path, Remedy); 2],
    free: impl Fn(&Path) -> Option<u64>,
) -> Vec<Found> {
    let (mut disks, mut found) = (Vec::new(), Vec::new());
    for (name, path, remedy) in places {
        let disk = fs::metadata(path).map(|about| about.dev()).ok();
        if disks.contains(&disk) {
            continue;
        }
        disks.push(disk);
        let Some(free) = free(path) else { continue };
        let weight = match free {
            free if free < NO_ROOM => Weight::Trouble,
            free if free < LITTLE_ROOM => Weight::Attention,
            _ => continue,
        };
        found.push(Found {
            key: format!("room:{}", path.display()),
            weight,
            title: format!("The disk of {name} is almost full"),
            detail: format!(
                "{} has {} left. Make room there: on a full disk Ferrex \
                 cannot store artwork, history or settings.",
                path.display(),
                write_size(free >> 20 << 20)
            ),
            remedy: Some(remedy),
            unnamed: None,
        });
    }
    found
}

/// How many bytes are left on the disk of a folder.
pub fn free(path: &Path) -> Option<u64> {
    let about = rustix::fs::statvfs(path).ok()?;
    Some(about.f_bavail.saturating_mul(about.f_frsize))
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
        let home = tempfile::tempdir().unwrap();
        let cache = home.path().join("cache");
        fs::create_dir(&cache).unwrap();
        let places = [
            ("the server's own folder", home.path(), Remedy::LookAgain),
            ("the cache folder", cache.as_path(), Remedy::LookAgain),
        ];
        let found = full(places.clone(), |_| Some(NO_ROOM - 1));
        let [one] = found.as_slice() else {
            panic!("{found:?}")
        };
        assert_eq!(one.weight, Weight::Trouble);
        assert!(one.remedy.is_some());
        assert!(full(places, |_| Some(LITTLE_ROOM)).is_empty());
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
