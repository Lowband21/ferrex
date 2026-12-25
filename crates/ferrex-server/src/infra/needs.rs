//! Knows what the server needs from its operator.
//!
//! Every few moments the server looks at what it depends on. What is wrong
//! is kept, with the time it began, until it is right again, so that nobody
//! has to find it in the log.

use crate::infra::{app_state::AppState, folders::PATIENCE};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::health::{Need, Remedy, Weight};
use ferrex_core::{
    database::repositories::library_facts,
    infra::media::providers::tmdb_api_provider::ProviderError,
};
use ferrex_settings::{
    catalog::{self, folders, metadata::TMDB_KEY},
    write_size,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::{sync::Notify, time::timeout};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// Between two looks.
const PAUSE: Duration = Duration::from_secs(30);
/// A key that worked keeps working.
const KEY_TRUSTED: Duration = Duration::from_secs(6 * 3_600);
/// Below this, a disk fills up within days.
const LITTLE_ROOM: u64 = 5 << 30;
/// Below this, the server cannot work for long.
const NO_ROOM: u64 = 500 << 20;

/// Something that was found to be wrong.
#[derive(Debug, Clone)]
struct Found {
    key: String,
    weight: Weight,
    title: String,
    detail: String,
    remedy: Option<Remedy>,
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
    /// The heaviest first, and the oldest first among equals.
    pub fn list(&self) -> Vec<Need> {
        let all = lock(&self.0.all);
        let mut all: Vec<_> = all.values().cloned().collect();
        all.sort_by_key(|(found, since)| {
            (std::cmp::Reverse(found.weight), *since)
        });
        all.into_iter()
            .map(|(found, since)| Need {
                key: found.key,
                weight: found.weight,
                since: since.to_rfc3339_opts(SecondsFormat::Secs, true),
                title: found.title,
                detail: found.detail,
                remedy: found.remedy,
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
        needs.report("settings", settings(&state));
        needs.report("metadata", key.look(&state).await);
        needs.report("folder", library_folders(&state).await);
        needs.report("room", room(&state));
        needs.report("backup", backups(&state));
        needs.report("conversion", conversions(&state));
        needs.report("jobs", jobs(&state).await);
        needs.0.looked.notify_waiters();
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(PAUSE) => {}
            () = needs.0.look.notified() => key.again(),
        }
    }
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
    });
    failed.into_iter().collect()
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
        })
        .collect();
    let postgres = state.postgres();
    let crash = library_facts::crashes(postgres.pool()).await;
    // A database that does not answer is told already.
    if let Ok(Some(crash)) = crash {
        found.push(Found {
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
        });
    }
    found
}

/// Films that broke while they were converted. Several of them usually have
/// one cause, so they are told together.
fn conversions(state: &AppState) -> Vec<Found> {
    let mut broken = state.playbacks().broken();
    let count = broken.len();
    let Some(last) = broken.pop() else {
        return Vec::new();
    };
    let title = match count {
        1 => "A film could not be converted".into(),
        _ => format!("{count} films could not be converted"),
    };
    let film = if last.title.is_empty() {
        "It"
    } else {
        &last.title
    };
    let who = match last.user.as_str() {
        "" => String::new(),
        user => format!(" for {user}"),
    };
    vec![Found {
        key: "conversion:broken".into(),
        weight: Weight::Attention,
        title,
        detail: format!(
            "{film} stopped{who}. {}. If other films stop as well, test the \
             hardware.",
            last.why.trim_end_matches('.')
        ),
        remedy: Some(Remedy::OpenPlayback),
    }]
}

/// What the metadata provider said about the key, and when.
#[derive(Default)]
struct KeyCheck {
    last: Option<(String, Instant, Answer)>,
    /// One lost connection is not worth telling.
    lost: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Accepted,
    Refused,
    Unknown,
}

impl KeyCheck {
    fn again(&mut self) {
        self.last = None;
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
            }];
        };
        let known = self.last.as_ref().and_then(|(asked, when, answer)| {
            let holds = match answer {
                Answer::Accepted => KEY_TRUSTED,
                Answer::Refused => Duration::from_secs(300),
                Answer::Unknown => PAUSE,
            };
            (*asked == key && when.elapsed() < holds).then_some(*answer)
        });
        let answer = match known {
            Some(answer) => answer,
            None => {
                let answer = match state.metadata_provider().try_key(&key).await
                {
                    Ok(()) => Answer::Accepted,
                    Err(ProviderError::InvalidApiKey) => Answer::Refused,
                    Err(_) => Answer::Unknown,
                };
                self.last = Some((key, Instant::now(), answer));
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
            }],
            Answer::Unknown if self.lost >= 3 => vec![Found {
                key: "metadata:unreachable".into(),
                weight: Weight::Notice,
                title: "TMDB cannot be reached".into(),
                detail: "New titles wait for their artwork and details. \
                         Everything in the library keeps working."
                    .into(),
                remedy: Some(Remedy::LookAgain),
            }],
            _ => Vec::new(),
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
        }];
    }
    let mut found = Vec::new();
    for library in libraries.iter().filter(|library| library.enabled) {
        for path in &library.paths {
            let Some(why) = state.folders().ask(path).await.wrong else {
                continue;
            };
            let path = path.display();
            found.push(Found {
                key: format!("folder:{path}"),
                weight: Weight::Attention,
                title: format!("A folder of {} {why}", library.name),
                detail: format!(
                    "{path} cannot be scanned. Its titles stay in the library \
                     for now, but they do not play."
                ),
                remedy: Some(Remedy::OpenLibrary {
                    id: library.id.to_string(),
                }),
            });
        }
    }
    found
}

/// Whether the disks with the server's own files have room.
fn room(state: &AppState) -> Vec<Found> {
    let config = state.config();
    let places = [
        (
            "the server's own folder",
            state.settings_store().home(),
            None,
        ),
        (
            "the cache folder",
            config.cache_root(),
            Some(&folders::CACHE),
        ),
    ];
    let mut found: Vec<Found> = Vec::new();
    for (name, path, setting) in places {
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
                "{} has {} left. Ferrex cannot store artwork, history or \
                 settings on a full disk.",
                path.display(),
                write_size(free >> 20 << 20)
            ),
            remedy: setting.map(|key| Remedy::OpenSetting {
                key: key.name().into(),
            }),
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
        }
    }

    #[test]
    fn a_need_keeps_its_beginning_until_it_is_over() {
        let needs = Needs::default();
        let keys = |needs: &Needs| {
            let all = needs.list().into_iter();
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
}
