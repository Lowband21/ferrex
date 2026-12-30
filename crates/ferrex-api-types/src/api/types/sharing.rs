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

/// Who owns the channel's saved place and transport controls. Library
/// progress is governed separately by each title's source.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChannelProgress {
    #[default]
    Individual,
    Shared,
}

impl ChannelProgress {
    pub const fn from_shared(shared: bool) -> Self {
        if shared {
            Self::Shared
        } else {
            Self::Individual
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
    /// Music only. A playlist can advance without adding personal listens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_listens: Option<bool>,
    /// Only on a playlist owner's editor. Never grants library access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_assistant: Option<bool>,
    /// For private channels this is the suggested choice on publication.
    /// Collections and older servers omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_progress: Option<ChannelProgress>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_listens: Option<bool>,
    /// Only on a playlist owner's editor. Never grants library access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_assistant: Option<bool>,
    /// Omission preserves an existing publication's setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_progress: Option<ChannelProgress>,
    pub visibility: SharingVisibility,
    pub expected_revision: u64,
    #[serde(default)]
    pub shared_user_ids: Vec<Uuid>,
}
