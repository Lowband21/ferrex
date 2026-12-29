use super::subtitles::Companions;
use super::*;
use crate::infra::media::catalog_file::{Observation, open_checked};
use std::path::Path;
use uuid::Uuid;

pub struct Resource {
    pub file: tokio::fs::File,
    pub byte_len: u64,
    pub media_type: String,
    pub music: bool,
}

impl std::fmt::Debug for Resource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resource")
            .field("byte_len", &self.byte_len)
            .field("media_type", &self.media_type)
            .finish_non_exhaustive()
    }
}

impl PostgresCatalogRepository {
    pub(super) async fn lease_on(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        manifest: &Manifest,
    ) -> Result<Lease> {
        let id = Uuid::new_v4();
        sqlx::query!("DELETE FROM ferrex.catalog_leases WHERE account_id=$1 AND expires_at<=now()",
            corpus.account_id()).execute(&mut *tx).await?;
        let expires_at=sqlx::query_scalar!(
            "INSERT INTO ferrex.catalog_leases(id,account_id,policy_revision,corpus_revision,
                  library_id,item_id,edition_id,rendition_id,manifest_revision,expires_at)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,now()+interval '4 hours') RETURNING expires_at",
            id,corpus.account_id(),corpus.policy_revision(),corpus.corpus_revision(),
            manifest.target.library.0,manifest.target.item.0,manifest.edition.0,manifest.rendition.0,manifest.revision
        ).fetch_one(tx).await?;
        Ok(Lease { id, expires_at })
    }

    /// Authorize an exact part on every request. Never fetch by asset or path
    /// alone, even if a different authorized item shares the same bytes.
    pub async fn resource(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
    ) -> Result<Resource> {
        self.checked_resource(corpus, request, false)
            .await
            .map(|(media, _)| media)
    }

    /// Only the new regular libraries offer server-rendered video.
    pub async fn video_resource(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
    ) -> Result<(Resource, Companions)> {
        let (media, companions) =
            self.checked_resource(corpus, request, true).await?;
        if !media.media_type.starts_with("video/") {
            return Err(missing());
        }
        Ok((media, companions))
    }

    async fn checked_resource(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
        converted: bool,
    ) -> Result<(Resource, Companions)> {
        let target = request.target;
        let mut tx = self.authorized(corpus, target.library).await?;
        if converted {
            let (_, family) =
                Self::snapshot_on(&mut tx, target.library).await?;
            if !matches!(
                family,
                LibraryFamily::Music | LibraryFamily::MixedVideo
            ) {
                return Err(missing());
            }
        }
        let row=sqlx::query!(
            r#"SELECT a.root_path,a.relative_path,a.byte_len,a.modified_ns,a.file_key,a.media_type,
                    (l.library_type='music') AS "music!"
                 FROM ferrex.catalog_leases s
                 JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled
                 JOIN ferrex.catalog_manifest_parts p ON p.library_id=s.library_id AND p.item_id=s.item_id
                   AND p.edition_id=s.edition_id AND p.rendition_id=s.rendition_id
                   AND p.manifest_revision=s.manifest_revision AND p.available AND NOT p.film_file
                 JOIN ferrex.catalog_assets a ON a.library_id=p.library_id AND a.id=p.asset_id
                WHERE s.id=$1 AND s.account_id=$2 AND s.policy_revision=$3 AND s.corpus_revision=$4
                  AND s.library_id=$5 AND s.item_id=$6 AND s.edition_id=$7 AND s.rendition_id=$8
                  AND s.manifest_revision=$9 AND p.part_id=$10 AND p.asset_revision=$11
                  AND s.expires_at>clock_timestamp()"#,
            request.lease_id,corpus.account_id(),corpus.policy_revision(),corpus.corpus_revision(),
            target.library.0,target.item.0,request.edition.0,request.rendition.0,
            request.manifest_revision,request.part.0,request.asset_revision
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        tx.commit().await?;
        let expected = Observation {
            byte_len: row.byte_len,
            modified_ns: row.modified_ns,
            file_key: row.file_key,
        };
        let file = open_checked(
            Path::new(&row.root_path),
            Path::new(&row.relative_path),
            &expected,
        )
        .await
        .map_err(|_| missing())?;
        Ok((
            Resource {
                file,
                byte_len: row.byte_len as u64,
                music: row.music,
                media_type: row
                    .media_type
                    .unwrap_or_else(|| "application/octet-stream".into()),
            },
            Companions::new(row.root_path, row.relative_path),
        ))
    }

    pub async fn artwork(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ArtworkRequest,
    ) -> Result<Vec<u8>> {
        let target = request.target;
        let mut tx = self.authorized(corpus, target.library).await?;
        let jpeg=sqlx::query_scalar!(
            r#"SELECT coalesce(a.jpeg,p.jpeg) AS "jpeg!" FROM ferrex.catalog_artwork a
               JOIN ferrex.libraries l ON l.id=a.library_id AND l.enabled
               LEFT JOIN ferrex.catalog_pictures p ON p.library_id=a.library_id AND p.fingerprint=a.picture
              WHERE a.library_id=$1 AND a.item_id=$2 AND a.slot=$3 AND a.revision=$4"#,
            target.library.0,target.item.0,request.slot.code(),request.revision
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        tx.commit().await?;
        Ok(jpeg)
    }
}

impl PostgresCatalogRepository {
    /// Periodic check for a long-running HTTP body. Authentication supplies
    /// the login ID. Revoking either the login or the library stops the body.
    pub async fn lease_deadline(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ResourceRequest,
        session_id: Uuid,
    ) -> Result<chrono::DateTime<chrono::Utc>> {
        let target = request.target;
        if !corpus.permits_library(target.library) {
            return Err(missing());
        }
        let deadline=sqlx::query_scalar!(
            r#"SELECT least(a.expires_at,s.expires_at) AS "deadline!"
               FROM ferrex.catalog_leases s JOIN ferrex.auth_sessions a ON a.user_id=s.account_id
               JOIN ferrex.account_content_policies c ON c.account_id=a.user_id AND c.revision=s.policy_revision
               JOIN ferrex.content_access_server v ON v.corpus_revision=s.corpus_revision
               JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled
               JOIN ferrex.catalog_manifest_parts p ON p.library_id=s.library_id AND p.item_id=s.item_id
                 AND p.edition_id=s.edition_id AND p.rendition_id=s.rendition_id
                 AND p.manifest_revision=s.manifest_revision AND p.available AND NOT p.film_file
              WHERE s.id=$1 AND a.id=$2 AND s.account_id=$3 AND v.server_id=$4 AND NOT a.revoked
                AND s.library_id=$5 AND s.item_id=$6 AND s.edition_id=$7 AND s.rendition_id=$8
                AND s.manifest_revision=$9 AND p.part_id=$10 AND p.asset_revision=$11
                AND least(a.expires_at,s.expires_at)>clock_timestamp()
                AND ferrex.content_account_can_read_library(a.user_id,s.library_id)"#,
            request.lease_id,session_id,corpus.account_id(),corpus.server_id(),target.library.0,target.item.0,
            request.edition.0,request.rendition.0,request.manifest_revision,request.part.0,request.asset_revision
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?;
        Ok(deadline)
    }
}
