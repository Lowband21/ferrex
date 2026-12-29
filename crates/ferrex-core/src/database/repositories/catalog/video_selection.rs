//! Resolve an exact cut for this account. Ordinary titles have a separate
//! file resolver. This path is only for local videos in a mixed library.
use super::*;

impl PostgresCatalogRepository {
    pub async fn selected_video(
        &self,
        corpus: &AuthorizedCorpus,
        selection: VideoSelection,
    ) -> Result<Manifest> {
        if selection.item.is_nil()
            || selection.file.is_nil()
            || self.features.is_some_and(|f| !f.anime)
        {
            return Err(missing());
        }
        let libraries =
            corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let choices=sqlx::query!(
            r#"SELECT i.library_id AS "library!", p.edition_id AS "edition!", p.rendition_id AS "rendition!"
                 FROM ferrex.catalog_items i
                 JOIN ferrex.catalog_manifest_parts p ON p.library_id=i.library_id AND p.item_id=i.id
                 JOIN ferrex.libraries l ON i.library_id=l.id AND l.enabled AND l.library_type='mixed_video'
                WHERE i.library_id=ANY($1::uuid[]) AND i.id=$2 AND i.kind=$3 AND i.family='mixed_video'
                  AND p.available AND NOT p.film_file AND p.position=0
                LIMIT $4"#,
            &libraries,selection.item,selection.kind().code(),MAX_RENDITIONS as i64+1
        ).fetch_all(&mut *tx).await?;
        if choices.len() > MAX_RENDITIONS {
            return Err(missing());
        }
        for row in choices {
            let library = LibraryId(row.library);
            Self::ensure_current(&mut tx, corpus, library, self.features)
                .await?;
            let target = ItemRef {
                library,
                item: ItemId(selection.item),
            };
            let resolved = Self::manifest_on(
                &mut tx,
                target,
                EditionId(row.edition),
                RenditionId(row.rendition),
            )
            .await;
            let manifest = match resolved {
                Ok((manifest, Delivery::CatalogResource)) => manifest,
                Ok(_) | Err(MediaError::NotFound(_)) => continue,
                Err(reason) => return Err(reason),
            };
            if VideoSelection::from_manifest(&manifest) == Some(selection) {
                tx.commit().await?;
                return Ok(manifest);
            }
        }
        Err(missing())
    }
}
