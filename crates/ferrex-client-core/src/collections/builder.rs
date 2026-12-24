//! Confirmed picks become one private collection through the live-creation
//! protocol. A lost response is followed by a receipt lookup. Only an
//! explicit retry may resubmit the same command.
use super::write::{
    CollectionWrite, CollectionWriteResult, CollectionWriteState,
};
use crate::{
    ResponseError,
    feature::{
        FeatureMethod, FeatureRequest, FeatureRequestError as Error,
        hash_valid, id, json, present,
    },
    references::ContentId,
    response,
    search::discovery::{Discover, DiscoverPoll, DiscoverTicket},
};
use ferrex_api_types::{
    api::{
        routes::v1::collections as routes,
        types::live_collections::{
            CreateLiveCollectionFromProposalRequest as Creation,
            CreatedLiveCollectionReceipt,
        },
    },
    types::MediaID,
};
use std::collections::HashSet;

const KIND: &str = "create_from_proposal";
const MAX_BYTES: usize = 1024 * 1024;

/// One decision per card, in the reviewed order. No client-authored rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderPick {
    /// The exact movie or series displayed.
    pub item: ContentId,
    /// False excludes this title from the saved membership.
    pub included: bool,
}

impl Discover {
    /// Prepare from the same reviewed parent used for refinement. Recheck
    /// every card and the full displayed order before creating a write.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_collection(
        &self,
        ticket: &DiscoverTicket,
        operation_id: &str,
        title: &str,
        picks: &[BuilderPick],
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionWrite, ResponseError> {
        let malformed = ResponseError::Malformed;
        let op = self.reviewed_parent(ticket, status, retry_after, body)?;
        let evidence_revision = op
            .record
            .proposal
            .as_ref()
            .and_then(|proposal| proposal.evaluation.as_ref())
            .map(|evaluation| evaluation.revision.clone());
        let proposal_id = op.record.proposal_id;
        let DiscoverPoll::Ready { page } = self.result(ticket, op.record)?
        else {
            return Err(malformed);
        };
        if picks.len() != page.choices.len()
            || picks
                .iter()
                .zip(page.choices.iter())
                .any(|(pick, choice)| pick.item != choice.card.route.item)
        {
            return Err(malformed);
        }
        let mut reviewed_media_ids = Vec::new();
        let mut excluded_media_ids = Vec::new();
        for pick in picks {
            let list = if pick.included {
                &mut reviewed_media_ids
            } else {
                &mut excluded_media_ids
            };
            list.push(pick.item.wire().map_err(|_| ResponseError::Malformed)?);
        }
        let request = Creation {
            request_id: id(operation_id)
                .map_err(|_| ResponseError::Malformed)?,
            authority: op.authority,
            proposal_id,
            proposal_revision: op
                .proposal_revision
                .ok_or(ResponseError::Malformed)?,
            evidence_revision,
            reviewed_media_ids,
            rule: op.rule,
            title: title.trim().to_owned(),
            refresh_interval_minutes: 1440,
            automatic: false,
            pinned_media_ids: vec![],
            excluded_media_ids,
        };
        if request.request_id == op.request_id {
            return Err(malformed);
        }
        let command = CollectionWrite {
            kind: KIND.into(),
            operation: operation_id.into(),
            collection: None,
            body: json(&request).map_err(|_| ResponseError::Malformed)?,
        };
        command
            .builder_creation(
                &request.authority.owner_id.to_string(),
                &request.authority.server_id.to_string(),
            )
            .map_err(|_| ResponseError::Malformed)?;
        Ok(command)
    }
}

impl CollectionWrite {
    fn builder_creation(
        &self,
        account_id: &str,
        server_id: &str,
    ) -> Result<Creation, Error> {
        if self.kind != KIND
            || self.collection.is_some()
            || self.body.len() > MAX_BYTES
        {
            return Err(Error::Invalid);
        }
        let request: Creation =
            serde_json::from_slice(&self.body).map_err(|_| Error::Invalid)?;
        if request.authority.owner_id != id(account_id)?
            || request.authority.server_id != id(server_id)?
        {
            return Err(Error::Stale);
        }
        let mut ids = HashSet::new();
        if request.request_id != id(&self.operation)?
            || request.proposal_id.is_nil()
            || !hash_valid(&request.proposal_revision)
            || request.rule.version != 1
            || request.rule.use_watch_history
            || request.automatic
            || !(15..=43_200).contains(&request.refresh_interval_minutes)
            || !present(&request.title, 512)
            || request.reviewed_media_ids.is_empty()
            || request.reviewed_media_ids.len() > 4096
            || request.excluded_media_ids.len() > 256
            || !request.pinned_media_ids.is_empty()
            || request
                .reviewed_media_ids
                .iter()
                .chain(&request.excluded_media_ids)
                .any(|key| {
                    !matches!(key, MediaID::Movie(_) | MediaID::Series(_))
                        || key.as_uuid().is_nil()
                        || !ids.insert(key)
                })
        {
            return Err(Error::Invalid);
        }
        Ok(request)
    }

    /// Derive only the creation or its receipt route. This protocol has no
    /// general authoring outcome or terminal resolution route.
    pub fn builder_request(
        &self,
        account_id: &str,
        server_id: &str,
        receipt: bool,
    ) -> Result<FeatureRequest, Error> {
        self.builder_creation(account_id, server_id)?;
        if receipt {
            Ok(FeatureRequest::new(
                FeatureMethod::Get,
                routes::LIVE_CREATION_REQUEST
                    .replace("{request_id}", &self.operation),
                MAX_BYTES,
            ))
        } else {
            Ok(FeatureRequest {
                body: Some(self.body.clone()),
                ..FeatureRequest::new(
                    FeatureMethod::Post,
                    routes::LIVE_CREATE_FROM_PROPOSAL,
                    MAX_BYTES,
                )
            })
        }
    }

    /// Only a receipt matching all accepted policy and membership fields
    /// confirms a save. A deleted collection can still have a valid receipt.
    pub fn builder_receipt(
        &self,
        account_id: &str,
        server_id: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionWriteResult, ResponseError> {
        let request = self
            .builder_creation(account_id, server_id)
            .map_err(|_| ResponseError::Malformed)?;
        let receipt: CreatedLiveCollectionReceipt =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if receipt.request_id != request.request_id
            || receipt.authority != request.authority
            || receipt.proposal_id != request.proposal_id
            || receipt.proposal_revision != request.proposal_revision
            || receipt.collection_id.0.is_nil()
            || receipt.collection_revision < 0
            || receipt.version.policy < 0
            || receipt.version.membership < 0
            || receipt.version.overlay < 0
            || serde_json::json!(receipt.rule)
                != serde_json::json!(request.rule)
            || receipt.members != request.reviewed_media_ids
            || receipt.excluded != request.excluded_media_ids
            || receipt.pinned != request.pinned_media_ids
        {
            return Err(ResponseError::Malformed);
        }
        Ok(CollectionWriteResult {
            state: CollectionWriteState::Committed,
            collection_id: Some(receipt.collection_id.to_string()),
            result_revision: Some(receipt.collection_revision as u64),
            available: receipt.collection_available,
        })
    }
}
