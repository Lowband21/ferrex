//! Native access to the same catalog navigation and serialized save policy as desktop.
use ferrex_presentation::catalog::{
    CatalogAction, CatalogCheckpoint, CatalogNavigation, CatalogProgress,
    CatalogRoute, CatalogVisit,
};
use std::sync::Mutex;

/// Choose a supported experience from checked server facts.
#[uniffi::export]
pub fn catalog_action(
    kind: String,
    available: bool,
    audio: bool,
    video: bool,
) -> CatalogAction {
    ferrex_presentation::catalog::catalog_action(&kind, available, audio, video)
}

/// One navigation stack per verified grant.
#[derive(Debug, Default, uniffi::Object)]
pub struct CatalogNavigationHandle(Mutex<CatalogNavigation>);

#[uniffi::export]
impl CatalogNavigationHandle {
    /// Start in the directory.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }
    /// Current visit.
    pub fn visit(&self) -> CatalogVisit {
        self.0.lock().unwrap_or_else(|err| err.into_inner()).visit()
    }
    /// Start a new read of the visible surface.
    pub fn refresh(&self) -> CatalogVisit {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .refresh()
    }
    /// Walk one edge.
    pub fn push(&self, from: u64, route: CatalogRoute) -> Option<CatalogVisit> {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .push(from, route)
    }
    /// Invalidate the outgoing visit and restore its parent.
    pub fn back(&self, from: u64) -> Option<CatalogVisit> {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .back(from)
    }
    /// Lose authority.
    pub fn reset(&self) -> CatalogVisit {
        self.0.lock().unwrap_or_else(|err| err.into_inner()).reset()
    }
}

/// One writer per resource playback.
#[derive(Debug, uniffi::Object)]
pub struct CatalogProgressHandle(Mutex<CatalogProgress>);

#[uniffi::export]
impl CatalogProgressHandle {
    /// Initial plan values.
    #[uniffi::constructor]
    pub fn new(
        revision: i64,
        duration_ms: Option<u64>,
        resume_ms: Option<u64>,
    ) -> Self {
        Self(Mutex::new(CatalogProgress::new(
            revision,
            duration_ms,
            resume_ms,
        )))
    }
    /// Report a decoder sample.
    pub fn observe(&self, source_ms: u64) {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .observe(source_ms)
    }
    /// Admit a timestamped sample from the active decoder.
    pub fn rendered(&self, source_ms: u64, mono_us: u64) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rendered(source_ms, mono_us);
    }
    /// End the current listen interval before a seek.
    pub fn discontinuity(&self) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discontinuity();
    }
    /// Admit a decoder-confirmed completion for this exact playback.
    pub fn finish(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).finish();
    }
    /// Read a device-only checkpoint without advancing server revisions.
    pub fn local_sample(
        &self,
    ) -> Option<ferrex_presentation::catalog::CatalogLocalSample> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .local_sample()
    }
    /// Prepare one command, leaving subsequent samples queued.
    pub fn prepare(
        &self,
        operation_id: String,
        mono_us: u64,
        flush: bool,
    ) -> Option<CatalogCheckpoint> {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .prepare(operation_id, mono_us, flush)
    }
    /// Apply the server's receipt.
    pub fn acknowledge(&self, operation_id: String, revision: i64) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .acknowledge(&operation_id, revision)
    }
    /// Mark delivery uncertain.
    pub fn failed(&self, operation_id: String) {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .failed(&operation_id)
    }
    /// Retry the exact payload.
    pub fn retry(&self) -> Option<CatalogCheckpoint> {
        self.0.lock().unwrap_or_else(|err| err.into_inner()).retry()
    }
    /// More work remains before dropping the writer.
    pub fn unsettled(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .unsettled()
    }
}

use ferrex_presentation::dialogue::{
    DialogueChoice, DialogueSelection, DialogueTrack,
};

#[uniffi::export]
pub fn dialogue_choices(
    audio: Vec<String>,
    subtitles: Vec<String>,
    saved: Option<String>,
) -> Vec<DialogueChoice> {
    ferrex_presentation::dialogue::choices(&audio, &subtitles, saved.as_deref())
}

#[uniffi::export]
pub fn select_dialogue(
    code: String,
    audio: Vec<DialogueTrack>,
    subtitles: Vec<DialogueTrack>,
) -> Option<DialogueSelection> {
    ferrex_presentation::dialogue::select(&code, &audio, &subtitles)
}

#[uniffi::export]
pub fn catalog_primary_order(
    available: Vec<String>,
    preference: Option<String>,
) -> Option<String> {
    ferrex_presentation::dialogue::primary_order(
        &available,
        preference.as_deref(),
    )
    .map(str::to_owned)
}

/// Peak levels, ordered from low to high frequencies. The device retains
/// the decoder clock and supplies a single local window of PCM samples.
#[uniffi::export]
pub fn catalog_spectrum(samples: Vec<f32>, rate: u32) -> Vec<f32> {
    ferrex_presentation::spectrum::bands(&samples, rate)
}
