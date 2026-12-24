//! Access to user-authored collections and channel programmes. The viewer
//! never receives the owner's account or the other recipients' identities.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SharingVisibility {
    #[default]
    Private,
    Shared,
    Public,
}

impl SharingVisibility {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Shared => "shared",
            Self::Public => "public",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharingUser {
    pub id: Uuid,
    pub display_name: String,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharingSettings {
    pub visibility: SharingVisibility,
    pub revision: u64,
    pub is_owner: bool,
    pub can_share_with_users: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_user_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetVisibilityRequest {
    pub visibility: SharingVisibility,
    pub expected_revision: u64,
    #[serde(default)]
    pub shared_user_ids: Vec<Uuid>,
}
