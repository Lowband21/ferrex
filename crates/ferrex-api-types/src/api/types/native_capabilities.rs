use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Optional request header for the first personalized Home read. A value
/// of 1 on a v2 access request asks for the existing Home negotiation
/// answer alongside the lease. A missing answer requires normal negotiation.
pub const FIRST_HOME_V1: &str = "ferrex-first-home-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeServiceVersion {
    pub version: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtworkServiceCapabilities {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_metadata_version: Option<u32>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeServiceCapabilities {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_resume_version: Option<u32>,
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
    pub artwork: Option<ArtworkServiceCapabilities>,
    pub schema_version: u32,
    pub server_id: Uuid,
    pub home: Option<HomeServiceCapabilities>,
    pub history: Option<HistoryCapability>,
    pub discovery_progress: Option<NativeServiceVersion>,
}
