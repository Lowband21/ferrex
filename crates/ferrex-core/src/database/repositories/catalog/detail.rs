use super::*;

impl PostgresCatalogRepository {
    /// Fetch one title's bounded detail on demand, including the available
    /// editions, so the client can choose one without loading an entire graph.
    pub async fn detail(
        &self,
        corpus: &AuthorizedCorpus,
        target: ItemRef,
    ) -> Result<Detail> {
        let library = target.library.0;
        let id = target.item.0;
        let mut tx = self.authorized(corpus, target.library).await?;
        let row=sqlx::query!(
            r#"SELECT e.title AS "title!",e.kind AS "kind!",e.revision AS "revision!",e.available AS "available!",
                      i.published_on AS "published_on?",b.album AS "album?"
                 FROM ferrex.catalog_entries e JOIN ferrex.libraries l ON l.id=e.library_id AND l.enabled
                 LEFT JOIN ferrex.catalog_items i ON i.library_id=e.library_id AND i.id=e.id
                 LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=e.library_id AND b.item_id=e.id
                WHERE e.library_id=$1 AND e.id=$2"#,
            library,id
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let orderings = sqlx::query_scalar!(
            r#"SELECT DISTINCT scheme AS "scheme!" FROM ferrex.catalog_orderings
                WHERE library_id=$1 AND parent_id=$2 ORDER BY 1 LIMIT 65"#,
            library,
            id
        )
        .fetch_all(&mut *tx)
        .await?;
        let choices=sqlx::query!(
            r#"SELECT p.edition_id AS "edition!",p.rendition_id AS "rendition!",
                      p.content AS "content!",e.label AS "label?",bool_and(p.available) AS "available!",
                      (count(*)=1 AND bool_and(p.start_ms IS NULL AND p.end_ms IS NULL
                           AND p.shared_ordinal IS NULL)) AS "whole_file!"
                 FROM ferrex.catalog_manifest_parts p LEFT JOIN ferrex.catalog_editions e
                      ON e.library_id=p.library_id AND e.id=p.edition_id AND e.item_id=p.item_id
                WHERE p.library_id=$1 AND p.item_id=$2
                GROUP BY p.edition_id,p.rendition_id,p.preference,p.content,e.label
                ORDER BY p.preference,p.edition_id,p.rendition_id LIMIT $3"#,library,id,MAX_RENDITIONS as i64+1
        ).fetch_all(&mut *tx).await?;
        if orderings.len() > 64 || choices.len() > MAX_RENDITIONS {
            return Err(invalid());
        }
        let mut renditions = Vec::with_capacity(choices.len());
        for choice in choices {
            let content =
                Content::from_code(&choice.content).ok_or_else(invalid)?;
            if !ItemKind::from_code(&row.kind)
                .is_some_and(|kind| kind.accepts(content))
            {
                continue;
            }
            renditions.push(Rendition {
                edition: EditionId(choice.edition),
                rendition: RenditionId(choice.rendition),
                label: choice.label,
                content,
                available: choice.available,
                whole_file: choice.whole_file,
            });
        }
        let images = sqlx::query!(
            "SELECT slot,width,height,revision FROM ferrex.catalog_artwork
              WHERE library_id=$1 AND item_id=$2 ORDER BY slot",
            library,
            id
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut artwork = Vec::with_capacity(images.len());
        for image in images {
            let slot = match image.slot.as_str() {
                "cover" => ArtSlot::Cover,
                "backdrop" => ArtSlot::Backdrop,
                "thumbnail" => ArtSlot::Thumbnail,
                _ => continue,
            };
            artwork.push(ArtworkInfo {
                slot,
                width: image.width as u32,
                height: image.height as u32,
                revision: image.revision,
            });
        }
        let credits=sqlx::query!(
            "SELECT role,credited_as FROM ferrex.catalog_credits WHERE library_id=$1 AND item_id=$2
             ORDER BY role,position LIMIT $3",library,id,MAX_CREDITS as i64+1
        ).fetch_all(&mut *tx).await?;
        let more_credits = credits.len() > MAX_CREDITS;
        let credits = credits
            .into_iter()
            .take(MAX_CREDITS)
            .map(|credit| Credit {
                role: credit.role,
                name: credit.credited_as,
            })
            .collect();
        let uploaded=sqlx::query!(
            "SELECT site,external_id,channel_id,playlist_id,playlist_position FROM ferrex.catalog_uploads
              WHERE library_id=$1 AND item_id=$2",library,id
        ).fetch_optional(&mut *tx).await?.map(|r|UploadInfo {site:r.site,external_id:r.external_id,channel_id:r.channel_id,
            playlist_id:r.playlist_id,playlist_position:r.playlist_position});
        tx.commit().await?;
        let summary = Summary {
            target,
            kind: row.kind,
            title: row.title,
            revision: row.revision,
            available: row.available,
            cover_revision: artwork
                .iter()
                .find(|a| a.slot == ArtSlot::Cover)
                .map(|a| a.revision),
        };
        Ok(Detail {
            summary,
            orderings,
            renditions,
            credits,
            more_credits,
            artwork,
            uploaded,
            published_on: row.published_on,
            album: row.album,
        })
    }
}
