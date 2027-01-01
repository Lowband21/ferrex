//! Looks through the catalogues of origins, once a day and when somebody asks,
//! and notices when one that was away is back.
//!
//! This only changes what administrators see of a catalogue. A look that does
//! not get to its end withdraws nothing, unless a friend has ended the share.

use super::{GetError, Origins, TROUBLE, lock, take};
use crate::infra::app_state::AppState;
use chrono::{DateTime, TimeDelta, Utc};
use ferrex_core::{
    database::repositories::origins::{
        self, Kind, Origin,
        offers::{self, Withdrawn},
        refreshes::{self, Counts, Ended, Refresh},
    },
    error::MediaError,
};
use ferrex_sources::{
    SourceError,
    offer::{Section, SectionOf},
    xtream::EVERYTHING,
};
use futures_util::StreamExt;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

/// Between two looks whether something is to do.
const LOOK: Duration = Duration::from_secs(5 * 60);
/// The server itself comes first.
const START: Duration = Duration::from_secs(60);
/// Between two looks through a catalogue.
const FRESH: TimeDelta = TimeDelta::hours(24);
/// The same for a friend's server.
const OFTEN: TimeDelta = TimeDelta::hours(4);
/// The same after one that failed.
const AGAIN: TimeDelta = TimeDelta::hours(1);
/// Longest look. A hundred thousand titles take a few minutes at most.
const LONGEST: Duration = Duration::from_secs(60 * 60);
/// More titles of one kind than anybody has put together. An origin that lists
/// more means harm.
const MOST: usize = 500_000;
/// The same while the owner of a friend's server has not agreed yet.
const SOON: TimeDelta = TimeDelta::minutes(4);

/// A look that goes on.
#[derive(Debug, Clone)]
pub struct Running {
    pub began_at: DateTime<Utc>,
    counts: Arc<Mutex<Counts>>,
    expected: Arc<OnceLock<i64>>,
    stop: CancellationToken,
}

impl Running {
    /// What it has seen so far.
    pub fn counts(&self) -> Counts {
        *lock(&self.counts)
    }

    /// How many titles it will have seen in the end, if anybody has ever
    /// counted them.
    pub fn expected(&self) -> Option<i64> {
        self.expected.get().copied()
    }
}

/// Why a look did not get to its end.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Get(#[from] GetError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Store(#[from] MediaError),
}

impl Origins {
    /// The look through a catalogue that goes on.
    pub fn refreshing(&self, id: Uuid) -> Option<Running> {
        lock(&self.0.refreshing).get(&id).cloned()
    }

    /// Ends one. What it has seen stays.
    pub fn stop_refresh(&self, id: Uuid) -> bool {
        let running = self.refreshing(id);
        running.inspect(|one| one.stop.cancel()).is_some()
    }

    /// Looks through a catalogue in the background. `false` if somebody else
    /// does already.
    pub fn refresh(&self, id: Uuid, stop: &CancellationToken) -> bool {
        let running = Running {
            began_at: Utc::now(),
            counts: Arc::default(),
            expected: Arc::default(),
            stop: stop.child_token(),
        };
        let mut all = lock(&self.0.refreshing);
        if all.contains_key(&id) {
            return false;
        }
        all.insert(id, running.clone());
        drop(all);
        lock(&self.0.early).remove(&id);
        let origins = self.clone();
        tokio::spawn(async move {
            // Even a panic must not leave it running for ever.
            let _done = Done(origins.clone(), id);
            if let Err(error) = look_through(&origins, id, &running).await {
                warn!(origin = %id, %error, "a catalogue was not read");
            }
        });
        true
    }

    /// Looks through a catalogue if it is time for that. One that is back
    /// gets its turn right away, but only once: if what it lists still breaks
    /// off, the next time comes as after every look that failed.
    async fn look_in_time(
        &self,
        origin: &Origin,
        stop: &CancellationToken,
    ) -> Result<bool, MediaError> {
        let id = origin.id;
        let last = refreshes::newest(self.pool(), id, 1).await?.pop();
        let is_due = |last| next_look(origin, last) <= Utc::now();
        if last.as_ref().is_none_or(is_due) {
            self.refresh(id, stop);
            return Ok(true);
        }
        let is_back = last.is_some_and(|last| is_back(origin, &last));
        let looks = is_back && !lock(&self.0.early).contains(&id);
        if looks && self.refresh(id, stop) {
            lock(&self.0.early).insert(id);
        }
        Ok(looks)
    }

    /// Asks an origin that did not answer whether it is there again. That is a
    /// single request. Its catalogue gets a look only if the last one failed.
    async fn ask_again(&self, id: Uuid) -> Result<(), MediaError> {
        let asked = async {
            let connection = self.get(id).await?;
            Ok::<_, GetError>(connection.provider().account().await?)
        };
        match asked.await {
            Ok(account) => {
                self.note(id, Ok(&account)).await?;
                self.changed();
                Ok(())
            }
            Err(GetError::Source(error)) => self.note(id, Err(&error)).await,
            Err(GetError::Store(error)) => Err(error),
            Err(error) => {
                info!(origin = %id, %error, "a source cannot be asked");
                Ok(())
            }
        }
    }
}

struct Done(Origins, Uuid);

impl Drop for Done {
    fn drop(&mut self) {
        let mut refreshing = lock(&self.0.0.refreshing);
        refreshing.remove(&self.1);
        // Before anybody can see that it is over, so that this does not end
        // what they begin then.
        self.0.changed();
    }
}

async fn look_through(
    origins: &Origins,
    id: Uuid,
    running: &Running,
) -> Result<(), MediaError> {
    let pool = origins.pool();
    let counted = lock(&origins.0.counted).get(&id).copied();
    let last = refreshes::last_listed(pool, id).await?.map(i64::from);
    if let Some(expected) = last.or(counted).filter(|all| *all > 0) {
        let _ = running.expected.set(expected);
    }
    let refresh = refreshes::begin(pool, id).await?;
    let seen = tokio::select! {
        biased;
        () = running.stop.cancelled() => Ok(false),
        seen = timeout(LONGEST, look(origins, id, &running.counts)) => {
            let slow = |_| Err(SourceError::Unreachable.into());
            seen.unwrap_or_else(slow).map(|()| true)
        }
    };
    let unknown = SourceError::Unexpected;
    let result = match &seen {
        Ok(to_the_end) => Ok(*to_the_end),
        Err(Failure::Source(error) | Failure::Get(GetError::Source(error))) => {
            origins.note(id, Err(error)).await?;
            if *error == SourceError::Ended {
                let gone = say_farewell(pool, id).await?;
                lock(&running.counts).withdrawn += number(gone);
            }
            Err(error)
        }
        Err(Failure::Get(GetError::NoLogin)) => {
            origins.note(id, Err(&SourceError::SignIn)).await?;
            Err(&SourceError::SignIn)
        }
        Err(error) => {
            warn!(origin = %id, %error, "cannot look through a catalogue");
            Err(&unknown)
        }
    };
    let counts = running.counts();
    refreshes::end(pool, refresh, result, counts).await?;
    info!(origin = %id, ?counts, complete = matches!(result, Ok(true)),
        "looked through a catalogue");
    Ok(())
}

/// A friend who ends a share means it, so what came from there leaves the
/// library. A login that has run out can be paid for again.
async fn say_farewell(
    pool: &sqlx::PgPool,
    id: Uuid,
) -> Result<usize, MediaError> {
    let origin = origins::find(pool, id).await?;
    if origin.is_none_or(|origin| origin.kind != Kind::Peer) {
        return Ok(0);
    }
    let gone = offers::withdraw_all(pool, id).await?;
    Ok(usize::try_from(gone).unwrap_or(usize::MAX))
}

async fn look(
    origins: &Origins,
    id: Uuid,
    counts: &Mutex<Counts>,
) -> Result<(), Failure> {
    let pool = origins.pool();
    let connection = origins.get(id).await?;
    let provider = connection.provider();
    let account = provider.account().await?;
    origins.note(id, Ok(&account)).await?;
    let sections = provider.sections().await?;
    offers::keep_sections(pool, id, &sections).await?;
    let sure = refreshes::is_believable(pool, id).await?;
    for of in [SectionOf::Films, SectionOf::Series] {
        // Without a section of its kind there is nothing of it.
        if !sections.iter().any(|one| one.of == of) {
            continue;
        }
        let everything = Section {
            key: EVERYTHING.into(),
            of,
            name: String::new(),
        };
        let mut present = HashSet::new();
        let mut seen = 0;
        let mut list = provider.list(&everything);
        while let Some(batch) = list.next().await {
            let batch = batch?;
            let kept = offers::keep(pool, id, of.into(), &batch.offers).await?;
            let listed = batch.offers.len();
            seen += listed + batch.unreadable;
            if seen > MOST {
                return Err(SourceError::Unexpected.into());
            }
            let keys = batch.offers.into_iter().map(|offer| offer.key);
            present.extend(keys.filter(|key| key.len() <= offers::KEY));
            let mut counts = lock(counts);
            counts.listed += number(listed);
            counts.unreadable += number(batch.unreadable);
            counts.added += number(kept.added);
        }
        let gone = offers::withdraw(pool, id, of.into(), &present, sure);
        let gone = gone.await?;
        let mut counts = lock(counts);
        match gone {
            Withdrawn::Gone(gone) => counts.withdrawn += number(gone),
            Withdrawn::HeldBack(held) => counts.held_back += number(held),
        }
    }
    Ok(())
}

fn number(count: usize) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// Looks after all origins until the server stops.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let origins = state.origins().clone();
    let mut pause = START;
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = sleep(pause) => {}
            () = origins.0.changed.notified() => {}
        }
        pause = LOOK;
        if let Err(error) = look_after(&state, &stop).await {
            warn!(%error, "cannot look after the sources");
        }
    }
}

async fn look_after(
    state: &AppState,
    stop: &CancellationToken,
) -> Result<(), MediaError> {
    let origins = state.origins();
    let pool = origins.pool();
    for id in origins::left_behind(pool).await? {
        origins.stop_refresh(id);
        origins.forget(id);
        let titles = origins::clear(pool, id).await?;
        info!(origin = %id, titles, "took out what a source had");
    }
    for origin in origins::all(pool).await? {
        if !origin.enabled {
            continue;
        }
        let looks = origins.look_in_time(&origin, stop).await?;
        let asks = !looks && is_away(&origin) && !origins.rests(origin.id);
        // A slow origin keeps nobody else waiting.
        let (state, stop) = (state.clone(), stop.clone());
        tokio::spawn(async move {
            let id = origin.id;
            if asks && let Err(error) = state.origins().ask_again(id).await {
                warn!(origin = %id, %error, "cannot ask a source again");
            }
            if let Err(error) = take::round(&state, id, &stop).await {
                warn!(origin = %id, %error, "cannot take titles in");
            }
        });
    }
    Ok(())
}

/// Whether an origin did not answer the last time. That was perhaps only one
/// film that broke off, and until it answers, people read that it is away.
fn is_away(origin: &Origin) -> bool {
    let trouble = origin.trouble.as_ref();
    trouble.is_some_and(|(code, _)| code == SourceError::Unreachable.code())
}

/// Whether an origin has answered since it kept the `last` look from its end.
fn is_back(origin: &Origin, last: &Refresh) -> bool {
    let Some(Ended::Failed(why)) = &last.result else {
        return false;
    };
    origin.trouble.is_none() && TROUBLE.iter().any(|one| one.code() == why)
}

/// When somebody looks through an origin again after the `last` time, unless
/// an administrator asks for it earlier.
pub fn next_look(origin: &Origin, last: &Refresh) -> DateTime<Utc> {
    let pause = match (last.ended_at, &last.result) {
        // The server stopped in the middle, perhaps because of what it read.
        (None, _) => AGAIN,
        // Somebody who wanted to watch has heard since that it is over.
        (Some(at), _)
            if origin.trouble.as_ref().is_some_and(|(code, since)| {
                code == SourceError::Ended.code() && *since > at
            }) =>
        {
            return at;
        }
        // An owner who has just agreed should not have to wait for long.
        (_, Some(Ended::Failed(why))) if why == "source-waiting" => SOON,
        (_, Some(Ended::Failed(_))) => AGAIN,
        // What friends share changes more often, and costs little to read.
        _ if origin.kind == Kind::Peer => OFTEN,
        _ => FRESH,
    };
    last.began_at + pause
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_that_failed_is_asked_again_sooner() {
        let mut origin = Origin {
            id: Uuid::nil(),
            kind: Kind::Xtream,
            name: "North TV".into(),
            address: "http://tv.example.org/".into(),
            home: false,
            has_login: true,
            live: false,
            enabled: true,
            position: 0,
            allowed_streams: None,
            stream_limit: None,
            access_ends: None,
            trouble: None,
            answered_at: None,
            code: None,
            revision: 0,
        };
        let began_at = Utc::now();
        let mut last = Refresh {
            id: Uuid::nil(),
            began_at,
            ended_at: Some(began_at),
            result: Some(Ended::Completed),
            counts: Counts::default(),
        };
        assert_eq!(next_look(&origin, &last), began_at + FRESH);
        last.result = Some(Ended::Failed("source-offline".into()));
        assert_eq!(next_look(&origin, &last), began_at + AGAIN);
        last.result = Some(Ended::Failed("source-waiting".into()));
        assert_eq!(next_look(&origin, &last), began_at + SOON);
        last.result = Some(Ended::Completed);
        origin.kind = Kind::Peer;
        assert_eq!(next_look(&origin, &last), began_at + OFTEN);
        // Somebody has heard since then that it is over.
        let since = began_at + TimeDelta::minutes(1);
        origin.trouble = Some(("source-ended".into(), since));
        assert_eq!(next_look(&origin, &last), began_at);
    }
}
