//! Immutable one-shot channel actions and their exact receipts. The caller
//! owns delivery. A failed archive must be reconciled by a fresh read.
use super::*;

/// A definition whose revision the user has seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelBase {
    /// Definition UUID.
    pub id: String,
    /// Current optimistic revision.
    pub revision: u64,
    /// Needed when selecting the negotiated acknowledgement.
    pub kind: ChannelKind,
}

/// A command accepted by this account's channel service. No proof here
/// grants permission to play or supplies an engine directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelChange {
    /// Changed definition.
    pub channel: String,
    /// Acknowledged definition revision.
    pub revision: u64,
    /// New archive state.
    pub archived: bool,
    /// This follow command found an existing ordinary source.
    pub already_following: bool,
}

#[derive(Debug, Clone)]
pub(super) enum Expected {
    Archive {
        base: ChannelBase,
        archived: bool,
    },
    Follow {
        series: CanonicalSeriesKey,
    },
    Save {
        base: Option<ChannelBase>,
        kind: ChannelKind,
        preview: Uuid,
    },
}

/// A prepared write. Keep the exact request and receipt checks together.
/// Reconstruct reads only on a fresh login. Never send an ambiguous
/// archive twice, since the server accepts no command ID for it.
#[derive(Debug, Clone)]
pub struct ChannelMutation {
    pub(super) client: ChannelClient,
    pub(super) request: FeatureRequest,
    pub(super) expected: Expected,
    pub(super) operation: Option<Uuid>,
}

impl ChannelClient {
    pub(super) fn base(&self, base: &ChannelBase) -> Result<Uuid, Error> {
        if base.kind == ChannelKind::Personal && !self.support().personal {
            return Err(Error::Unsupported);
        }
        id(&base.id)
    }

    /// Set an explicit new archive state against the last observed revision.
    pub fn archive(
        &self,
        base: ChannelBase,
        archived: bool,
    ) -> Result<ChannelMutation, Error> {
        let channel = self.base(&base)?;
        let request = FeatureRequest::new(
            FeatureMethod::Post,
            format!("{ROOT}/{channel}/archive"),
            MAX_BYTES,
        )
        .with_body(&ArchiveChannelRequest {
            expected_revision: base.revision,
            archived,
        })?;
        Ok(ChannelMutation {
            client: self.clone(),
            request: self.negotiate(request),
            operation: None,
            expected: Expected::Archive { base, archived },
        })
    }

    /// Follow a locally resolved series. The server can select another
    /// authorized alias with the same canonical TMDB identity.
    pub fn follow(
        &self,
        operation: &str,
        item: &ContentId,
        tmdb_series: u64,
    ) -> Result<ChannelMutation, Error> {
        if !self.support().follow {
            return Err(Error::Unsupported);
        }
        let series = CanonicalSeriesKey {
            provider: CanonicalProvider::Tmdb,
            series_id: tmdb_series,
        };
        let media_id = item.wire()?;
        if !series.is_valid() || !matches!(media_id, MediaID::Series(_)) {
            return Err(Error::Invalid);
        }
        let command_id = id(operation)?;
        let request =
            FeatureRequest::new(FeatureMethod::Post, routes::FOLLOW, MAX_BYTES)
                .with_body(&FollowChannelRequest {
                    command_id,
                    media_id,
                })?;
        Ok(ChannelMutation {
            client: self.clone(),
            request: self.negotiate(request),
            operation: Some(command_id),
            expected: Expected::Follow { series },
        })
    }
}

impl ChannelMutation {
    /// Server replay key if supported. Archive always returns None.
    pub fn operation(&self) -> Option<String> {
        self.operation.map(|id| id.to_string())
    }

    /// Refuse stale grants even for byte-identical commands.
    pub fn request(
        &self,
        grant: &FeatureGrant,
    ) -> Result<FeatureRequest, Error> {
        if &self.client.grant != grant {
            return Err(Error::Stale);
        }
        Ok(self.request.clone())
    }

    /// Only a matching receipt establishes success. Never convert an error
    /// to a commit or assume a missing definition is an archive.
    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelChange, Refusal> {
        match &self.expected {
            Expected::Archive { base, archived } => {
                let (channel, revision, actual) = if base.kind
                    == ChannelKind::Personal
                    || self.client.support().collections
                {
                    let receipt: CollectionChannelArchiveReceipt =
                        response::decode(status, retry_after, body, MAX_BYTES)?;
                    (
                        receipt.channel_id.to_string(),
                        receipt.revision,
                        receipt.archived,
                    )
                } else {
                    let legacy: ChannelDefinition =
                        response::decode(status, retry_after, body, MAX_BYTES)?;
                    let card = self
                        .client
                        .detail(ChannelDocument::Finite(legacy))?
                        .card;
                    (card.id, card.revision, card.archived)
                };
                if channel != base.id
                    || actual != *archived
                    || revision <= base.revision
                {
                    return Err(Refusal::Malformed);
                }
                Ok(ChannelChange {
                    channel,
                    revision,
                    archived: actual,
                    already_following: false,
                })
            }
            Expected::Follow { series } => {
                let reply: FollowChannelResponse =
                    response::decode(status, retry_after, body, MAX_BYTES)?;
                if reply.canonical_series_key != *series
                    || reply.channel.archived
                    || reply.channel.follow_role
                        != Some(ChannelFollowRole::NormalPersonal)
                    || !reply.channel.sources.iter().any(|s| {
                        s.source_id == reply.source_id
                            && matches!(
                                s.source,
                                PersonalChannelSource::Series { .. }
                            )
                            && s.progress_policy
                                == ChannelProgressPolicy::Ordinary
                    })
                {
                    return Err(Refusal::Malformed);
                }
                let card = self
                    .client
                    .detail(ChannelDocument::Personal(reply.channel))?
                    .card;
                Ok(ChannelChange {
                    channel: card.id,
                    revision: card.revision,
                    archived: false,
                    already_following: reply.already_member,
                })
            }
            Expected::Save {
                base,
                kind,
                preview,
            } => {
                let wire = if self.client.support().personal {
                    response::decode(status, retry_after, body, MAX_BYTES)?
                } else {
                    ChannelDocument::Finite(response::decode(
                        status,
                        retry_after,
                        body,
                        MAX_BYTES,
                    )?)
                };
                if let ChannelDocument::Finite(finite) = &wire
                    && finite.preview.preview_id != *preview
                {
                    return Err(Refusal::Malformed);
                }
                let card = self.client.detail(wire)?.card;
                if card.kind != *kind
                    || base.as_ref().is_some_and(|b| {
                        card.id != b.id || card.revision <= b.revision
                    })
                {
                    return Err(Refusal::Malformed);
                }
                Ok(ChannelChange {
                    channel: card.id,
                    revision: card.revision,
                    archived: card.archived,
                    already_following: false,
                })
            }
        }
    }
}
