use serde::{Deserialize, Serialize};
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum QueryEntityKind {
    Person,
    ProductionCompany,
    Collection,
    Keyword,
    Network,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryEntityMatch {
    pub kind: QueryEntityKind,
    pub id: i64,
    pub name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryEntityLookup {
    pub entities: Vec<QueryEntityMatch>,
    /// Complete for the authorized local catalog; not a TMDB-wide absence claim.
    pub complete: bool,
    pub truncated: bool,
    pub missing_metadata: bool,
    pub source: String,
}
pub fn entity_lookup_tool_schema() -> serde_json::Value {
    serde_json::json!({"type":"object","properties":{"kind":{"type":"string","enum":["person","production_company","collection","keyword","network"]},"name":{"type":"string","minLength":2,"maxLength":120}},"required":["kind","name"],"additionalProperties":false})
}
