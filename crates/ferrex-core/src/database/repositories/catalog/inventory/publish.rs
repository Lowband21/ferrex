//! Commit metadata, image selection and invalidation as one publication.
//! A cover edit never updates the edition or asset revision.
use super::*;
use crate::domain::scan::catalog::{Artwork, LocalFields, LocalItem};
use sha2::{Digest, Sha256};

impl PostgresCatalogRepository {
    pub(super) async fn publish_local(
        tx: &mut PgConnection,
        library: LibraryId,
        asset: AssetId,
        content: Content,
        local: LocalItem,
        previous: Option<&Previous>,
    ) -> Result<bool> {
        if !local.kind.accepts(content) {
            return Err(invalid());
        }
        let existing = previous.and_then(|p| p.item);
        let target = ItemRef {
            library,
            item: existing.unwrap_or_else(ItemId::generate),
        };
        let fields = local.fields;
        let key = format!("{:x}", Sha256::digest(serde_json::to_vec(&fields)?));
        let previous_key = previous.and_then(|p| p.metadata_key.as_deref());
        let edit_fields = existing.is_none()
            || (!local.metadata_invalid && previous_key != Some(&key));
        let mut dependencies: Vec<_> = local
            .sidecars
            .iter()
            .map(|p| text(p).map(str::to_owned))
            .collect::<Result<_>>()?;
        for slot in &local.artwork {
            for path in &slot.dependencies {
                dependencies.push(text(path)?.to_owned());
            }
        }
        dependencies.sort();
        dependencies.dedup();
        let art = Self::changed_artwork(tx, target, local.artwork).await?;
        let update = edit_fields
            || !art.is_empty()
            || previous.is_some_and(|p| !p.available);
        if !update {
            // A newly added fallback or moved file may change dependencies
            // without changing the selected image.
            if !local.metadata_invalid {
                sqlx::query!("UPDATE ferrex.catalog_local_bindings SET dependencies=$3
                     WHERE library_id=$1 AND asset_id=$2 AND dependencies IS DISTINCT FROM $3",
                     library.0,asset.0,&dependencies
                ).execute(tx).await?;
            }
            return Ok(false);
        }
        let title = fields.title.as_deref().unwrap_or("Untitled");
        let revision = if existing.is_some() {
            sqlx::query_scalar!(
                "UPDATE ferrex.catalog_items SET title=CASE WHEN $3 AND NOT title_pinned THEN $4 ELSE title END,
                        published_on=CASE WHEN $3 THEN $5 ELSE published_on END
                  WHERE library_id=$1 AND id=$2 RETURNING revision",
                library.0,target.item.0,edit_fields,title,fields.published_on
            ).fetch_one(&mut *tx).await?
        } else {
            let revision=sqlx::query_scalar!(
                "INSERT INTO ferrex.catalog_items(library_id,id,kind,family,title,published_on)
                 VALUES($1,$2,$3,$4,$5,$6) RETURNING revision",
                library.0,target.item.0,local.kind.code(),local.kind.family().code(),title,fields.published_on
            ).fetch_one(&mut *tx).await?;
            let edition = EditionId::generate();
            let rendition = RenditionId::generate();
            sqlx::query!("INSERT INTO ferrex.catalog_editions(library_id,id,item_id) VALUES($1,$2,$3)",
                library.0,edition.0,target.item.0).execute(&mut *tx).await?;
            sqlx::query!("INSERT INTO ferrex.catalog_renditions(library_id,id,edition_id,content) VALUES($1,$2,$3,$4)",
                library.0,rendition.0,edition.0,content.code()).execute(&mut *tx).await?;
            sqlx::query!("INSERT INTO ferrex.catalog_parts(library_id,rendition_id,position,asset_id) VALUES($1,$2,0,$3)",
                library.0,rendition.0,asset.0).execute(&mut *tx).await?;
            revision
        };
        sqlx::query!(
            "INSERT INTO ferrex.catalog_local_bindings AS b(library_id,asset_id,item_id,metadata_key,dependencies,album)
             VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(library_id,asset_id) DO UPDATE SET
                metadata_key=CASE WHEN $7 THEN excluded.metadata_key ELSE b.metadata_key END,
                album=CASE WHEN $7 THEN excluded.album ELSE b.album END,
                dependencies=CASE WHEN $8 THEN b.dependencies ELSE excluded.dependencies END",
            library.0,asset.0,target.item.0,key,&dependencies,fields.album,edit_fields,local.metadata_invalid
        ).execute(&mut *tx).await?;
        if edit_fields {
            Self::local_evidence(tx, target, local.kind, &fields).await?;
        }
        for changed in art {
            let slot = changed.slot.code();
            match changed.selection {
                Selection::Selected(pic) => {
                    sqlx::query!(
                        "INSERT INTO ferrex.catalog_artwork AS a(library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height)
                         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(library_id,item_id,slot) DO UPDATE SET
                         revision=excluded.revision,provenance=excluded.provenance,fingerprint=excluded.fingerprint,
                         jpeg=excluded.jpeg,width=excluded.width,height=excluded.height WHERE NOT a.pinned",
                        library.0,target.item.0,slot,revision,pic.provenance,pic.fingerprint,pic.jpeg,pic.width as i32,pic.height as i32
                    ).execute(&mut *tx).await?;
                }
                Selection::Absent => {
                    sqlx::query!("DELETE FROM ferrex.catalog_artwork WHERE library_id=$1 AND item_id=$2 AND slot=$3 AND NOT pinned",
                        library.0,target.item.0,slot).execute(&mut *tx).await?;
                }
                Selection::Invalid => {}
            }
        }
        Ok(true)
    }

    async fn changed_artwork(
        tx: &mut PgConnection,
        target: ItemRef,
        images: Vec<Artwork>,
    ) -> Result<Vec<Artwork>> {
        let current=sqlx::query!(
            "SELECT slot,provenance,pinned,fingerprint FROM ferrex.catalog_artwork
              WHERE library_id=$1 AND item_id=$2 FOR UPDATE",
            target.library.0,target.item.0
        ).fetch_all(tx).await?;
        Ok(images
            .into_iter()
            .filter(|image| {
                let prior =
                    current.iter().find(|p| p.slot == image.slot.code());
                if prior.is_some_and(|p| p.pinned) {
                    return false;
                }
                match &image.selection {
                    Selection::Absent => prior.is_some(),
                    Selection::Invalid => false,
                    Selection::Selected(pic) => prior.is_none_or(|p| {
                        p.fingerprint != pic.fingerprint
                            || p.provenance != pic.provenance
                    }),
                }
            })
            .collect())
    }

    async fn local_evidence(
        tx: &mut PgConnection,
        target: ItemRef,
        kind: ItemKind,
        fields: &LocalFields,
    ) -> Result<()> {
        let library = target.library.0;
        let item = target.item.0;
        sqlx::query!("DELETE FROM ferrex.catalog_credits WHERE library_id=$1 AND item_id=$2 AND provenance='local'",
            library,item).execute(&mut *tx).await?;
        if let Some(creator) = &fields.creator {
            let role = if kind == ItemKind::Recording {
                "artist"
            } else {
                "creator"
            };
            sqlx::query!("INSERT INTO ferrex.catalog_credits(library_id,item_id,role,position,credited_as,provenance)
                VALUES($1,$2,$3,0,$4,'local') ON CONFLICT DO NOTHING",
                library,item,role,creator).execute(&mut *tx).await?;
        }
        if kind == ItemKind::Upload {
            sqlx::query!("DELETE FROM ferrex.catalog_aliases WHERE library_id=$1 AND item_id=$2 AND provenance='info.json'",
                library,item).execute(&mut *tx).await?;
            sqlx::query!("DELETE FROM ferrex.catalog_uploads WHERE library_id=$1 AND item_id=$2",
                library,item).execute(&mut *tx).await?;
            if let Some(source) = &fields.source {
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_aliases(library_id,item_id,provider,entity,external_id,provenance)
                     VALUES($1,$2,$3,'video',$4,'info.json') ON CONFLICT DO NOTHING",
                    library,item,source.site,source.external_id
                ).execute(&mut *tx).await?;
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_uploads(library_id,item_id,site,external_id,channel_id,playlist_id,playlist_position)
                     VALUES($1,$2,$3,$4,$5,$6,$7)",
                    library,item,source.site,source.external_id,source.channel_id,source.playlist_id,source.playlist_position
                ).execute(&mut *tx).await?;
            }
        }
        Ok(())
    }
}
