//! Subtitles that apps load as a whole, beside the picture.

use ferrex_model::playback::{facts::MediaFacts, plan::SubtitleChoice};
use ferrex_transcode::subtitles::Document;
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::{
    collections::VecDeque,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::{sync::Semaphore, task::spawn_blocking};

/// Subtitles that were asked for lately. A track is spread over its film, so
/// that a disk may need many seconds to read it. That goes on when an app
/// stops waiting, for when it asks again.
#[derive(Debug)]
pub(super) struct Documents {
    recent: Mutex<VecDeque<Recent>>,
    turns: Arc<Semaphore>,
}

/// `None` when they could not be read.
type Reading = Shared<BoxFuture<'static, Option<Arc<Document>>>>;

struct Recent {
    film: PathBuf,
    choice: SubtitleChoice,
    since: Instant,
    reading: Reading,
}

impl fmt::Debug for Recent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Recent")
            .field("film", &self.film)
            .field("choice", &self.choice)
            .finish_non_exhaustive()
    }
}

/// How many are read at once.
const READERS: usize = 3;
const KEPT: usize = 16;
const KEPT_FOR: Duration = Duration::from_secs(600);

impl Documents {
    pub fn new() -> Self {
        Self {
            recent: Mutex::default(),
            turns: Arc::new(Semaphore::new(READERS)),
        }
    }

    pub fn read(
        &self,
        film: PathBuf,
        facts: MediaFacts,
        choice: SubtitleChoice,
    ) -> Reading {
        let recent = self.recent.lock();
        let mut recent = recent.unwrap_or_else(PoisonError::into_inner);
        // A small file is read anew: its owner may be correcting it.
        recent.retain(|one| {
            one.since.elapsed() < KEPT_FOR
                && !matches!(one.choice, SubtitleChoice::File(_))
                && !matches!(one.reading.peek(), Some(None))
        });
        let mut known = recent.iter();
        let known = known.find(|one| one.film == film && one.choice == choice);
        if let Some(known) = known {
            return known.reading.clone();
        }
        let reading =
            read(Arc::clone(&self.turns), film.clone(), facts, choice.clone());
        recent.truncate(KEPT - 1);
        recent.push_front(Recent {
            film,
            choice,
            since: Instant::now(),
            reading: reading.clone(),
        });
        reading
    }
}

fn read(
    turns: Arc<Semaphore>,
    film: PathBuf,
    facts: MediaFacts,
    choice: SubtitleChoice,
) -> Reading {
    let task = tokio::spawn(async move {
        let _turn = turns.acquire_owned().await.ok()?;
        let read = move || {
            let document = Document::read(&film, &facts, &choice);
            document.map_err(|error| {
                tracing::warn!(film = %film.display(), ?choice, %error,
                    "subtitles were not read");
            })
        };
        spawn_blocking(read).await.ok()?.ok().map(Arc::new)
    });
    async move { task.await.ok().flatten() }.boxed().shared()
}
