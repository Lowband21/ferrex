//! A reusable dynamic collection. Evaluate in the requesting account's
//! snapshot and use the same item order for Home and for playback.
use super::*;
use crate::{
    api::types::home::{AlbumCollection, AlbumCollectionRequest, AlbumOrder},
    application::lab_selection::canonical_hash,
    database::repositories::catalog::CatalogFeatures,
    domain::content_access::AuthorizedCorpus,
};
use ferrex_model::{
    LibraryId,
    catalog::{ItemId, ItemRef},
};
use sqlx::PgConnection;

fn missing() -> MediaError {
    MediaError::NotFound("Collection".into())
}

fn engine(order: AlbumOrder) -> &'static str {
    match order {
        AlbumOrder::Added => "music_added_v1",
        AlbumOrder::Released => "music_released_v1",
    }
}

struct Source {
    library: LibraryId,
    definition: AlbumCollection,
    order: AlbumOrder,
}

async fn header(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    id: CollectionId,
) -> Result<Option<Source>> {
    let Some(row) = sqlx::query_file!(
        "src/database/repositories/collections/album_source/header.sql",
        id.0,
        corpus.account_id()
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let library = LibraryId(row.library);
    if !corpus.permits_library(library) {
        return Err(missing());
    }
    Ok(Some(Source {
        library,
        definition: AlbumCollection {
            collection_id: id,
            title: row.title,
            revision: row.revision as u64,
        },
        order: match row.definition_engine.as_str() {
            "music_added_v1" => AlbumOrder::Added,
            "music_released_v1" => AlbumOrder::Released,
            _ => return Err(missing()),
        },
    }))
}

pub(super) async fn targets_on(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    id: CollectionId,
    features: CatalogFeatures,
) -> Result<Option<Vec<ItemRef>>> {
    let Some(source) = header(tx, corpus, id).await? else {
        return Ok(None);
    };
    if !features.music {
        return Err(missing());
    }
    let rows = sqlx::query_file_scalar!(
        "src/database/repositories/collections/album_source/window.sql",
        source.library.0,
        source.order == AlbumOrder::Released,
    )
    .fetch_all(&mut *tx)
    .await?;
    Ok(Some(
        rows.into_iter()
            .map(|id| ItemRef {
                library: source.library,
                item: ItemId(id),
            })
            .collect(),
    ))
}

impl PostgresCollectionRepository {
    pub async fn album_collection(
        &self,
        corpus: &AuthorizedCorpus,
        request: AlbumCollectionRequest,
        features: CatalogFeatures,
    ) -> Result<AlbumCollection> {
        if !features.music || !corpus.permits_library(request.library) {
            return Err(missing());
        }
        authoring::bounded(async {
            match self.album_definition(corpus, request).await {
                // Two new starts can take the same repeatable-read snapshot.
                // Resolve the winner in a fresh transaction, scoped by owner.
                Err(MediaError::Database(sqlx::Error::Database(db)))
                    if db.constraint() == Some("collection_album_source") =>
                {
                    self.album_definition(corpus, request).await
                }
                result => result,
            }
        })
        .await
    }

    async fn album_definition(
        &self,
        corpus: &AuthorizedCorpus,
        request: AlbumCollectionRequest,
    ) -> Result<AlbumCollection> {
        let owner = corpus.account_id();
        let mut tx = self.authoring_tx().await?;
        let current = channel_source::corpus_on(&mut tx, owner).await?;
        if browse_query::authority(&current) != browse_query::authority(corpus)
            || !current.permits_library(request.library)
        {
            return Err(missing());
        }
        let mode = engine(request.order);
        let row = sqlx::query_file!(
            "src/database/repositories/collections/album_source/lookup.sql",
            request.library.0,
            owner,
            mode,
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(missing)?;
        let result = if let Some(id) = row.id {
            AlbumCollection {
                collection_id: CollectionId(id),
                title: row.title.ok_or_else(missing)?,
                revision: row.revision.ok_or_else(missing)? as u64,
            }
        } else {
            let definition: CreateCollectionRequest = serde_json::from_value(
                json!({
                    "title":request.order.title(), "kind":"dynamic_rule", "source":"manual",
                    "visibility":"private", "owner":{"owner_type":"user","user_id":owner},
                    "scope":"library", "media_scope":{"type":"library","library_id":request.library}
                }),
            )?;
            let id = CollectionId::new();
            Self::insert_collection_definition(&mut tx, id, &definition)
                .await?;
            let prepared = sqlx::query_file!(
                "src/database/repositories/collections/album_source/prepare.sql",
                id.0, mode,
            ).execute(&mut *tx).await?;
            if prepared.rows_affected() != 1 {
                return Err(missing());
            }
            AlbumCollection {
                collection_id: id,
                title: definition.title,
                revision: 1,
            }
        };
        tx.commit().await?;
        Ok(result)
    }

    pub(super) async fn album_home(
        &self,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
        limit: Option<u16>,
    ) -> Result<Option<CollectionSourceSnapshot>> {
        if limit.is_some_and(|n| !(1..=40).contains(&n)) {
            return Err(MediaError::InvalidMedia("home_invalid_limit".into()));
        }
        authoring::bounded(async {
            let mut tx = self.authoring_tx().await?;
            let current =
                channel_source::corpus_on(&mut tx, corpus.account_id()).await?;
            if browse_query::authority(&current)
                != browse_query::authority(corpus)
            {
                return Err(MediaError::Conflict(
                    "home_authority_changed".into(),
                ));
            }
            let Some(source) = header(&mut tx, &current, id).await? else {
                return Ok(None);
            };
            tx.commit().await?;
            Ok(Some(CollectionSourceSnapshot {
                requires_ordered_window: limit.is_some(),
                collection_id: id,
                title: source.definition.title,
                definition_revision: source.definition.revision,
                rule_hash: Some(canonical_hash(&(
                    source.library,
                    engine(source.order),
                ))?),
                window_limit: limit,
                evaluated_at: Utc::now(),
                // Ordered catalog windows are negotiated separately. Legacy
                // discovery cards cannot represent an album.
                membership_fingerprint: None,
                items: vec![],
            }))
        })
        .await
    }
}
