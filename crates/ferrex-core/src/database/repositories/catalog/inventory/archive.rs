//! The provider sees just the release ID. Catalog identity, eligibility,
//! generation fencing and the library-scoped cache stay on this side.
use super::*;
use sha2::{Digest, Sha256};

pub(crate) struct CoverCandidate {
    pub library: LibraryId,
    pub generation: i64,
    pub album: Uuid,
    pub release: Uuid,
    pub cached: bool,
}

impl PostgresCatalogRepository {
    /// Active libraries with a fully published, successful inventory.
    pub(crate) async fn cover_heads(
        &self,
    ) -> Result<Vec<(LibraryId, i64, i64)>> {
        self.require_family(LibraryFamily::Music)?;
        let rows=sqlx::query!(
            "SELECT s.library_id,s.generation,p.revision
               FROM ferrex.catalog_scans s
               JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled AND l.library_type='music'
               JOIN ferrex.catalog_publications p ON p.library_id=s.library_id
              WHERE s.completed_at IS NOT NULL ORDER BY s.library_id"
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| (LibraryId(r.library_id), r.generation, r.revision))
            .collect())
    }

    /// Advance over at most one chunk of publications, including a chunk
    /// containing no eligible albums. Never skip a ninth eligible result.
    pub(crate) async fn cover_batch(
        &self,
        library: LibraryId,
        generation: i64,
        after: i64,
        head: i64,
    ) -> Result<(i64, Vec<CoverCandidate>)> {
        self.require_family(LibraryFamily::Music)?;
        let rows = sqlx::query_file!(
            "src/database/repositories/catalog/inventory/fronts.sql",
            library.0,
            generation,
            after,
            head
        )
        .fetch_all(&self.pool)
        .await?;
        let end = rows.last().map_or(head, |last| {
            if rows.len() == 8 {
                last.revision.unwrap_or(last.through)
            } else {
                last.through
            }
        });
        let covers = rows
            .into_iter()
            .filter_map(|r| {
                Some(CoverCandidate {
                    library,
                    generation,
                    album: r.album?,
                    release: r.release?,
                    cached: r.cached?,
                })
            })
            .collect();
        Ok((end, covers))
    }

    pub(crate) async fn missing_fronts(
        &self,
        library: LibraryId,
        generation: i64,
    ) -> Result<Vec<CoverCandidate>> {
        self.require_family(LibraryFamily::Music)?;
        let rows = sqlx::query!(
            r#"SELECT album_id AS "album!",release_id AS "release!",cached AS "cached!"
                 FROM ferrex.catalog_music_cover_candidates
                WHERE library_id=$1 AND generation=$2
                ORDER BY album_id LIMIT 24"#,
            library.0, generation
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| CoverCandidate {
                library,
                generation,
                album: row.album,
                release: row.release,
                cached: row.cached,
            })
            .collect())
    }

    pub(crate) async fn needs_front(
        &self,
        cover: &CoverCandidate,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT FROM ferrex.catalog_music_cover_candidates
                 WHERE library_id=$1 AND generation=$2 AND album_id=$3 AND release_id=$4 AND NOT cached) AS "needed!""#,
            cover.library.0, cover.generation, cover.album, cover.release
        ).fetch_one(&self.pool).await?)
    }

    pub(crate) async fn publish_front(
        &self,
        cover: &CoverCandidate,
        picture: Option<(Vec<u8>, u32, u32)>,
        retry: Option<i32>,
    ) -> Result<()> {
        let (key, bytes, width, height) = match picture {
            Some((jpeg, w, h)) => (
                Some(format!("caa-jpeg-{:x}", Sha256::digest(&jpeg))),
                Some(jpeg),
                Some(w as i32),
                Some(h as i32),
            ),
            None => (None, None, None, None),
        };
        sqlx::query_scalar!(
            r#"SELECT ferrex.catalog_apply_music_front($1,$2,$3,$4,$5,$6,$7,$8,$9) AS "published!""#,
            cover.library.0, cover.generation, cover.album, cover.release,
            key, bytes, width, height, retry
        ).fetch_one(&self.pool).await?;
        Ok(())
    }
}
