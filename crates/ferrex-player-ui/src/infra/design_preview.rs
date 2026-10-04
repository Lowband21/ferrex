//! Development-only session data shared with the production application shell.
//!
//! A session exists only after an explicit design-preview CLI request. It never
//! replaces persisted user settings. The app shell owns loading and routing.

use std::{path::PathBuf, sync::Arc};

use ferrex_design::{PublishedDesign, ResolvedDesignBundle, SourceProvenance};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub mod atmosphere;
pub mod collection_continuation;
pub mod curation;
pub mod pair;

static ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Bridge to production styles that cannot receive application state. The
/// ordinary player never enables this opt-in override.
pub fn set_active(active: bool) {
    ACTIVE.store(active, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_active() -> bool {
    ACTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Semantic identity of a fully validated directory publication. This tracks
/// contracts for provenance only; the runtime does not execute story graphs.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DesignPublicationIdentity {
    pub revision: String,
    pub source: SourceProvenance,
    pub source_bundle_sha256: String,
    pub manifest_sha256: String,
    pub stories_sha256: String,
}

impl DesignPublicationIdentity {
    pub fn from_published(design: &PublishedDesign) -> Result<Self, String> {
        fn hash(value: &impl Serialize) -> Result<String, String> {
            // Normalize object-key order and whitespace; array order remains
            // significant, including authored story state/transition order.
            fn canonical(value: &mut serde_json::Value) {
                match value {
                    serde_json::Value::Object(map) => {
                        map.sort_keys();
                        for child in map.values_mut() {
                            canonical(child);
                        }
                    }
                    serde_json::Value::Array(values) => {
                        for child in values {
                            canonical(child);
                        }
                    }
                    _ => {}
                }
            }
            let mut value = serde_json::to_value(value)
                .map_err(|error| error.to_string())?;
            canonical(&mut value);
            let bytes = serde_json::to_vec(&value)
                .map_err(|error| error.to_string())?;
            Ok(format!("{:x}", Sha256::digest(bytes)))
        }
        Ok(Self {
            revision: design.bundle.revision.clone(),
            source: design.source_bundle.source.clone(),
            source_bundle_sha256: hash(&design.source_bundle)?,
            manifest_sha256: hash(&design.manifest)?,
            stories_sha256: hash(&design.stories)?,
        })
    }
}

/// State of an opt-in native preview session.
#[derive(Debug, Clone)]
pub struct DesignPreviewState {
    pub path: PathBuf,
    pub capture_dir: PathBuf,
    pub scenario: String,
    pub generation: u64,
    pub bundle: Option<Arc<ResolvedDesignBundle>>,
    pub publication_identity: Option<DesignPublicationIdentity>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub capture_pending: bool,
    pub capture_sequence: u64,
    pub auto_capture: bool,
    pub auto_capture_due: Option<std::time::Instant>,
    pub applied_at_unix_ms: Option<i64>,
    pub curation: Option<curation::Session>,
    pub pair: Option<pair::Session>,
    pub continuation: Option<collection_continuation::Session>,
    pub atmosphere: Option<atmosphere::Session>,
}

/// Messages handled by the app shell, before normal domain routing.
#[derive(Debug, Clone)]
pub enum DesignPreviewMessage {
    Atmosphere(atmosphere::Action),
    Curation(curation::Action),
    Pair(pair::Action),
    CollectionContinuation(collection_continuation::Action),
    Poll,
    Reload,
    Reset,
    SelectScenario(String),
    Capture,
    Captured {
        generation: u64,
        metadata: String,
        screenshot: iced::window::Screenshot,
    },
    CaptureSaved {
        generation: u64,
        revision: Option<String>,
        result: Result<PathBuf, String>,
    },
    /// Tasks and subscriptions are fenced when a fixture is replaced.
    Routed {
        generation: u64,
        message: Box<crate::common::messages::DomainMessage>,
    },
}
