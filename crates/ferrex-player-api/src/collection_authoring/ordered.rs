//! Read complete ordered Collections under one login and one observation.
use super::*;
use ferrex_core::api::types::collections::*;

impl CollectionAuthoringSession {
    pub async fn ordered(
        &self,
        id: CollectionId,
    ) -> Result<OrderedCollectionPage, AuthoringError> {
        self.ordered_if_needed(id, true)
            .await?
            .ok_or_else(|| HistoryError::read(HistoryFailure::Protocol))
    }

    pub async fn ordered_if_needed(
        &self,
        id: CollectionId,
        prefer: bool,
    ) -> Result<Option<OrderedCollectionPage>, AuthoringError> {
        let path = v1::collections::ORDERED
            .replace("{collection_id}", &id.to_string());
        let invalid = || HistoryError::read(HistoryFailure::Protocol);
        let mut page: OrderedCollectionPage = self
            .client
            .native_request(&self.lineage, Method::GET, &path, &[], None, false)
            .await?;
        if page.collection_id != id
            || page.total > ORDERED_COLLECTION_LIMIT
            || page.observation.is_empty()
            || page.entries.len() > ORDERED_PAGE
        {
            return Err(invalid());
        }
        if !prefer && !page.requires_ordered {
            return Ok(None);
        }
        while let Some(offset) = page.next {
            if offset == 0
                || offset != page.entries.len()
                || offset >= page.total
            {
                return Err(invalid());
            }
            let next: OrderedCollectionPage = self
                .client
                .native_request(
                    &self.lineage,
                    Method::GET,
                    &path,
                    &[("offset", offset.to_string())],
                    None,
                    false,
                )
                .await?;
            if next.collection_id != id
                || next.revision != page.revision
                || next.total != page.total
                || next.observation != page.observation
                || next.access != page.access
                || next.shared_source != page.shared_source
                || next.library_playlist != page.library_playlist
                || next.record_listens != page.record_listens
                || next.editable != page.editable
                || next.duplicate_policy != page.duplicate_policy
                || next.entries.is_empty()
                || next.entries.len() > ORDERED_PAGE
            {
                return Err(HistoryError::read(HistoryFailure::Conflict));
            }
            page.entries.extend(next.entries);
            page.next = next.next;
        }
        let mut keys = HashSet::new();
        if page.entries.len() != page.total
            || page.entries.iter().any(|v| {
                v.id.is_nil()
                    || !keys.insert(v.id)
                    || (v.available && v.target.is_none())
            })
        {
            return Err(invalid());
        }
        Ok(Some(page))
    }

    pub async fn edit_ordered(
        &self,
        id: CollectionId,
        request: &EditOrderedCollection,
    ) -> Result<OrderedCollectionReceipt, AuthoringError> {
        let path = v1::collections::ORDERED
            .replace("{collection_id}", &id.to_string());
        let bytes = serde_json::to_vec(request)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        let receipt: OrderedCollectionReceipt = self
            .client
            .native_request_bounded(
                &self.lineage,
                Method::POST,
                &path,
                &[],
                Some(&bytes),
                true,
                2 * 1024 * 1024,
            )
            .await?;
        let mut added = HashSet::new();
        if receipt.collection_id != id
            || receipt.operation_id != request.operation_id
            || receipt.revision < request.expected_revision
            || receipt.revision > request.expected_revision.saturating_add(1)
            || receipt
                .added
                .iter()
                .any(|key| key.is_nil() || !added.insert(key))
        {
            return Err(HistoryError::new(
                HistoryFailure::Protocol,
                Delivery::Uncertain,
            ));
        }
        Ok(receipt)
    }
}

impl CollectionAuthoringSession {
    pub async fn ordered_directory(
        &self,
    ) -> Result<Vec<OrderedCollectionSummary>, AuthoringError> {
        self.directory(false).await
    }

    pub async fn playlist_directory(
        &self,
    ) -> Result<Vec<OrderedCollectionSummary>, AuthoringError> {
        self.directory(true).await
    }

    async fn directory(
        &self,
        with_cards: bool,
    ) -> Result<Vec<OrderedCollectionSummary>, AuthoringError> {
        let mut results = Vec::new();
        let mut after: Option<Uuid> = None;
        loop {
            let mut query = after
                .map(|id| vec![("after", id.to_string())])
                .unwrap_or_default();
            if with_cards {
                query.push(("cards", "true".to_owned()));
            }
            let page: Vec<OrderedCollectionSummary> = self
                .client
                .native_request(
                    &self.lineage,
                    Method::GET,
                    v1::collections::ORDERED_DIRECTORY,
                    &query,
                    None,
                    false,
                )
                .await?;
            let count = page.len();
            for value in page {
                if after.is_some_and(|prev| prev >= value.collection_id.0)
                    || count > ORDERED_PAGE
                {
                    return Err(HistoryError::read(HistoryFailure::Protocol));
                }
                after = Some(value.collection_id.0);
                results.push(value);
            }
            if count < ORDERED_PAGE {
                return Ok(results);
            }
        }
    }

    pub async fn create_ordered(
        &self,
        request: &CreateManualCollectionOnceRequest,
    ) -> Result<CollectionId, AuthoringError> {
        let body = serde_json::to_vec(request)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        let result: CreateManualCollectionOnceResponse = self
            .client
            .native_request(
                &self.lineage,
                Method::POST,
                v1::collections::MANUAL_CREATE_ONCE,
                &[],
                Some(&body),
                true,
            )
            .await?;
        if result.request_id != request.request_id
            || result.collection.summary.owner.user_id != Some(self.account_id)
        {
            return Err(HistoryError::new(
                HistoryFailure::Protocol,
                Delivery::Uncertain,
            ));
        }
        Ok(result.collection.summary.identity.id)
    }
}

impl CollectionAuthoringSession {
    pub async fn listening(
        &self,
        id: CollectionId,
        request: &CollectionListeningAction,
    ) -> Result<ListeningPreview, AuthoringError> {
        let path = LISTENING_PATH.replace("{collection_id}", &id.to_string());
        let bytes = serde_json::to_vec(request)
            .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))?;
        let writes =
            matches!(request, CollectionListeningAction::Update { .. });
        let result: ListeningPreview = self
            .client
            .native_request_bounded(
                &self.lineage,
                Method::POST,
                &path,
                &[],
                Some(&bytes),
                writes,
                2 * 1024 * 1024,
            )
            .await?;
        let consistent = match request {
            CollectionListeningAction::Inspect => true,
            CollectionListeningAction::Page {
                revision,
                digest,
                library,
                offset,
            } => {
                result.revision == *revision
                    && &result.digest == digest
                    && result
                        .projections
                        .iter()
                        .any(|p| p.library == *library && p.offset == *offset)
            }
            CollectionListeningAction::Update {
                revision,
                record_listens,
                libraries,
                ..
            } => {
                Some(result.revision) == revision.checked_add(1)
                    && result.record_listens == *record_listens
                    && result.projections.iter().filter(|p| p.enabled).count()
                        == libraries.len()
                    && result
                        .projections
                        .iter()
                        .all(|p| p.enabled == libraries.contains(&p.library))
            }
        };
        if !result.valid(id) || !consistent {
            return Err(HistoryError::read(HistoryFailure::Protocol));
        }
        Ok(result)
    }
}
