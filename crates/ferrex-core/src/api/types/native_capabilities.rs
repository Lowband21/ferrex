use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeServiceVersion {
    pub version: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryCapability {
    pub version: u32,
    pub import_version: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeCapabilities {
    pub schema_version: u32,
    pub server_id: Uuid,
    pub home: Option<NativeServiceVersion>,
    pub history: Option<HistoryCapability>,
    pub discovery_progress: Option<NativeServiceVersion>,
}
