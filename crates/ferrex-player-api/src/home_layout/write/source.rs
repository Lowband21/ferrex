//! Placement is always based on the complete, authenticated Home snapshot.
//! A mutable copy of the display model cannot erase hidden rows or channels.
use super::*;
use ferrex_core::{
    api::{routes::v1::home, types::collections::CollectionId},
    domain::home::collection_row_key,
};

#[derive(Debug, Clone)]
pub enum HomeSourceAction {
    Albums(AlbumCollectionRequest),
    Place {
        id: CollectionId,
        index: usize,
        mutation: Uuid,
    },
    Remove {
        id: CollectionId,
        mutation: Uuid,
    },
}

pub type HomeSourceFuture = Pin<
    Box<
        dyn Future<Output = HomeLayoutWriteResult<Option<AlbumCollection>>>
            + Send
            + 'static,
    >,
>;

fn arrange(
    original: &[HomePreference],
    id: CollectionId,
    index: usize,
) -> HomeLayoutWriteResult<Vec<HomePreference>> {
    let key = collection_row_key(id);
    let mut rows = original.to_vec();
    let pinned = rows.iter().any(|r| r.row_key == key && r.pinned);
    rows.retain(|r| r.row_key != key);
    let boundary = rows.partition_point(|r| r.pinned);
    if index > rows.len()
        || (pinned && index > boundary)
        || (!pinned && index < boundary)
    {
        return Err(local());
    }
    rows.insert(
        index,
        HomePreference {
            row_key: key,
            hidden: false,
            pinned,
            position: index as u32,
        },
    );
    for (i, row) in rows.iter_mut().enumerate() {
        row.position = i as u32;
    }
    if !valid_rows(&rows) {
        return Err(local());
    }
    Ok(rows)
}

impl ApiClient {
    pub fn change_home_source(
        &self,
        current: &HomeLayoutReadResponse,
        action: HomeSourceAction,
    ) -> HomeSourceFuture {
        let client = self.clone();
        let read = current.clone();
        let bound = self.home_write_binding(current);
        Box::pin(async move {
            bound?;
            client.home_write_binding(&read)?;
            let proof = &read.write_proof;
            if !proof.complete_v2
                || proof.layout_revision < 0
                || proof.layout_revision == i64::MAX
                || !valid_rows(&proof.preferences)
                || proof.catalog_revision.is_empty()
            {
                return Err(local());
            }
            if client.get_token().await.and_then(|t| t.user_id)
                != Some(read.authority.account_id)
            {
                return Err(authentication(PersonalDelivery::NotDispatched));
            }
            let (path, body, expected) = match action {
                HomeSourceAction::Albums(request) => {
                    (home::ALBUM_COLLECTION, serde_json::to_vec(&request), None)
                }
                HomeSourceAction::Place {
                    id,
                    index,
                    mutation,
                } => (
                    home::ATTACH,
                    serde_json::to_vec(&HomeAttachRequest {
                        schema_version: 2,
                        mutation_id: mutation,
                        expected_revision: proof.layout_revision,
                        expected_catalog_revision: proof
                            .catalog_revision
                            .clone(),
                        collection_id: id,
                        rows: arrange(&proof.preferences, id, index)?,
                    }),
                    Some((id, mutation, true)),
                ),
                HomeSourceAction::Remove { id, mutation } => {
                    if !proof.keys.contains(&collection_row_key(id)) {
                        return Err(local());
                    }
                    (
                        home::DETACH,
                        serde_json::to_vec(&HomeDetachRequest {
                            schema_version: 2,
                            mutation_id: mutation,
                            expected_revision: proof.layout_revision,
                            expected_catalog_revision: proof
                                .catalog_revision
                                .clone(),
                            collection_id: id,
                        }),
                        Some((id, mutation, false)),
                    )
                }
            };
            let body = body.map_err(|_| local())?;
            if body.len() > MAX_REQUEST_BYTES
                || expected.is_some_and(|(id, mutation, _)| {
                    id.0.is_nil() || mutation.is_nil()
                })
            {
                return Err(local());
            }
            let uncertain =
                || PersonalChannelError::protocol(PersonalDelivery::Uncertain);
            client.home_write_binding(&read)?;
            let value: serde_json::Value = tokio::time::timeout(
                Duration::from_secs(HOME_LAYOUT_DEADLINE_SECONDS),
                client.personal_request_bounded(
                    &proof.lineage,
                    reqwest::Method::POST,
                    path,
                    &[],
                    Some(&body),
                    true,
                    HOME_LAYOUT_MAX_RESPONSE_BYTES,
                ),
            )
            .await
            .map_err(|_| uncertain())??;
            client.home_write_binding(&read).map_err(|_| uncertain())?;
            if let Some((id, mutation, present)) = expected {
                let receipt: HomeSourceMutationResponse =
                    serde_json::from_value(value).map_err(|_| uncertain())?;
                let layout = receipt.layout;
                if receipt.schema_version != 1
                    || receipt.collection_id != id
                    || receipt.source_present != present
                    || layout.schema_version != 2
                    || layout.receipt.mutation_id != mutation
                    || layout.receipt.revision != proof.layout_revision + 1
                    || layout.layout_revision != layout.receipt.revision
                    || !valid_rows(&layout.rows)
                    || layout
                        .rows
                        .iter()
                        .any(|r| r.row_key == collection_row_key(id))
                        != present
                {
                    return Err(uncertain());
                }
                Ok(None)
            } else {
                let source: AlbumCollection =
                    serde_json::from_value(value).map_err(|_| uncertain())?;
                if source.collection_id.0.is_nil()
                    || source.title.trim().is_empty()
                    || source.revision == 0
                {
                    return Err(uncertain());
                }
                Ok(Some(source))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_preserves_hidden_pins_and_channels_and_reuses_an_existing_row()
    {
        let id = CollectionId::new();
        let mut rows = Vec::new();
        for (position, (key, pinned, hidden)) in [
            ("keep", true, false),
            (CHANNELS_ROW, false, false),
            ("hidden", false, true),
        ]
        .into_iter()
        .enumerate()
        {
            rows.push(HomePreference {
                row_key: key.into(),
                hidden,
                pinned,
                position: position as u32,
            });
        }
        assert!(arrange(&rows, id, 0).is_err());
        let rows = arrange(&rows, id, 1).unwrap();
        assert_eq!(rows[1].row_key, collection_row_key(id));
        assert_eq!(rows[2].row_key, CHANNELS_ROW);
        let rows = arrange(&rows, id, 3).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows[0].pinned && rows[2].hidden && !rows[3].hidden);
        assert_eq!(rows[1].row_key, CHANNELS_ROW);
        assert_eq!(rows[3].row_key, collection_row_key(id));
        assert!(arrange(&rows, id, 4).is_err());
    }
}
