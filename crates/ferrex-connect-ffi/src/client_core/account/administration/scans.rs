//! Per-library scan state and original command recovery.
use super::AdministrationHandle;
use ferrex_client_core::{
    ResponseError,
    account::administration::scans::{
        ScanAdmission, ScanClient, ScanControl, ScanKind, ScanObservation,
        ScanPhase, ScanRun,
    },
    feature::{FeatureRequest, FeatureRequestError},
};
use std::sync::Arc;
#[uniffi::remote(Enum)]
pub enum ScanPhase {
    Pending,
    Running,
    Paused,
    Completed,
    Failed,
    Canceled,
}

#[uniffi::remote(Enum)]
pub enum ScanKind {
    Manual,
    Maintenance,
    Resume,
}

#[uniffi::remote(Enum)]
pub enum ScanControl {
    Pause,
    Resume,
    Cancel,
}

#[uniffi::remote(Record)]
pub struct ScanRun {
    pub id: String,
    pub library: String,
    pub correlation: String,
    pub kind: ScanKind,
    pub phase: ScanPhase,
    pub sequence: u64,
    pub completed: u64,
    pub total: u64,
    pub retrying: u64,
    pub failed: u64,
    pub terminal_ms: Option<i64>,
}

#[uniffi::remote(Record)]
pub struct ScanAdmission {
    pub operation: String,
    pub scan: String,
    pub correlation: String,
    pub reused: bool,
}

#[uniffi::remote(Record)]
pub struct ScanObservation {
    pub admission: ScanAdmission,
    pub run: ScanRun,
}

/// One authorized library, with v1 status capabilities.
#[derive(Debug, uniffi::Object)]
pub struct ScanClientHandle(ScanClient);

#[uniffi::export]
impl AdministrationHandle {
    pub fn scan_capabilities(
        &self,
        library: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.scan_capabilities(&library)
    }
    pub fn scans(
        &self,
        library: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<ScanClientHandle>, ResponseError> {
        Ok(Arc::new(ScanClientHandle(self.0.scans(
            &library,
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }
}

#[uniffi::export]
impl ScanClientHandle {
    pub fn supports_replay(&self) -> bool {
        self.0.supports_replay()
    }

    pub fn active(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.active()
    }

    pub fn lookup(
        &self,
        scan: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.lookup(&scan)
    }

    pub fn command(
        &self,
        operation: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.command(&operation)
    }

    pub fn start(
        &self,
        operation: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.start(&operation)
    }

    pub fn control(
        &self,
        run: ScanRun,
        action: ScanControl,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.control(&run, action)
    }

    pub fn decode_active(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ScanRun>, ResponseError> {
        self.0.decode_active(status, retry_after.as_deref(), &body)
    }

    pub fn decode_lookup(
        &self,
        scan: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<ScanRun>, ResponseError> {
        self.0
            .decode_lookup(&scan, status, retry_after.as_deref(), &body)
    }

    pub fn decode_command(
        &self,
        operation: String,
        prior: Option<ScanAdmission>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<ScanObservation>, ResponseError> {
        self.0.decode_command(
            &operation,
            prior.as_ref(),
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn decode_start(
        &self,
        operation: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ScanAdmission, ResponseError> {
        self.0
            .decode_start(&operation, status, retry_after.as_deref(), &body)
    }

    pub fn controlled(
        &self,
        run: ScanRun,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<(), ResponseError> {
        self.0
            .controlled(&run, status, retry_after.as_deref(), &body)
    }
}
