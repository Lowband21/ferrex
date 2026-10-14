//! Non-executable Home projection. Foundation/Core own its row, authority/cache
//! scope and actual registered-device channel Start/Resume/transition port.
use ferrex_player_api::channels::{
    ChannelSummaryItemV1, ChannelSummaryKindV1, HomeChannelSummariesV1,
    HomeChannelSummaryV1,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeChannelIntent {
    Open {
        channel_id: Uuid,
        kind: ChannelSummaryKindV1,
    },
    /// The owner must read current mode/session/authority and choose the real
    /// operation. A summary never determines a playback command or permit.
    PlayOrResume {
        channel_id: Uuid,
        kind: ChannelSummaryKindV1,
    },
}
impl HomeChannelIntent {
    pub fn body(card: &HomeChannelSummaryV1) -> Self {
        Self::Open {
            channel_id: card.channel_id,
            kind: card.kind,
        }
    }
    pub fn play(card: &HomeChannelSummaryV1) -> Self {
        Self::PlayOrResume {
            channel_id: card.channel_id,
            kind: card.kind,
        }
    }
}
pub fn following_channel(response: &HomeChannelSummariesV1) -> Option<Uuid> {
    use ferrex_core::api::types::channels::ChannelFollowRole;
    if response.version != 1 {
        return None;
    }
    let mut roles = response.cards.iter().filter(|card| {
        card.kind == ChannelSummaryKindV1::Personal
            && card.follow_role == Some(ChannelFollowRole::NormalPersonal)
    });
    let first = roles.next()?.channel_id;
    roles.next().is_none().then_some(first)
}
pub fn item_subtitle(
    root: &crate::state::State,
    item: &ChannelSummaryItemV1,
) -> Option<String> {
    use ferrex_core::api::types::channels::CanonicalMediaKey;
    let numbers = match item.canonical_media_key {
        Some(CanonicalMediaKey::Episode {
            season_number,
            episode_number,
            ..
        }) => Some(format!("S{season_number:02} E{episode_number:02}")),
        _ => None,
    };
    super::visual::Context::new(root)
        .media_subtitle(item.media_id, numbers.as_deref())
}
