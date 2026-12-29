//! A single bounded read for local media alongside the legacy Home and
//! Search feeds. A response carries item references, never playback leases.
use super::*;

pub const DISCOVERY_LIMIT: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogDiscoveryRequest {
    pub expected: Scope,
    pub libraries: Vec<LibraryId>,
    pub query: Option<String>,
}

impl CatalogDiscoveryRequest {
    pub fn valid(&self) -> bool {
        let mut distinct = std::collections::HashSet::new();
        (1..=512).contains(&self.libraries.len())
            && self
                .libraries
                .iter()
                .all(|id| !id.0.is_nil() && distinct.insert(id))
            && self.query.as_ref().is_none_or(|s| {
                !s.trim().is_empty()
                    && s.len() <= 256
                    && !s.chars().any(char::is_control)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDiscoveryEntry {
    pub section: String,
    pub entry: Summary,
}
