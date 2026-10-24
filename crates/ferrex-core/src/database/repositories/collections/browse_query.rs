//! Saved Browse queries consume the same connection-owned evaluator as Browse.
use super::*;
use crate::{
    api::types::collection_authoring::*,
    application::lab_selection::{canonical_hash, canonical_hash_media_ids},
    database::repositories::query_expression::connection::evaluate_on,
    query::{expression::library_expression, types::*},
};
use ferrex_model::LibraryId;
use sqlx::PgConnection;
pub(super) fn authority(
    corpus: &crate::domain::content_access::AuthorizedCorpus,
) -> CollectionAuthoringAuthority {
    CollectionAuthoringAuthority {
        server_id: corpus.server_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
    }
}
pub(super) fn media_query(query: &CollectionBrowseQuery) -> MediaQuery {
    MediaQuery {
        expression: query.expression.clone(),
        filters: query.filters.clone(),
        sort: query.sort.clone(),
        search: query.search.clone(),
        pagination: Pagination {
            offset: 0,
            limit: BROWSE_MEMBER_LIMIT,
        },
        user_context: None,
    }
}
pub(super) fn check_scope(
    query: &CollectionBrowseQuery,
    corpus: &crate::domain::content_access::AuthorizedCorpus,
) -> Result<()> {
    if query.filters.library_ids.is_empty()
        || query
            .filters
            .library_ids
            .iter()
            .any(|id| !corpus.permits_library(LibraryId(*id)))
    {
        return Err(MediaError::NotFound(
            "collection_query_scope_unavailable".into(),
        ));
    }
    if query.expression.is_none() {
        return crate::database::repositories::indices::catalog::validate(
            query,
        );
    }
    library_expression(&media_query(query))
        .map_err(|e| MediaError::InvalidMedia(e.to_string()))?;
    Ok(())
}
pub(super) async fn normalize_on(
    connection: &mut PgConnection,
    corpus: &crate::domain::content_access::AuthorizedCorpus,
    input: BrowseCollectionInput,
) -> Result<CollectionBrowseQuery> {
    let mut query = match input {
        BrowseCollectionInput::Expression { query } => query,
        BrowseCollectionInput::LibraryControls {
            library_id,
            filters,
        } => {
            if !corpus.permits_library(library_id) {
                return Err(MediaError::NotFound("Library".into()));
            }
            let kind = sqlx::query_scalar!("SELECT library_type::text AS \"kind!\" FROM libraries WHERE id=$1", library_id.0).fetch_optional(&mut *connection).await?.ok_or_else(|| MediaError::NotFound("Library".into()))?;
            let kind = match kind.as_str() {
                "movies" => MediaTypeFilter::Movie,
                "tvshows" => MediaTypeFilter::Series,
                _ => {
                    return Err(MediaError::InvalidMedia(
                        "unsupported library kind".into(),
                    ));
                }
            };
            if filters
                .media_type
                .is_some_and(|requested| requested != kind)
            {
                return Err(MediaError::InvalidMedia(
                    "Requested media type does not match this library".into(),
                ));
            }
            let mut filters = filters;
            filters.media_type = Some(kind);
            // Library controls are the scalar Browse contract. Turning them
            // into an AST forces rich metadata extraction for every candidate
            // and loses the indexed Browse normalization/order contract.
            crate::database::repositories::indices::catalog::normalize(
                &filters,
                corpus,
                Some(library_id),
            )?
        }
    };
    query.filters.library_ids.sort();
    query.filters.library_ids.dedup();
    check_scope(&query, corpus)?;
    Ok(query)
}
pub(super) async fn observe_on(
    connection: &mut PgConnection,
    corpus: &crate::domain::content_access::AuthorizedCorpus,
    query: &CollectionBrowseQuery,
) -> Result<(BrowseCollectionObservation, Vec<MediaID>)> {
    check_scope(query, corpus)?;
    let ids = if query.expression.is_none() {
        // Keep indexed Save/preview ordered against source invalidation through
        // the caller's atomic transaction, without doing rich extraction.
        sqlx::query!("SELECT sequence FROM catalog_index_state FOR SHARE")
            .fetch_one(&mut *connection)
            .await?;
        let _ = crate::database::repositories::indices::catalog::prepare_on(
            connection,
            corpus,
            &query.filters.library_ids,
        )
        .await?;
        crate::database::repositories::indices::catalog::entries_on(
            connection, corpus, query,
        )
        .await?
        .into_iter()
        .map(|v| v.media_id)
        .collect::<Vec<_>>()
    } else {
        evaluate_on(connection, &media_query(query), corpus)
            .await?
            .into_iter()
            .map(|v| v.id)
            .collect::<Vec<_>>()
    };
    let observation = BrowseCollectionObservation {
        query_hash: canonical_hash(query)?,
        authority: authority(corpus),
        ordered_membership_hash: canonical_hash_media_ids(&ids)?,
        member_count: ids.len(),
    };
    Ok((observation, ids))
}
pub(super) async fn stored_on(
    connection: &mut PgConnection,
    id: CollectionId,
) -> Result<Option<CollectionBrowseQuery>> {
    let row = sqlx::query!("SELECT evaluator_version,query_json FROM collection_browse_queries WHERE collection_id=$1", id.0).fetch_optional(connection).await?;
    row.map(|r| {
        if r.evaluator_version != 1 {
            return Err(MediaError::Conflict(
                "collection_authoring_upgrade_required".into(),
            ));
        }
        Ok(serde_json::from_value(r.query_json)?)
    })
    .transpose()
}
pub(super) async fn members_on(
    connection: &mut PgConnection,
    corpus: &crate::domain::content_access::AuthorizedCorpus,
    query: &CollectionBrowseQuery,
) -> Result<Vec<CollectionMember>> {
    let (_, ids) = observe_on(connection, corpus, query).await?;
    let keys = ids.iter().map(|id| *id.as_uuid()).collect::<Vec<_>>();
    let metadata = super::channel_source::media_on(connection, corpus, &keys)
        .await?
        .into_iter()
        .map(|m| (m.media_id, m))
        .collect::<HashMap<_, _>>();
    ids.into_iter()
        .enumerate()
        .map(|(position, id)| {
            let item = metadata.get(&id).ok_or_else(|| {
                MediaError::Conflict("collection_query_source_changed".into())
            })?;
            Ok(CollectionMember::new(
                id,
                item.title.clone(),
                position as u32,
            ))
        })
        .collect()
}
