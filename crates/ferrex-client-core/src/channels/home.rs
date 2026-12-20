//! Authorized visible Home summaries. No summary confers a ticket. The host
//! also compares the Home slot's session and revision before using progress.
use super::*;

/// One confirmed Home summary. An omitted channel must lose its display data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelHomeFact {
    /// Authorized channel.
    pub channel: String,
    /// Current channel name.
    pub title: String,
    /// Personal or finite lineup.
    pub kind: ChannelKind,
    /// Saved session, not the current login.
    pub session: String,
    /// Revision for comparison to a placement.
    pub revision: u64,
    /// Acknowledged server state.
    pub phase: ChannelPhase,
    /// Current title, subject to an additional media reference check.
    pub programme: Option<ContentId>,
    /// No fallback for unavailable items.
    pub programme_title: Option<String>,
}

impl ChannelClient {
    /// Read only visible cards, with duplicate placements coalesced by the host.
    pub fn home_summaries(
        &self,
        channels: &[String],
    ) -> Result<FeatureRequest, Error> {
        if !self.extras.summaries {
            return Err(Error::Unsupported);
        }
        if channels.is_empty() || channels.len() > HOME_CHANNEL_SUMMARIES_MAX {
            return Err(Error::Invalid);
        }
        let channel_ids = channels
            .iter()
            .map(|s| id(s))
            .collect::<Result<Vec<_>, _>>()?;
        if channel_ids.iter().collect::<HashSet<_>>().len() != channel_ids.len()
        {
            return Err(Error::Invalid);
        }
        self.negotiate(FeatureRequest::post_read(
            routes::HOME_SUMMARIES,
            MAX_BYTES,
        ))
        .with_body(&HomeChannelSummariesRequestV1 {
            version: HOME_CHANNEL_SUMMARIES_VERSION,
            channel_ids,
        })
    }

    /// All requested IDs must be accounted for exactly once, including
    /// unavailable cards. Suppress predicted titles outside the guide.
    pub fn decode_home_summaries(
        &self,
        channels: &[String],
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ChannelHomeFact>, Refusal> {
        self.home_summaries(channels)
            .map_err(|_| Refusal::Malformed)?;
        let response: HomeChannelSummariesV1 =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if response.version != HOME_CHANNEL_SUMMARIES_VERSION
            || !state::valid_mode(&response.mode)
            || response.cards.len() + response.unavailable_channel_ids.len()
                != channels.len()
        {
            return Err(Refusal::Malformed);
        }
        let mut remaining =
            channels.iter().map(String::as_str).collect::<HashSet<_>>();
        for id in response.unavailable_channel_ids {
            if !remaining.remove(id.to_string().as_str()) {
                return Err(Refusal::Malformed);
            }
        }
        let mut result = Vec::with_capacity(response.cards.len());
        for row in response.cards {
            let channel = row.channel_id.to_string();
            if !remaining.remove(channel.as_str())
                || !present(&row.title, 4096)
                || row.definition_revision == 0
                || row.session_id.is_nil()
                || row.source_count > 50
            {
                return Err(Refusal::Malformed);
            }
            let (kind, phase) = match (row.kind, row.server_state) {
                (
                    HomeChannelKindV1::Finite,
                    HomeChannelServerStateV1::Finite(status),
                ) if row.source_count == 1
                    && !row.future_empty
                    && row.follow_role.is_none() =>
                {
                    use ChannelSessionStatus::*;
                    (
                        ChannelKind::Finite,
                        match status {
                            Playing => ChannelPhase::Playing,
                            Paused => ChannelPhase::Paused,
                            NeedsAttention => ChannelPhase::NeedsAttention,
                            Exhausted => ChannelPhase::Exhausted,
                        },
                    )
                }
                (
                    HomeChannelKindV1::Personal,
                    HomeChannelServerStateV1::Personal(status),
                ) if row.future_empty == (row.source_count == 0) => {
                    use PersonalSessionStatus::*;
                    (
                        ChannelKind::Personal,
                        match status {
                            Playing => ChannelPhase::Playing,
                            Paused => ChannelPhase::Paused,
                            NeedsAttention => ChannelPhase::NeedsAttention,
                            Waiting => ChannelPhase::Waiting,
                        },
                    )
                }
                _ => return Err(Refusal::Malformed),
            };
            let (programme, programme_title) = if let Some(item) = row.current {
                if !playable(item.media_id)
                    || !present(&item.title, 4096)
                    || [item.occurrence_id, item.turn_id, item.source_id]
                        .into_iter()
                        .flatten()
                        .any(|id| id.is_nil())
                    || item.canonical_media_key.is_some_and(|key| {
                        !key.is_valid()
                            || !matches!(
                                (item.media_id, key),
                                (
                                    MediaID::Movie(_),
                                    CanonicalMediaKey::Movie { .. }
                                ) | (
                                    MediaID::Episode(_),
                                    CanonicalMediaKey::Episode { .. }
                                )
                            )
                    })
                {
                    return Err(Refusal::Malformed);
                }
                if matches!(phase, ChannelPhase::Playing | ChannelPhase::Paused)
                {
                    (Some(item.media_id.into()), Some(item.title))
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };
            result.push(ChannelHomeFact {
                channel,
                title: row.title,
                kind,
                phase,
                session: row.session_id.to_string(),
                revision: row.session_revision,
                programme,
                programme_title,
            });
        }
        Ok(result)
    }
}
