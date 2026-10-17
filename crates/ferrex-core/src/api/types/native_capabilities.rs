use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeServiceVersion {
    pub version: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeServiceCapabilities {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_sources: Option<super::home::HomeRowSourceSupport>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryCapability {
    pub version: u32,
    pub import_version: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork: Option<NativeServiceVersion>,
    pub schema_version: u32,
    pub server_id: Uuid,
    pub home: Option<HomeServiceCapabilities>,
    pub history: Option<HistoryCapability>,
    pub discovery_progress: Option<NativeServiceVersion>,
}
