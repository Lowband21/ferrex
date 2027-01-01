//! Collection channels share the familiar channel cursor. Grant validation
//! is identical to working-order reads, including after a token refresh.
use super::*;
use ferrex_core::api::types::{
    ApiResponse,
    catalog::{MAX_PAGE_BYTES, Scope},
    channels::programme::*,
};
use std::collections::HashSet;

fn valid(grant: &FeatureGrant, entries: &[ProgrammeEntry]) -> bool {
    let mut seen = HashSet::new();
    (1..=PROGRAMME_CAPACITY).contains(&entries.len())
        && entries
            .iter()
            .filter(|e| e.source_media_id == ProgrammeMember::Once)
            .count()
            <= 1
        && entries.iter().all(|e| {
            let target = e.media_id.reference;
            !e.occurrence_id.is_nil()
                && seen.insert(e.occurrence_id)
                && match e.source_media_id {
                    ProgrammeMember::Once => e.locked,
                    ProgrammeMember::Saved(id) => !id.is_nil(),
                }
                && grant
                    .permitted_libraries
                    .contains(&target.library.0.to_string())
                && !target.item.0.is_nil()
                && !e.title.is_empty()
                && e.title.len() <= 2048
                && !e.title.chars().any(char::is_control)
                && e.media_id.version.is_none_or(|version| !version.is_nil())
        })
}

/// These labels and cover references can only describe the corresponding
/// authorized occurrence. A hidden item carries no media or artwork.
fn display_matches(
    entries: &[ProgrammeEntry],
    cards: &[ferrex_core::api::types::collections::OrderedCollectionEntry],
) -> bool {
    use ferrex_core::api::types::collections::CollectionTarget;
    cards.is_empty()
        || cards.len() == entries.len()
            && cards.iter().zip(entries).all(|(card, item)| {
                let address = item.media_id;
                card.id == item.occurrence_id
                    && card.title == item.title
                    && match card.target {
                        None => {
                            !card.available
                                && card.music.is_none()
                                && card.catalog_kind.is_none()
                        }
                        Some(CollectionTarget::Video { library, media_id }) => {
                            library == address.reference.library
                                && Some(media_id) == address.video_id()
                                && card.music.is_none()
                                && card.catalog_kind.is_none()
                        }
                        Some(CollectionTarget::Catalog { target }) => {
                            target == address.reference
                                && address.video_id().is_none()
                                && (card.music.is_none()
                                    || card.available
                                        && card.catalog_kind.as_deref()
                                            == Some("music.recording"))
                        }
                    }
            })
}

fn session_valid(
    grant: &FeatureGrant,
    channel: Uuid,
    s: &ProgrammeSession,
) -> bool {
    let rows = &s.lineup.entries;
    channel == s.channel_id
        && !s.id.is_nil()
        && !s.lineup.id.is_nil()
        && valid(grant, rows)
        && s.cursor <= rows.len()
        && s.ticket.as_ref().is_none_or(|t| {
            t.channel_id == channel
                && t.session_id == s.id
                && !t.directive_id.is_nil()
                && rows.get(s.cursor).is_some_and(|e| {
                    e.occurrence_id == t.occurrence_id
                        && e.media_id == t.media_id
                })
        })
}

impl CatalogConnection {
    pub async fn channel_programme(
        &self,
        grant: &FeatureGrant,
        action: ProgrammeAction,
    ) -> Result<ProgrammeReply, HistoryError> {
        let scope = Scope {
            account_id: self.account,
            server_id: grant.server_id.parse().map_err(|_| {
                HistoryError::local(HistoryFailure::IdentityChanged)
            })?,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
        };
        if self.grant().as_ref().ok() != Some(grant) {
            return Err(HistoryError::local(HistoryFailure::IdentityChanged));
        }
        let mutation = !matches!(
            action,
            ProgrammeAction::Directory
                | ProgrammeAction::Read { .. }
                | ProgrammeAction::Preview(_)
        );
        let request = ProgrammeRequest {
            version: PROGRAMME_VERSION,
            expected: scope,
            action,
        };
        let body = serde_json::to_vec(&request)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        let (status, _, bytes) = self
            .client
            .native_response_with_refresh(
                &self.lineage,
                Method::POST,
                PROGRAMME_PATH,
                &[],
                Some(&body),
                mutation,
                MAX_PAGE_BYTES,
                "application/json",
                &[],
                false,
            )
            .await?;
        if status != reqwest::StatusCode::OK {
            return Err(HistoryError::http(status.as_u16(), mutation, &bytes));
        }
        let invalid = || {
            HistoryError::new(
                HistoryFailure::Protocol,
                if mutation {
                    Delivery::Uncertain
                } else {
                    Delivery::ReadOnly
                },
            )
        };
        let envelope: ApiResponse<ProgrammeResponse> =
            serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let response = envelope.data.ok_or_else(invalid)?;
        if response.version != PROGRAMME_VERSION
            || response.scope != request.expected
            || self.grant().as_ref().ok() != Some(grant)
        {
            return Err(invalid());
        }
        let matches_request = match (&request.action, &response.result) {
            (ProgrammeAction::Directory, ProgrammeReply::Directory(list)) => {
                list.iter().all(|s| {
                    s.selection.valid()
                        && !s.version.channel.is_nil()
                        && s.version.revision > 0
                        && s.position <= s.count
                        && s.count as usize <= PROGRAMME_CAPACITY
                })
            }
            (
                ProgrammeAction::Preview(want),
                ProgrammeReply::Preview(preview),
            ) => {
                preview.selection == *want
                    && !preview.id.is_nil()
                    && preview.source.valid()
                    && preview.source.collection == Some(want.collection.0)
                    && valid(grant, &preview.entries)
                    && display_matches(&preview.entries, &preview.cards)
                    && preview.entries.len() <= usize::from(want.limit)
                    && preview.entries.iter().all(|e| {
                        matches!(e.source_media_id, ProgrammeMember::Saved(_))
                    })
            }
            (
                ProgrammeAction::Publish { replace, .. },
                ProgrammeReply::Saved(v),
            ) => {
                !v.channel.is_nil()
                    && replace.map_or(v.revision == 1, |old| {
                        old.channel == v.channel
                            && old.revision.checked_add(1) == Some(v.revision)
                    })
            }
            (
                ProgrammeAction::Read { channel },
                ProgrammeReply::Programme(p),
            ) => {
                p.summary.version.channel == *channel
                    && p.source.valid()
                    && p.summary.selection.valid()
                    && (p.summary.independent || p.source.record_history)
                    && p.source.collection
                        == Some(p.summary.selection.collection.0)
                    && session_valid(grant, *channel, &p.session)
                    && display_matches(&p.session.lineup.entries, &p.cards)
            }
            (ProgrammeAction::Archive { .. }, ProgrammeReply::Archived) => true,
            (
                ProgrammeAction::Insert(input),
                ProgrammeReply::Controlled(answer),
            ) => {
                input.mode_revision.checked_add(1) == Some(answer.mode.revision)
                    && answer.mode.device_id == Some(input.device)
                    && answer.mode.active_channel_id
                        == Some(input.ticket.channel_id)
                    && answer.mode.generation == input.ticket.server_generation
                    && answer.directive.is_none()
                    && answer.session.as_ref().is_some_and(|s| {
                        session_valid(grant, input.ticket.channel_id, s)
                            && s.ticket.as_ref() == Some(&input.ticket)
                            && input.session_revision.checked_add(1)
                                == Some(s.revision)
                            && s.lineup.entries.get(s.cursor + 1).is_some_and(
                                |e| {
                                    e.source_media_id == ProgrammeMember::Once
                                        && e.media_id == input.item
                                },
                            )
                    })
            }
            (
                ProgrammeAction::Control {
                    channel, request, ..
                },
                ProgrammeReply::Controlled(answer),
            ) => {
                request.expected_mode_revision.checked_add(1)
                    == Some(answer.mode.revision)
                    && answer
                        .session
                        .as_ref()
                        .is_none_or(|s| session_valid(grant, *channel, s))
                    && answer.directive.as_ref().is_none_or(|t| {
                        answer.mode.device_id == Some(request.device_id)
                            && answer.mode.active_channel_id == Some(*channel)
                            && answer
                                .session
                                .as_ref()
                                .and_then(|s| s.ticket.as_ref())
                                == Some(t)
                            && t.server_generation == answer.mode.generation
                    })
            }
            _ => false,
        };
        if !matches_request {
            return Err(invalid());
        }
        Ok(response.result)
    }
}
