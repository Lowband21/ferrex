//! What the server does in the background.

use crate::{
    Facts, Mood,
    clock::{Clock, many},
};
use serde::{Deserialize, Serialize};

/// Everything that is going on.
pub const JOBS: &str = "/api/v1/admin/jobs";
/// Has failed work done once more. The body is a [`Which`].
pub const TRY_AGAIN: &str = "/api/v1/admin/jobs/try-again";
/// Forgets failed work. The body is a [`Which`].
pub const FORGET: &str = "/api/v1/admin/jobs/forget";
/// Does one of the regular tasks now.
pub const RUN: &str = "/api/v1/admin/jobs/regular/{task}/run";

/// What the server does in the background.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Jobs {
    /// Work that belongs to libraries, by its kind.
    pub work: Vec<Work>,
    /// What failed for good, the latest first.
    pub failed: Vec<Failure>,
    /// What happens again and again.
    pub regular: Vec<Regular>,
}

/// How much there is of one kind of work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// Its name, which stays the same.
    pub kind: String,
    /// What to call it.
    pub title: String,
    /// Being done now.
    pub running: u64,
    /// Waiting for its turn.
    pub waiting: u64,
    /// Waiting for something else first, or for a while after a failure.
    pub later: u64,
    /// Failed for good.
    pub failed: u64,
    /// Done in the last 24 hours.
    pub done: u64,
    /// What is being worked on, a few of them.
    pub now: Vec<String>,
}

/// Work that failed for the same reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// Names this group.
    pub which: Which,
    /// What was tried.
    pub title: String,
    /// The library it belongs to.
    pub library: String,
    /// How many failed like this.
    pub count: u64,
    /// When the last one did.
    pub at: String,
    /// What was being worked on, a few of them.
    pub about: Vec<String>,
}

/// A group of failed work.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Which {
    /// The kind of work.
    pub kind: String,
    /// The library.
    pub library: String,
    /// Why it failed.
    pub reason: String,
}

/// Something that happens again and again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Regular {
    /// Its name, which stays the same.
    pub task: String,
    /// What to call it.
    pub title: String,
    /// What it does, in a sentence.
    pub help: String,
    /// Whether it is being done now.
    pub running: bool,
    /// When it was done last.
    pub last_at: Option<String>,
    /// What came of it.
    pub result: Option<String>,
    /// Whether it failed.
    pub failed: bool,
    /// When it is due.
    pub next_at: Option<String>,
}

impl Jobs {
    /// How much is being done or waits, and what of it failed.
    pub fn summary(&self) -> String {
        let sum = |count: fn(&Work) -> u64| self.work.iter().map(count).sum();
        let (running, waiting): (u64, u64) =
            (sum(|one| one.running), sum(|one| one.waiting));
        let regular = self.regular.iter().filter(|one| one.running).count();
        match (running + regular as u64, waiting) {
            (0, 0) => "Nothing to do".into(),
            (running, 0) => format!("{running} running"),
            (running, waiting) => {
                format!("{running} running, {waiting} waiting")
            }
        }
    }
}

impl Jobs {
    /// Work that is being done or waits.
    pub fn busy(&self) -> impl Iterator<Item = &Work> {
        let busy = |one: &&Work| one.running + one.waiting + one.later > 0;
        self.work.iter().filter(busy)
    }

    /// `14 jobs failed`, if any did.
    pub fn failures(&self) -> Option<String> {
        let sum: u64 = self.failed.iter().map(|one| one.count).sum();
        (sum > 0).then(|| format!("{} failed", many(sum, "job", "jobs")))
    }
}

impl Work {
    /// How much of it is where, for the columns beside its name.
    pub fn numbers(&self) -> [(&'static str, u64); 4] {
        [
            ("running", self.running),
            ("waiting", self.waiting),
            ("later", self.later),
            ("done today", self.done),
        ]
    }
}

impl Failure {
    /// Why it failed.
    pub fn words(&self) -> &str {
        reason(&self.which.reason)
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let code = &self.which.reason;
        let code = (self.words() != code).then(|| code.clone());
        let known = [
            ("Library", Some(self.library.clone())),
            ("Failed", Some(many(self.count, "time", "times"))),
            ("Last", Some(clock.say(&self.at))),
            ("Code", code),
        ];
        let known = known.into_iter();
        known
            .filter_map(|(name, value)| Some((name, value?)))
            .collect()
    }

    /// How many more there are than those it names.
    pub fn more(&self) -> u64 {
        self.count.saturating_sub(self.about.len() as u64)
    }
}

impl Regular {
    /// How it went last, or what it does if it never ran.
    pub fn said(&self, clock: &Clock) -> (String, Mood) {
        match (&self.result, &self.last_at) {
            _ if self.running => ("Running now".into(), Mood::Busy),
            (Some(result), Some(at)) => {
                let mood = if self.failed {
                    Mood::Wrong
                } else {
                    Mood::Quiet
                };
                (format!("{result}, {}", clock.say(at)), mood)
            }
            _ => (self.help.clone(), Mood::Quiet),
        }
    }

    /// `Due tomorrow at 04:00`.
    pub fn due(&self, clock: &Clock) -> Option<String> {
        let next = self.next_at.as_ref()?;
        Some(format!("Due {}", clock.say_next(next)))
    }
}

/// A sentence for a reason that the server knows by a code.
pub fn reason(code: &str) -> &str {
    match code {
        "media_match_ambiguous" => "Several titles fit the name equally well",
        "media_match_not_found" => "No title fits the name",
        "media_identity_conflict" => "Its ids belong to different titles",
        "episode_address_not_found" => "The name has no episode number",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_what_runs_and_waits() {
        let work = |running, waiting| Work {
            kind: "scan".into(),
            title: "Reading folders".into(),
            running,
            waiting,
            later: 3,
            failed: 9,
            done: 0,
            now: Vec::new(),
        };
        let jobs = |work| Jobs {
            work,
            ..Jobs::default()
        };
        assert_eq!(jobs(vec![]).summary(), "Nothing to do");
        assert_eq!(jobs(vec![work(2, 0)]).summary(), "2 running");
        let some = jobs(vec![work(2, 40), work(1, 1)]);
        assert_eq!(some.summary(), "3 running, 41 waiting");
    }
}
