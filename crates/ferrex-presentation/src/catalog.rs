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
                    && matches!(scheme.as_str(), "season" | "episode")
                    && self.history.len() <= 4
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
        | "personal.video" | "creator.upload" | "music.recording"
        | "audio.book" | "podcast.episode"
            if !available =>
        {
            Unavailable
        }
        "film.movie" | "tv.episode" if video => Viewing,
        "tv.series" | "tv.season" => Episodes,
        "personal.video" | "creator.upload" if video => Video,
        "music.recording" | "audio.book" | "podcast.episode" if audio => Audio,
        _ => Unsupported,
    }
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
    pending: Option<CatalogCheckpoint>,
    uncertain: bool,
    last_send_us: Option<u64>,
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
            pending: None,
            uncertain: false,
            last_send_us: None,
        }
    }

    /// Accept a real decoder sample, never a pending seek or unknown duration.
    /// The half-open interval excludes EOF. On normal completion use replay.
    pub fn observe(&mut self, source_ms: u64) {
        if source_ms < self.duration_ms.unwrap_or(i64::MAX as u64) {
            self.observed = Some(source_ms);
        }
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
            || Some(source_ms) == self.saved
            || !valid_id(&operation_id)
            || !(0..i64::MAX).contains(&self.revision)
            || (!flush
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
        self.pending.is_some()
            || self
                .observed
                .is_some_and(|sample| Some(sample) != self.saved)
    }
}
