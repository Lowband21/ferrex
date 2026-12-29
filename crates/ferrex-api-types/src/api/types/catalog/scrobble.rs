//! Account controls for sending future Music listens. Tokens are operator
//! secrets. The checked account name must be shown before the first opt-in.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ListenRequest {
    Status,
    Enable { user: String },
    Disable,
    Flush,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenStatus {
    pub user: Option<String>,
    pub enabled: bool,
    pub linked: bool,
    pub sent: u64,
    pub waiting: u64,
    pub uncertain: u64,
    pub rejected: u64,
    pub incomplete: u64,
}
