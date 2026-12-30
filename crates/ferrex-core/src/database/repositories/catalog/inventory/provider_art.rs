//! Fallback artwork obtained during a server-side provider lookup. The
//! ordinary inventory owns selection, inheritance, delivery and pinning.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct ProviderPicture {
    pub library: LibraryId,
    pub movie: bool,
    pub id: u64,
    pub slot: ArtSlot,
    pub key: String,
}

impl ProviderPicture {
    fn subject(&self) -> &'static str {
        if self.movie { "film" } else { "series" }
    }
    fn id(&self) -> Result<i64> {
        if self.id == 0
            || self.id > i32::MAX as u64
            || self.slot == ArtSlot::Thumbnail
            || self.key.len() != 64
            || !self.key.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(invalid());
        }
        Ok(self.id as i64)
    }
}

impl PostgresCatalogRepository {
    /// These methods are called only after selection of the operator's
    /// configured library. A client cannot ask us to fetch an arbitrary URL.
    pub async fn cached_provider_picture(
        &self,
        art: &ProviderPicture,
    ) -> Result<Option<String>> {
        self.require_family(LibraryFamily::MixedVideo)?;
        let id = art.id()?;
        Ok(sqlx::query_scalar!(
            "UPDATE ferrex.catalog_provider_images a SET requested_at=clock_timestamp()
              FROM ferrex.libraries l WHERE l.id=$1 AND l.library_type='mixed_video' AND l.enabled
               AND l.anime_lookup IN ('review_artwork','automatic_artwork')
               AND a.library_id=l.id AND a.subject=$2 AND a.tmdb=$3 AND a.slot=$4 AND a.path_key=$5
              RETURNING a.picture",
            art.library.0,art.subject(),id,art.slot.code(),art.key
        ).fetch_optional(&self.pool).await?)
    }

    pub async fn stage_provider_picture(
        &self,
        art: &ProviderPicture,
        raw: Vec<u8>,
    ) -> Result<String> {
        self.require_family(LibraryFamily::MixedVideo)?;
        let id = art.id()?;
        let (jpeg, width, height) = tokio::task::spawn_blocking(move || {
            crate::infra::media::artwork::normalize_artwork(&raw)
        })
        .await
        .map_err(|_| invalid())?
        .map_err(|_| invalid())?;
        let picture = format!("tmdb-jpeg-{:x}", Sha256::digest(&jpeg));
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SELECT id FROM ferrex.libraries WHERE id=$1 AND enabled AND library_type='mixed_video'
               AND anime_lookup IN ('review_artwork','automatic_artwork') FOR SHARE",
            art.library.0
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_pictures(library_id,fingerprint,jpeg)
            VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
            art.library.0,
            picture,
            jpeg
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("INSERT INTO ferrex.catalog_provider_images(library_id,subject,tmdb,slot,path_key,picture,width,height)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8)
            ON CONFLICT(library_id,subject,tmdb,slot,picture) DO UPDATE SET
                requested_at=clock_timestamp(),path_key=excluded.path_key",
            art.library.0,art.subject(),id,art.slot.code(),art.key,picture,width as i32,height as i32
        ).execute(&mut *tx).await?;
        // Expire abandoned previews in small batches. Keep references
        // behind a local override and the last undo, even weeks later.
        sqlx::query!(
            "WITH old AS (
                SELECT a.ctid AS rid FROM ferrex.catalog_provider_images a
                 WHERE a.library_id=$1 AND requested_at<now()-interval '1 day'
                   AND NOT EXISTS (SELECT FROM ferrex.catalog_review_sources r
                     WHERE r.library_id=$1 AND r.correction ? 'catalog_details'
                       AND r.correction @> jsonb_build_object('catalog_details',jsonb_build_object(a.slot,a.picture)))
                   AND NOT EXISTS (SELECT FROM ferrex.catalog_review_sources r
                     WHERE r.library_id=$1 AND (r.previous->'catalog_details')->>a.slot=a.picture)
                 ORDER BY requested_at LIMIT 16 FOR UPDATE SKIP LOCKED
            ) DELETE FROM ferrex.catalog_provider_images a USING old WHERE a.ctid=old.rid",
            art.library.0
        ).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(picture)
    }

    pub(super) async fn provider_images(
        tx: &mut PgConnection,
        item: ItemRef,
    ) -> Result<()> {
        sqlx::query!(
            "INSERT INTO ferrex.catalog_artwork AS a
              (library_id,item_id,slot,revision,provenance,fingerprint,width,height,picture)
             SELECT c.library_id,c.item_id,c.slot,i.revision,'tmdb:catalog',c.picture,c.width,c.height,c.picture
              FROM ferrex.catalog_description_images c JOIN ferrex.catalog_items i
                ON i.library_id=c.library_id AND i.id=c.item_id
             WHERE c.library_id=$1 AND c.item_id=$2
             ON CONFLICT(library_id,item_id,slot) DO UPDATE SET
                 revision=greatest(a.revision+1,excluded.revision),picture=excluded.picture,
                 fingerprint=excluded.fingerprint,width=excluded.width,height=excluded.height
             WHERE NOT a.pinned AND a.provenance='tmdb:catalog' AND a.fingerprint<>excluded.fingerprint",
            item.library.0,item.item.0
        ).execute(&mut *tx).await?;
        sqlx::query!(
            "DELETE FROM ferrex.catalog_artwork a WHERE library_id=$1 AND item_id=$2
                AND NOT pinned AND provenance='tmdb:catalog' AND NOT EXISTS(
                    SELECT FROM ferrex.catalog_description_images c
                     WHERE c.library_id=$1 AND c.item_id=$2 AND c.slot=a.slot)",
            item.library.0,item.item.0
        ).execute(tx).await?;
        Ok(())
    }
}
