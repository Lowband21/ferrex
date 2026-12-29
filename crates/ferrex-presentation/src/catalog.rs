//! Library-qualified routes and playback decisions for the catalog surfaces.
//! A grant is evidence for navigation only. Every resulting read and write
//! still goes through the account-bound catalog request handles.
use uuid::Uuid;

/// A single visit. A repeated visit to an equal route gets a new serial.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CatalogVisit {
    /// Request generation. Only publish reads for the current serial.
    pub serial: u64,
    /// Screen that owns the visit.
    pub route: CatalogRoute,
}

/// Private names, resource leases and bytes never belong in a route.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CatalogRoute {
    /// Family directory.
    #[default]
    Libraries,
    /// Select one or more server folders.
    Create,
    /// An authorized title window.
    Titles {
        /// Stable library ID.
        library: String,
    },
    /// One authorized series or season ordering.
    Children {
        /// Stable library ID.
        library: String,
        /// Stable parent ID.
        parent: String,
        /// Season or episode order supplied by the parent detail.
        scheme: String,
    },
    /// Owner controls.
    Sharing {
        /// Stable library ID.
        library: String,
    },
    /// Selected item.
    Detail {
        /// Stable library ID.
        library: String,
        /// Stable item ID.
        item: String,
    },
    /// Playback over the selected detail.
    Playing {
        /// Stable library ID.
        library: String,
        /// Stable item ID.
        item: String,
    },
}

fn valid_id(value: &str) -> bool {
    Uuid::parse_str(value)
        .is_ok_and(|id| !id.is_nil() && id.to_string() == value)
}

/// Keep this stack for one verified login interval. Replacing an access
/// scope discards the stack, even if its next account has identical grants.
#[derive(Debug, Default)]
pub struct CatalogNavigation {
    serial: u64,
    history: Vec<CatalogRoute>,
}

impl CatalogNavigation {
    /// Current surface with a freshness token for asynchronous work.
    pub fn visit(&self) -> CatalogVisit {
        CatalogVisit {
            serial: self.serial,
            route: self.history.last().cloned().unwrap_or_default(),
        }
    }

    /// Issue a replacement read. An older answer must never replace it.
    pub fn refresh(&mut self) -> CatalogVisit {
        self.serial = self.serial.saturating_add(1);
        self.visit()
    }

    /// Walk one edge, with the parent and playback identity checked here.
    pub fn push(
        &mut self,
        from: u64,
        route: CatalogRoute,
    ) -> Option<CatalogVisit> {
        use CatalogRoute::*;
        if self.serial != from {
            return None;
        }
        let allowed = match (&self.visit().route, &route) {
            (Libraries, Create) => true,
            (Libraries, Titles { library }) => valid_id(library),
            (Titles { library }, Sharing { library: target }) => {
                library == target
            }
            (
                Titles { library },
                Detail {
                    library: target,
                    item,
                },
            ) => library == target && valid_id(item),
            (
                Detail { library, item },
                Children {
                    library: target,
                    parent,
                    scheme,
                },
            ) => {
                library == target
                    && item == parent
                    && matches!(
                        scheme.as_str(),
                        "season"
                            | "episode"
                            | "absolute"
                            | "story"
                            | "broadcast"
                            | "chronological"
                            | "release"
                            | "disc"
                            | "extras"
                            | "album"
                            | "albums"
                            | "songs"
                            | "videos"
                            | "music_videos"
                    )
                    && self.history.len() <= 12
            }
            (
                Children {
                    library, parent, ..
                },
                Detail {
                    library: target,
                    item,
                },
            ) => library == target && parent != item && valid_id(item),
            (
                Detail { library, item },
                Detail {
                    library: target,
                    item: other,
                },
            ) => {
                library == target
                    && item != other
                    && valid_id(other)
                    && self.history.len() <= 12
            }
            (
                Detail { library, item },
                Playing {
                    library: target,
                    item: id,
                },
            ) => library == target && item == id,
            _ => false,
        };
        if !allowed {
            return None;
        }
        self.history.push(route);
        Some(self.refresh())
    }
    /// Return to the exact parent or let the host leave the directory.
    pub fn back(&mut self, from: u64) -> Option<CatalogVisit> {
        if from != self.serial {
            return None;
        }
        self.history.pop()?;
        Some(self.refresh())
    }

    /// Drop every private frame and invalidate outstanding work.
    pub fn reset(&mut self) -> CatalogVisit {
        self.history.clear();
        self.refresh()
    }
}

/// Action actually offered on this device. A video output is independent of
/// the presence of a soundtrack or an attached image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CatalogAction {
    /// No decoder or experience here.
    Unsupported,
    /// The resource is missing or offline.
    Unavailable,
    /// Follow the existing movie or episode viewing path.
    Viewing,
    /// Navigate to existing TV hierarchy and episode controls.
    Episodes,
    /// Render a single video with catalog progress.
    Video,
    /// Play a timed recording without a video surface.
    Audio,
}

/// Map a checked detail to one supported experience. Offer only actions the
/// host has enabled. A reader or visualizer needs separate device support.
pub fn catalog_action(
    kind: &str,
    available: bool,
    audio: bool,
    video: bool,
) -> CatalogAction {
    use CatalogAction::*;
    match kind {
        "film.movie" | "tv.episode" | "tv.series" | "tv.season"
        | "tv.franchise" | "personal.video" | "creator.upload"
        | "music.recording" | "audio.book" | "podcast.episode"
            if !available =>
        {
            Unavailable
        }
        "film.movie" | "tv.episode" if video => Viewing,
        "tv.series" | "tv.season" | "tv.franchise" => Episodes,
        "personal.video" | "creator.upload" if video => Video,
        "music.recording" | "audio.book" | "podcast.episode" if audio => Audio,
        _ => Unsupported,
    }
}

/// Last sample for a device-only checkpoint. Reading this never increments
/// the online revision or creates an in-flight network write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CatalogLocalSample {
    /// Resume position in the selected source.
    pub source_ms: u64,
    /// Monotonic listening time in this playback.
    pub played_ms: u64,
    /// Whether this decoder reached the end of the source.
    pub finished: bool,
}

/// A timed position write that can be retried with exactly the same identity.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CatalogCheckpoint {
    /// Host-generated command UUID.
    pub operation_id: String,
    /// Last confirmed revision, or zero for a first write.
    pub expected_revision: i64,
    /// An observed position in the source, in whole milliseconds.
    pub source_ms: u64,
    /// An admitted end of this playback attempt.
    pub finished: bool,
    /// Cumulative time actually observed advancing under this writer.
    pub played_ms: u64,
}

/// A serialized write journal for one opened part. The decoder may report
/// newer samples during a send. Never advance the revision without its
/// matching receipt and never retry an uncertain command as a new write.
#[derive(Debug)]
pub struct CatalogProgress {
    revision: i64,
    duration_ms: Option<u64>,
    saved: Option<u64>,
    observed: Option<u64>,
    finished: bool,
    pending: Option<CatalogCheckpoint>,
    uncertain: bool,
    last_send_us: Option<u64>,
    anchor: Option<(u64, u64)>,
    played_us: u64,
}

impl CatalogProgress {
    /// Load a checked plan. Callers keep the plan and its original authority
    /// until this writer drains, including when the player has already closed.
    pub fn new(
        revision: i64,
        duration_ms: Option<u64>,
        resume_ms: Option<u64>,
    ) -> Self {
        Self {
            revision,
            duration_ms,
            saved: resume_ms,
            observed: None,
            finished: false,
            pending: None,
            uncertain: false,
            last_send_us: None,
            anchor: None,
            played_us: 0,
        }
    }

    /// Accept a real decoder sample, never a pending seek or unknown duration.
    /// The half-open interval excludes EOF. On normal completion use replay.
    pub fn observe(&mut self, source_ms: u64) {
        self.discontinuity();
        if source_ms < self.duration_ms.unwrap_or(i64::MAX as u64) {
            self.observed = Some(source_ms);
            if source_ms != 0 {
                self.finished = false;
            }
        }
    }

    /// A seek or a change of decoder breaks the interval. Paused samples,
    /// retries and unplayed queue entries cannot advance listening time.
    pub fn discontinuity(&mut self) {
        self.anchor = None;
    }

    /// Consecutive admitted samples on the source clock and a monotonic
    /// device clock. Discard large discontinuities and cap the contribution
    /// of each interval to the elapsed wall time, even at faster speeds.
    pub fn rendered(&mut self, source_ms: u64, mono_us: u64) {
        let before = self.anchor;
        // Some outputs repeat a position on unrelated UI events between samples.
        if before.is_some_and(|(last, at)| {
            last == source_ms && mono_us.saturating_sub(at) < 250_000
        }) {
            return;
        }
        self.observe(source_ms);
        if self.observed != Some(source_ms) || self.finished {
            return;
        }
        self.anchor = Some((source_ms, mono_us));
        let Some((last, at)) = before else {
            return;
        };
        let elapsed = mono_us.saturating_sub(at);
        let moved = source_ms.saturating_sub(last).saturating_mul(1_000);
        if elapsed == 0
            || elapsed > 5_000_000
            || moved == 0
            || moved > elapsed.saturating_mul(2).saturating_add(75_000)
        {
            return;
        }
        self.played_us = self.played_us.saturating_add(moved.min(elapsed));
    }

    /// Retain the terminal event even for a short replay starting at zero.
    pub fn finish(&mut self) {
        self.discontinuity();
        self.observed = Some(0);
        self.finished = true;
    }

    /// Sample a local player. Only settling a saved copy queues a server write.
    pub fn local_sample(&self) -> Option<CatalogLocalSample> {
        Some(CatalogLocalSample {
            source_ms: self.observed?,
            played_ms: self.played_us / 1_000,
            finished: self.finished,
        })
    }

    /// Prepare a periodic write or flush on pause, explicit save or return.
    /// At most one command is outstanding. The newest sample follows its receipt.
    pub fn prepare(
        &mut self,
        operation_id: String,
        mono_us: u64,
        flush: bool,
    ) -> Option<CatalogCheckpoint> {
        let source_ms = self.observed?;
        if self.pending.is_some()
            || (!self.finished && Some(source_ms) == self.saved)
            || !valid_id(&operation_id)
            || !(0..i64::MAX).contains(&self.revision)
            || (!flush
                && !self.finished
                && self.last_send_us.map_or(source_ms < 3000, |at| {
                    mono_us.saturating_sub(at) < 5_000_000
                }))
        {
            return None;
        }
        let command = CatalogCheckpoint {
            operation_id,
            expected_revision: self.revision,
            source_ms,
            finished: self.finished,
            played_ms: self.played_us / 1_000,
        };
        self.last_send_us = Some(mono_us);
        self.pending = Some(command.clone());
        Some(command)
    }

    /// Only the server may advance the saved position revision.
    pub fn acknowledge(&mut self, operation_id: &str, revision: i64) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        if pending.operation_id != operation_id
            || pending.expected_revision.checked_add(1) != Some(revision)
        {
            return false;
        }
        if pending.finished {
            self.finished = false;
        }
        self.saved = Some(pending.source_ms);
        self.pending = None;
        self.uncertain = false;
        self.revision = revision;
        true
    }

    /// The response was lost. Keep the exact payload pending.
    pub fn failed(&mut self, operation_id: &str) {
        if self
            .pending
            .as_ref()
            .is_some_and(|item| item.operation_id == operation_id)
        {
            self.uncertain = true;
        }
    }

    /// Retry only by explicit action under the same verified grant.
    pub fn retry(&mut self) -> Option<CatalogCheckpoint> {
        if !self.uncertain {
            return None;
        }
        self.uncertain = false;
        self.pending.clone()
    }

    /// Preserve the writer until the final observation is acknowledged.
    pub fn unsettled(&self) -> bool {
        self.finished
            || self.pending.is_some()
            || self
                .observed
                .is_some_and(|sample| Some(sample) != self.saved)
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;

    #[test]
    fn confirmed_end_survives_a_pending_save_and_a_short_repeat() {
        let first = Uuid::from_u128(1).to_string();
        let last = Uuid::from_u128(2).to_string();
        let mut writer = CatalogProgress::new(0, Some(1000), Some(0));
        writer.observe(0);
        assert!(writer.prepare(first.clone(), 1, true).is_none());
        writer.observe(500);
        assert!(!writer.prepare(first.clone(), 2, true).unwrap().finished);
        writer.finish();
        assert!(writer.acknowledge(&first, 1));
        let command = writer.prepare(last.clone(), 3, false).unwrap();
        assert!(command.finished && command.source_ms == 0);
        writer.failed(&last);
        assert_eq!(writer.retry(), Some(command));
        assert!(writer.acknowledge(&last, 2) && !writer.unsettled());
        writer.finish();
        assert!(
            writer
                .prepare(Uuid::from_u128(3).to_string(), 4, true)
                .unwrap()
                .finished
        );
    }
}

#[cfg(test)]
mod listening_tests {
    use super::*;

    #[test]
    fn catalog_anime_routes_admit_each_published_order_on_its_own_parent() {
        let library = Uuid::from_u128(1).to_string();
        let parent = Uuid::from_u128(2).to_string();
        let mut nav = CatalogNavigation::default();
        let titles = nav
            .push(
                0,
                CatalogRoute::Titles {
                    library: library.clone(),
                },
            )
            .unwrap();
        nav.push(
            titles.serial,
            CatalogRoute::Detail {
                library: library.clone(),
                item: parent.clone(),
            },
        )
        .unwrap();
        for order in [
            "season",
            "episode",
            "absolute",
            "story",
            "broadcast",
            "chronological",
            "release",
            "disc",
            "extras",
        ] {
            let children = CatalogRoute::Children {
                library: library.clone(),
                parent: parent.clone(),
                scheme: order.into(),
            };
            let page = nav.push(nav.visit().serial, children).expect(order);
            assert!(nav.back(page.serial).is_some());
        }
        for (id, order) in
            [(parent.clone(), "unlisted"), (library.clone(), "story")]
        {
            let children = CatalogRoute::Children {
                library: library.clone(),
                parent: id,
                scheme: order.into(),
            };
            assert!(nav.push(nav.visit().serial, children).is_none());
        }
    }

    #[test]
    fn catalog_listens_only_accumulate_during_continuous_rendering() {
        let mut p = CatalogProgress::new(0, Some(300_000), None);
        p.rendered(0, 0);
        p.rendered(500, 500_000);
        p.rendered(500, 1_000_000);
        p.rendered(295_000, 1_500_000);
        p.discontinuity();
        p.rendered(295_500, 2_000_000);
        p.rendered(296_000, 2_500_000);
        p.rendered(297_000, 20_000_000);
        p.rendered(5_000, 21_000_000);
        let first = p
            .prepare(Uuid::from_u128(1).to_string(), 21_000_000, true)
            .unwrap();
        assert_eq!(first.played_ms, 1000);
        p.rendered(6_000, 22_000_000);
        p.failed(&first.operation_id);
        assert_eq!(p.retry().unwrap(), first);
        assert!(p.acknowledge(&first.operation_id, 1));
        p.finish();
        let last = p
            .prepare(Uuid::from_u128(2).to_string(), 22_000_000, true)
            .unwrap();
        assert_eq!(
            (last.source_ms, last.played_ms, last.finished),
            (0, 2000, true)
        );
    }
}
