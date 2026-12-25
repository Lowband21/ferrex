//! Keeps every message until it has arrived.
//!
//! Nobody waits while one is sent. If it cannot be delivered, it is tried
//! again for a day, less and less often. Long before that, the console says
//! that somebody should look at it. What waits also survives a restart.

use super::{Message, Target, send};
use crate::infra::{
    address,
    config::store::Store,
    connections::{Connections, Seen, opens, reach::Failure},
    needs::Found,
};
use chrono::{DateTime, TimeDelta, Utc};
use ferrex_console::{
    clock::many,
    connections::{Part, Wish},
    health::Weight,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::{task::JoinSet, time::MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

/// How often to look for messages that are due.
const LOOK: Duration = Duration::from_secs(1);
/// How long to try.
const TRIED_FOR: TimeDelta = TimeDelta::hours(24);
/// What is still not possible after so long needs somebody.
const PATIENCE: TimeDelta = TimeDelta::minutes(15);
/// More than that nobody reads afterwards.
const MOST_WAITING: usize = 50;

/// A message on its way to one place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Letter {
    id: Uuid,
    /// The id of the place.
    to: String,
    message: Message,
}

/// How it goes with one place.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Delivery {
    /// When a message arrived there last.
    pub arrived_at: Option<DateTime<Utc>>,
    /// Why none arrives any more.
    pub trouble: Option<Trouble>,
}

/// Why messages do not arrive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trouble {
    since: DateTime<Utc>,
    /// What is wrong, without anything secret.
    pub why: String,
    /// Whether it may pass by itself.
    passes: bool,
    tries: u32,
    next_at: DateTime<Utc>,
}

impl Trouble {
    /// Whether somebody has to look at it.
    pub fn needs_somebody(&self, now: DateTime<Utc>) -> bool {
        !self.passes || now - self.since >= PATIENCE
    }
}

/// How long to wait after so many failures in a row.
fn pause(tries: u32) -> TimeDelta {
    TimeDelta::seconds(match tries {
        0 | 1 => 30,
        2 => 60,
        3 => 5 * 60,
        4 => 15 * 60,
        _ => 60 * 60,
    })
}

impl Seen {
    /// The next letter for each place where nothing is on its way.
    fn due(&self, now: DateTime<Utc>, busy: &BTreeSet<String>) -> Vec<Letter> {
        let mut places = busy.clone();
        let mut due = Vec::new();
        for letter in &self.letters {
            let delivery = self.deliveries.get(&letter.to);
            let trouble = delivery.and_then(|one| one.trouble.as_ref());
            // The later ones wait behind the first one.
            if places.insert(letter.to.clone())
                && trouble.is_none_or(|trouble| trouble.next_at <= now)
            {
                due.push(letter.clone());
            }
        }
        due
    }

    /// Notes how a letter fared. Says whether that is news.
    fn fared(
        &mut self,
        letter: &Letter,
        how: Result<(), Failure>,
        now: DateTime<Utc>,
    ) -> bool {
        let delivery = self.deliveries.entry(letter.to.clone()).or_default();
        let Err(failure) = how else {
            self.letters.retain(|one| one.id != letter.id);
            delivery.arrived_at = Some(now);
            return delivery.trouble.take().is_some();
        };
        let before = delivery.trouble.as_ref();
        let tries = before.map_or(0, |trouble| trouble.tries) + 1;
        let news = before.is_none_or(|trouble| trouble.why != failure.why);
        let wanted = failure.pause.and_then(|p| TimeDelta::from_std(p).ok());
        let wait = pause(tries).max(wanted.unwrap_or_default());
        delivery.trouble = Some(Trouble {
            since: before.map_or(now, |trouble| trouble.since),
            why: failure.why,
            passes: failure.passes,
            tries,
            next_at: now + wait,
        });
        self.letters.retain(|one| {
            one.to != letter.to || now - one.message.at < TRIED_FOR
        });
        news
    }

    /// Puts a letter to everybody's others.
    pub(super) fn post(&mut self, to: &str, message: &Message) {
        let letter = Letter {
            id: Uuid::now_v7(),
            to: to.to_owned(),
            message: message.clone(),
        };
        self.letters.push(letter);
        if self.waiting(to) > MOST_WAITING
            && let Some(oldest) = self.letters.iter().position(|l| l.to == to)
        {
            self.letters.remove(oldest);
        }
    }

    /// Takes back what was not delivered yet and is over. Says whether there
    /// was anything. The end of something that did arrive still has to.
    pub(super) fn take_back(&mut self, to: &str, about: &str) -> bool {
        let before = self.letters.len();
        self.letters.retain(|one| {
            let message = &one.message;
            one.to != to
                || message.about.as_deref() != Some(about)
                || message.what == Some(Wish::Well)
        });
        self.letters.len() < before
    }

    fn waiting(&self, to: &str) -> usize {
        self.letters.iter().filter(|letter| letter.to == to).count()
    }
}

impl Connections {
    /// Sends a message to these places. It returns at once.
    pub(super) fn post(&self, message: &Message, to: &BTreeSet<String>) {
        if to.is_empty() {
            return;
        }
        self.note(|seen| {
            for one in to {
                seen.post(one, message);
            }
            true
        });
        self.write_down();
    }

    /// How it goes with a place, and how many messages wait for it.
    pub fn delivery(&self, id: &str) -> (Delivery, usize) {
        self.seen(|seen| {
            let delivery = seen.deliveries.get(id).cloned();
            (delivery.unwrap_or_default(), seen.waiting(id))
        })
    }

    /// Somebody corrected something, so that it may work now.
    pub(super) fn try_again(&self, id: &str) {
        self.note(|seen| {
            let delivery = seen.deliveries.get_mut(id);
            delivery.is_some_and(|one| one.trouble.take().is_some())
        });
    }

    /// Nothing goes there any more.
    pub(super) fn forget_target(&self, id: &str) {
        self.note(|seen| {
            seen.letters.retain(|letter| letter.to != id);
            seen.deliveries.remove(id);
            true
        });
    }
}

/// Delivers messages until the server stops. They lead to the address that
/// the settings have when they are sent.
pub async fn deliver(
    all: Connections,
    settings: Arc<Store>,
    stop: CancellationToken,
) {
    let mut going: JoinSet<(Letter, Result<(), Failure>)> = JoinSet::new();
    let mut busy = BTreeSet::new();
    let mut looks = tokio::time::interval(LOOK);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = looks.tick() => {}
        }
        while let Some(done) = going.try_join_next() {
            let Ok((letter, how)) = done else { continue };
            busy.remove(&letter.to);
            arrived(&all, &letter, how);
        }
        let now = all.now();
        for letter in all.seen(|seen| seen.due(Utc::now(), &busy)) {
            let Some(target) = now.targets.get(&letter.to).cloned() else {
                // Somebody removed it from the file.
                all.forget_target(&letter.to);
                continue;
            };
            busy.insert(letter.to.clone());
            let address = address::web(&settings.settings());
            going.spawn(async move {
                let message = letter.message.clone();
                let how = send_alone(target, message, address).await;
                (letter, how)
            });
        }
    }
}

/// A part of the server that breaks down must not take the others along.
async fn send_alone(
    target: Target,
    message: Message,
    address: Option<String>,
) -> Result<(), Failure> {
    let sent = tokio::spawn(async move {
        send(&target, &message, address.as_deref()).await
    });
    let broke = |_| Err(Failure::passing("Ferrex broke down over it"));
    sent.await.unwrap_or_else(broke)
}

fn arrived(all: &Connections, letter: &Letter, how: Result<(), Failure>) {
    let now = all.now();
    let name = now.targets.get(&letter.to).map(|target| &*target.name);
    let name = name.unwrap_or("a place that is gone");
    let why = how.as_ref().err().map(|failure| failure.why.clone());
    let mut news = false;
    all.note(|seen| {
        news = seen.fared(letter, how, Utc::now());
        true
    });
    all.write_down();
    match why {
        Some(why) if news => {
            warn!(to = name, "a message did not arrive: {why}")
        }
        None if news => info!(to = name, "messages arrive again"),
        _ => {}
    }
}

/// Places that messages do not get to.
pub(crate) fn needs(all: &Connections) -> Vec<Found> {
    let (contents, now) = (all.now(), Utc::now());
    let places = contents.targets.iter().filter_map(|(id, target)| {
        let (delivery, waiting) = all.delivery(id);
        let trouble = delivery.trouble.filter(|t| t.needs_somebody(now))?;
        let waiting = match waiting {
            0 => "Try it in the console once it is corrected.".into(),
            some => format!(
                "Ferrex keeps {} for a day and goes on trying.",
                many(some as u64, "message", "messages")
            ),
        };
        Some(Found {
            key: format!("connection:{id}"),
            weight: Weight::Attention,
            title: format!("Messages to {} do not arrive", target.name),
            detail: format!("{}. {waiting}", trouble.why),
            remedy: opens(Part::Target, id),
            unnamed: None,
        })
    });
    places.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn message(title: &str, at: DateTime<Utc>) -> Message {
        let text = String::new();
        Message {
            at,
            ..Message::new(Wish::Titles, title.into(), text)
        }
    }

    #[test]
    fn a_message_is_tried_for_a_day_and_the_next_ones_wait_behind_it() {
        let start = Utc::now();
        let mut seen = Seen::default();
        seen.post("phone", &message("one", start));
        seen.post("phone", &message("two", start));
        seen.post("mail", &message("one", start));
        let busy = BTreeSet::new();
        let titles = |due: Vec<Letter>| {
            let titles = due.into_iter().map(|one| one.message.title);
            titles.collect::<Vec<_>>()
        };
        assert_eq!(titles(seen.due(start, &busy)), ["one", "one"]);
        assert_eq!(seen.due(start, &set(&["phone", "mail"])), []);

        let failed = || Err(Failure::passing("It does not answer"));
        let first = seen.due(start, &busy).remove(0);
        assert!(seen.fared(&first, failed(), start), "that is news");
        assert_eq!(seen.due(start, &busy).len(), 1, "the mail goes on");
        let mut now = start;
        let mut tries = 1;
        let mut told_at = None;
        while seen.waiting("phone") > 0 {
            now += TimeDelta::seconds(30);
            let trouble = seen.deliveries["phone"].trouble.clone().unwrap();
            if trouble.needs_somebody(now) {
                told_at.get_or_insert(now);
            }
            for letter in seen.due(now, &set(&["mail"])) {
                assert!(!seen.fared(&letter, failed(), now), "no news");
                tries += 1;
            }
        }
        assert_eq!(told_at, Some(start + PATIENCE));
        assert!((20..40).contains(&tries), "{tries} times in a day");
        assert!(now - start >= TRIED_FOR);

        seen.post("phone", &message("three", now));
        let later = now + TimeDelta::hours(1);
        let last = seen.due(later, &set(&["mail"])).remove(0);
        assert!(seen.fared(&last, Ok(()), later), "it works again");
        assert_eq!(seen.deliveries["phone"].arrived_at, Some(later));
        assert_eq!(seen.deliveries["phone"].trouble, None);
    }

    #[test]
    fn whoever_wants_to_be_left_alone_is() {
        let now = Utc::now();
        let mut seen = Seen::default();
        seen.post("phone", &message("one", now));
        let letter = seen.due(now, &BTreeSet::new()).remove(0);
        let pause = Some(Duration::from_secs(600));
        let busy = Failure {
            pause,
            ..Failure::passing("Too much")
        };
        seen.fared(&letter, Err(busy), now);
        let next = seen.deliveries["phone"].trouble.clone().unwrap().next_at;
        assert_eq!(next, now + TimeDelta::minutes(10));
    }

    #[test]
    fn the_end_of_what_arrived_is_not_taken_back() {
        let post = |seen: &mut Seen, what: Wish| {
            let message = Message::new(what, String::new(), String::new());
            let about = Some("folder:films".into());
            seen.post("phone", &Message { about, ..message });
        };
        let mut seen = Seen::default();
        post(&mut seen, Wish::Needs);
        assert!(seen.take_back("phone", "folder:films"));
        assert_eq!(seen.letters, [], "nobody hears of either");
        // It did arrive. While its end waits, it comes back and is over.
        post(&mut seen, Wish::Well);
        post(&mut seen, Wish::Needs);
        assert!(seen.take_back("phone", "folder:films"));
        let left: Vec<_> =
            seen.letters.iter().map(|l| l.message.what).collect();
        assert_eq!(left, [Some(Wish::Well)]);
    }

    #[test]
    fn nobody_gets_hundreds_of_old_messages() {
        let now = Utc::now();
        let mut seen = Seen::default();
        for number in 0..60 {
            seen.post("phone", &message(&number.to_string(), now));
        }
        assert_eq!(seen.waiting("phone"), MOST_WAITING);
        assert_eq!(seen.letters[0].message.title, "10");
    }
}
