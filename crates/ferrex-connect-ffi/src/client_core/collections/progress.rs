//! Shared progress projection for collection drafts.
use ferrex_client_core::collections::progress::{
    self, BuilderProgress, BuilderStage,
};

#[uniffi::remote(Record)]
pub struct BuilderStage {
    pub title: String,
    pub status: String,
    pub details: Option<String>,
    pub reported: bool,
    pub active: bool,
    pub finished: bool,
}

#[uniffi::remote(Record)]
pub struct BuilderProgress {
    pub sequence: i32,
    pub state: String,
    pub total: String,
    pub stages: Vec<BuilderStage>,
    pub cancelling: bool,
}

#[uniffi::export]
pub fn decode_builder_progress(
    request_id: String,
    run_id: String,
    running: bool,
    body: Vec<u8>,
) -> Option<BuilderProgress> {
    progress::decode_builder_progress(&request_id, &run_id, running, &body)
}
