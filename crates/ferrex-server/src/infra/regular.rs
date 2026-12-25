//! What the server does again and again, and how it went the last time.

use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::jobs::Regular as View;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::Notify;

/// The tasks there are, in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    /// The daily backup.
    Backup,
    /// Removes what nobody needs any more.
    Upkeep,
}

impl Task {
    const ALL: [Self; 2] = [Self::Backup, Self::Upkeep];

    /// Its name, which stays the same.
    pub fn name(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Upkeep => "upkeep",
        }
    }

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Backup => "Backup",
            Self::Upkeep => "Upkeep",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Backup => {
                "Copies the database and the server's own files, once a day."
            }
            Self::Upkeep => {
                "Removes finished work, old events and expired sign-ins, \
                 once a day after the backup."
            }
        }
    }

    /// The task with this name.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|task| task.name() == name)
    }
}

#[derive(Debug, Default, Clone)]
struct State {
    running: bool,
    last: Option<(DateTime<Utc>, Result<String, String>)>,
    next: Option<DateTime<Utc>>,
}

/// How all of them went.
#[derive(Debug, Clone, Default)]
pub struct Regular(Arc<[Slot; 2]>);

#[derive(Debug, Default)]
struct Slot {
    state: Mutex<State>,
    now: Notify,
}

impl Regular {
    fn slot(&self, task: Task) -> &Slot {
        &self.0[task as usize]
    }

    fn state(&self, task: Task) -> MutexGuard<'_, State> {
        let state = &self.slot(task).state;
        state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Somebody wants it done now. Whether it is not being done already.
    pub fn run(&self, task: Task) -> bool {
        let free = !self.state(task).running;
        if free {
            self.slot(task).now.notify_one();
        }
        free
    }

    /// Waits until somebody wants it done.
    pub async fn wanted(&self, task: Task) {
        self.slot(task).now.notified().await;
    }

    /// It begins.
    pub fn begin(&self, task: Task) {
        self.state(task).running = true;
    }

    /// It is over, with a few words about what came of it.
    pub fn end(&self, task: Task, result: Result<String, String>) {
        let mut state = self.state(task);
        state.running = false;
        state.last = Some((Utc::now(), result));
    }

    /// When it is due.
    pub fn due(&self, task: Task, next: Option<DateTime<Utc>>) {
        self.state(task).next = next;
    }

    /// All of them for the console.
    pub fn list(&self) -> Vec<View> {
        let said =
            |at: DateTime<Utc>| at.to_rfc3339_opts(SecondsFormat::Secs, true);
        let view = |task: Task| {
            let state = self.state(task).clone();
            let (last_at, result) = state.last.unzip();
            View {
                task: task.name().into(),
                title: task.title().into(),
                help: task.help().into(),
                running: state.running,
                last_at: last_at.map(said),
                failed: matches!(result, Some(Err(_))),
                result: result.map(|one| one.unwrap_or_else(|why| why)),
                next_at: state.next.map(said),
            }
        };
        Task::ALL.into_iter().map(view).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_task_that_runs_is_not_started_twice() {
        let regular = Regular::default();
        assert!(regular.run(Task::Upkeep));
        regular.wanted(Task::Upkeep).await;
        regular.begin(Task::Upkeep);
        assert!(!regular.run(Task::Upkeep));
        assert!(regular.run(Task::Backup), "the others are free");
        regular.end(Task::Upkeep, Err("The disk is full".into()));
        let [_, upkeep] = &regular.list()[..] else {
            panic!()
        };
        assert!(upkeep.failed && !upkeep.running);
        assert_eq!(upkeep.result.as_deref(), Some("The disk is full"));
        assert!(regular.run(Task::Upkeep));
        assert_eq!(Task::named("upkeep"), Some(Task::Upkeep));
    }
}
