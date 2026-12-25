//! Backups that are not where the server has put them.
//!
//! The disk or the share with them can be missing. If the database is gone as
//! well, the server begins anew, and nobody would hear that the history from
//! before still exists. At any other time nobody would hear that there is no
//! backup left. So the server remembers that it had one.

use super::{Places, forget, list, names, parse, read_json};
use crate::infra::config::store::replace;
use chrono::{DateTime, Local, SubsecRound, Utc};
use ferrex_console::{capital, health::Weight};
use ferrexctl::util::in_a_container;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use tracing::warn;

/// The latest backup.
pub const MADE: &str = "backup-made.json";
/// What is missing, until it is back or somebody goes on without it.
pub const MISSED: &str = "backup-missed.json";

/// The latest backup, to know later that there was one.
#[derive(Debug, Serialize, Deserialize)]
struct Last {
    name: String,
    at: DateTime<Utc>,
    folder: PathBuf,
}

/// Backups that were not there.
#[derive(Debug, Serialize, Deserialize)]
struct Missed {
    /// When that was noticed. If the history is `lost`, a new one began then.
    at: DateTime<Utc>,
    /// What was wrong, as in `/backups did not answer`.
    why: String,
    /// The one that should have been there.
    last: Last,
    /// Whether the database was gone as well.
    lost: bool,
}

/// What to tell about backups that are missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub weight: Weight,
    pub title: &'static str,
    pub detail: String,
}

impl Missed {
    fn now(places: &Places, answers: bool, last: Last, lost: bool) -> Self {
        Self {
            // The names of backups have no fractions of a second either.
            at: Utc::now().trunc_subsecs(0),
            why: what_was_wrong(&places.folder, answers),
            last,
            lost,
        }
    }

    fn is_from_before(&self, name: &str) -> bool {
        parse(name).0.is_some_and(|made| made < self.at)
    }
}

/// Remembers the latest backup, or that there is none any more.
pub fn remember(places: &Places) {
    let made = places.home.join(MADE);
    match latest(places) {
        Some(last) => write(&made, &last),
        None => remove(&made),
    }
}

fn latest(places: &Places) -> Option<Last> {
    let name = names(&places.folder).into_iter().max()?;
    Some(Last {
        at: parse(&name).0?,
        name,
        folder: places.folder.clone(),
    })
}

/// Notes that the database was gone and that nothing brought it back. A new
/// server has nothing to miss.
pub fn lost(places: &Places, answers: bool) {
    let missed = places.home.join(MISSED);
    let before = read_json::<Missed>(&missed).map(|before| before.last);
    let mut last = read_json(&places.home.join(MADE)).or(before);
    if last.is_none() && answers {
        // One that somebody brought here did not work.
        last = latest(places);
    }
    if let Some(last) = last {
        write(&missed, &Missed::now(places, answers, last, true));
    }
}

/// Since when there is a new history, while the one from before can still
/// come back.
pub fn begun(home: &Path) -> Option<DateTime<Utc>> {
    let missed: Missed = read_json(&home.join(MISSED))?;
    missed.lost.then_some(missed.at)
}

/// Notes that a backup was restored. One from before is what was missing.
pub fn restored(home: &Path, name: &str) {
    let file = home.join(MISSED);
    let missed: Option<Missed> = read_json(&file);
    if missed.is_some_and(|missed| missed.is_from_before(name)) {
        remove(&file);
    }
}

/// The backup that should be there, if any are missing.
pub fn name(home: &Path) -> Option<String> {
    let missed: Missed = read_json(&home.join(MISSED))?;
    Some(missed.last.name)
}

/// Goes on without what is missing.
pub fn give_up(home: &Path) -> io::Result<()> {
    // As long as this is there, the next look would miss it again.
    forget(&home.join(MADE))?;
    forget(&home.join(MISSED))
}

/// Looks whether something is missing. `answers` says whether the folder
/// does.
pub fn look(places: &Places, answers: bool) -> Option<Missing> {
    let file = places.home.join(MISSED);
    let missed = read_json(&file).or_else(|| gone(places, answers));
    let Some(missed) = missed else {
        // An earlier version did not remember them.
        if answers && !places.home.join(MADE).exists() {
            remember(places);
        }
        return None;
    };
    let mut before = if answers {
        list(&places.folder)
    } else {
        Vec::new()
    };
    before.retain(|one| missed.is_from_before(&one.name));
    let usable = before.iter().find(|one| one.problem.is_none());
    let is_over = if missed.lost {
        // The disk is there, but nothing on it brings the history back.
        !before.is_empty() && usable.is_none()
    } else {
        !before.is_empty() || missed.last.folder != places.folder
    };
    if is_over {
        remove(&file);
        return None;
    }
    let usable = usable.and_then(|one| parse(&one.name).0);
    Some(told(&missed, usable, &places.folder))
}

/// Notices that none is left where the latest one was. If nobody can look
/// there, that is told of the folder itself.
fn gone(places: &Places, answers: bool) -> Option<Missed> {
    let last: Last = read_json(&places.home.join(MADE))?;
    if !answers || last.folder != places.folder {
        return None;
    }
    let is_closed = fs::read_dir(&places.folder)
        .is_err_and(|error| error.kind() != ErrorKind::NotFound);
    if is_closed || !names(&places.folder).is_empty() {
        return None;
    }
    let missed = Missed::now(places, answers, last, false);
    write(&places.home.join(MISSED), &missed);
    Some(missed)
}

fn what_was_wrong(folder: &Path, answers: bool) -> String {
    let place = folder.display();
    if !answers {
        return format!("{place} did not answer");
    }
    match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            format!("{place} was missing")
        }
        Err(error) => format!("{place} could not be read: {error}"),
        Ok(_) if names(folder).is_empty() => {
            format!("there was no backup in {place}")
        }
        Ok(_) => format!("no backup in {place} could be restored"),
    }
}

/// Says what is missing and what helps. `usable` is from when the latest
/// backup is that can bring the history back.
fn told(
    missed: &Missed,
    usable: Option<DateTime<Utc>>,
    folder: &Path,
) -> Missing {
    let Missed { why, last, .. } = missed;
    let (at, made) = (said(missed.at), said(last.at));
    // A container does not see what was connected after its start.
    let connect = if in_a_container() {
        "Connect the disk or the share again and restart the container"
    } else {
        "Connect the disk or the share again"
    };
    if !missed.lost {
        return Missing {
            weight: Weight::Attention,
            title: "The backups are gone",
            detail: format!(
                "{} at {at}, although the server made a backup at {made}. \
                 {connect}, or new backups go to the wrong place.",
                capital(why)
            ),
        };
    }
    let help = match usable {
        Some(usable) => format!(
            "There is a backup from {}. Restore it to have everything as it \
             was then. The server first backs up how it is now.",
            said(usable)
        ),
        None => {
            let place = if last.folder == folder {
                String::new()
            } else {
                format!(" in {}", last.folder.display())
            };
            format!(
                "{connect}. Then restore the backup from {made}{place}. Until \
                 then the server deletes none from before."
            )
        }
    };
    Missing {
        weight: Weight::Trouble,
        title: "The history could not be brought back",
        detail: format!(
            "The database was gone when the server started at {at}, and \
             {why}. {help}"
        ),
    }
}

/// `04:00 on 24 December`, where the server is.
fn said(at: DateTime<Utc>) -> String {
    let at = at.with_timezone(&Local);
    at.format("%H:%M on %-d %B").to_string()
}

fn write(file: &Path, what: &impl Serialize) {
    let text = serde_json::to_string_pretty(what).map_err(io::Error::from);
    if let Err(error) = text.and_then(|text| replace(file, &text)) {
        let file = file.display();
        warn!(%file, %error, "cannot remember where the backups are");
    }
}

fn remove(file: &Path) {
    if let Err(error) = forget(file) {
        let file = file.display();
        warn!(%file, %error, "cannot forget what was missing");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::backup;
    use chrono::TimeDelta;
    use ferrex_console::backup::Why;

    #[test]
    fn backups_are_missed_until_they_are_back() {
        const GONE: Option<&str> = Some("The backups are gone");
        let home = tempfile::tempdir().unwrap();
        let places = Places {
            home: home.path().into(),
            folder: home.path().join("disk"),
            key: None,
        };
        let (folder, away) = (&places.folder, home.path().join("away"));
        let add = |at: DateTime<Utc>| {
            let name = backup::name(at, Why::Schedule);
            fs::write(folder.join(name), "").unwrap();
        };
        let title = |places: &Places| look(places, true).map(|one| one.title);

        lost(&places, true);
        assert_eq!(title(&places), None, "a new server misses nothing");
        fs::create_dir(folder).unwrap();
        lost(&places, true);
        assert_eq!(title(&places), None);
        // One from before the server remembered them.
        let yesterday = Utc::now() - TimeDelta::days(1);
        add(yesterday);
        assert_eq!(title(&places), None);

        fs::rename(folder, &away).unwrap();
        let other = Places {
            folder: home.path().join("other"),
            ..places.clone()
        };
        assert_eq!(title(&other), None, "it was only chosen just now");
        assert_eq!(look(&places, false), None, "it does not answer yet");
        assert_eq!(title(&places), GONE);
        let told = look(&places, false).unwrap();
        assert_eq!(told.weight, Weight::Attention);
        let from = format!("made a backup at {}", said(yesterday));
        assert!(told.detail.contains("was missing at"), "{told:?}");
        assert!(told.detail.contains(&from), "{told:?}");
        // The next one goes to the wrong place.
        fs::create_dir(folder).unwrap();
        add(Utc::now());
        remember(&places);
        assert_eq!(title(&places), GONE);
        fs::remove_dir_all(folder).unwrap();
        fs::rename(&away, folder).unwrap();
        assert_eq!(title(&places), None);

        fs::rename(folder, &away).unwrap();
        assert_eq!(title(&places), GONE);
        give_up(home.path()).unwrap();
        assert_eq!(title(&places), None, "nobody wants them any more");
    }
}
