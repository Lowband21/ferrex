//! Continue after publication without occupying a scan slot. A single
//! consumer shares the archive rate limit with explicit scans. The database's
//! ordinary front cache and publication journal survive a server restart.
use super::*;
use crate::error::Result as MediaResult;
use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
};

/// The service holds a claim only while its task is alive.
#[derive(Debug)]
pub struct BackgroundCovers {
    repo: PostgresCatalogRepository,
    archive: Arc<Archive>,
    cursors: HashMap<LibraryId, Cursor>,
    previous: Option<LibraryId>,
}

#[derive(Default, Debug)]
struct Cursor {
    generation: i64,
    after: i64,
    through: i64,
    last_seen: Option<Instant>,
}
impl Cursor {
    fn pending(&mut self, generation: i64, head: i64) -> bool {
        // Finish the current range before revisiting it for a new scan.
        // A stream of filesystem events must not starve the last albums.
        if self.through > head
            || self.after >= self.through && generation != self.generation
        {
            *self = Self {
                generation,
                after: 0,
                through: head,
                ..Self::default()
            };
        } else if self.after >= self.through {
            self.through = head;
        }
        self.last_seen = Some(Instant::now());
        self.after < self.through
    }
}

impl Drop for BackgroundCovers {
    fn drop(&mut self) {
        self.archive.background.store(false, Ordering::Release);
    }
}

impl BackgroundCovers {
    pub(in super::super) fn claim(
        repo: PostgresCatalogRepository,
        archive: Arc<Archive>,
    ) -> Option<Self> {
        if archive.background.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(Self {
            repo,
            archive,
            cursors: Default::default(),
            previous: None,
        })
    }

    /// Return the time until the next bounded turn. No database connection
    /// is held while waiting on a provider or between batches.
    pub async fn step(&mut self) -> MediaResult<Duration> {
        if let Some(until) = self.archive.pace.lock().await.unavailable
            && until > Instant::now()
        {
            return Ok(until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(60)));
        }
        let heads = self.repo.cover_heads().await?;
        let mut waiting = Vec::new();
        for &(library, generation, revision) in &heads {
            if self
                .cursors
                .entry(library)
                .or_default()
                .pending(generation, revision)
            {
                waiting.push((library, generation));
            }
        }
        // A scanning library temporarily disappears from cover_heads. If
        // every library is scanning, forgetting all cursors could starve
        // later albums on busy shares. Age out only long-absent libraries.
        if waiting.is_empty() {
            self.cursors.retain(|_, c| {
                c.last_seen
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(3600))
            });
            return Ok(Duration::from_secs(20));
        }
        let &(library, generation) = waiting
            .iter()
            .find(|(id, _)| self.previous.is_none_or(|last| id.0 > last.0))
            .unwrap_or(&waiting[0]);
        self.previous = Some(library);
        let cursor = self
            .cursors
            .get_mut(&library)
            .expect("selected active library");
        let (through, jobs) = self
            .repo
            .cover_batch(library, generation, cursor.after, cursor.through)
            .await?;
        let control = WalkControl::default();
        if self.archive.batch(&self.repo, &control, jobs).await {
            cursor.after = through;
            Ok(Duration::from_millis(125))
        } else {
            // Don't advance over an unfinished request. Completed entries
            // are already excluded by the cache or the published cover.
            Ok(Duration::from_secs(5))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cursor;

    #[test]
    fn matches_after_a_scan_are_included_and_new_scans_cannot_starve_old_albums()
     {
        let mut c = Cursor::default();
        assert!(c.pending(4, 600));
        assert_eq!((c.after, c.through), (0, 600));
        c.after = 512;
        assert!(c.pending(5, 700));
        assert_eq!((c.after, c.through), (512, 600));
        c.after = 600;
        assert!(c.pending(5, 700));
        assert_eq!((c.after, c.through), (0, 700));
        c.after = 700;
        assert!(!c.pending(5, 700));
        assert!(c.pending(5, 701));
        assert_eq!((c.after, c.through), (700, 701));
        assert!(c.pending(1, 3));
        assert_eq!((c.after, c.through), (0, 3));
    }
}
