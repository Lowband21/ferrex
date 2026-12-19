//! Catalog registration is an administrative operation. Ordinary discovery
//! never returns roots or the owner's account ID.
use super::*;
use crate::{
    domain::scan::catalog::local_kind,
    infra::media::catalog_file::safe_relative,
};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct CatalogSource {
    pub id: LibraryId,
    pub family: LibraryFamily,
    pub roots: Vec<PathBuf>,
    pub watch: bool,
}

impl std::fmt::Debug for CatalogSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogSource")
            .field("id", &self.id)
            .field("family", &self.family)
            .field("root_count", &self.roots.len())
            .field("watch", &self.watch)
            .finish()
    }
}

async fn registration_paths(
    media_root: &Path,
    paths: &[String],
) -> Result<Vec<String>> {
    let base = tokio::fs::canonicalize(media_root)
        .await
        .map_err(|_| invalid())?;
    let mut roots = Vec::with_capacity(paths.len());
    for relative in paths {
        if !safe_relative(Path::new(relative)) {
            return Err(invalid());
        }
        let path = base.join(relative);
        if tokio::fs::canonicalize(&path)
            .await
            .map_err(|_| invalid())?
            != path
            || !tokio::fs::metadata(&path)
                .await
                .map_err(|_| invalid())?
                .is_dir()
        {
            return Err(invalid());
        }
        roots.push(path.into_os_string().into_string().map_err(|_| invalid())?);
    }
    Ok(roots)
}

impl PostgresCatalogRepository {
    /// The HTTP boundary checks library creation permission. Bind the owner
    /// to the authenticated principal, never to a field from the request.
    pub async fn register(
        &self,
        corpus: &AuthorizedCorpus,
        media_root: &Path,
        request: &RegisterLibrary,
    ) -> Result<CatalogLibrary> {
        let name = request.name.trim();
        if name.is_empty()
            || name.len() > 255
            || name.chars().any(char::is_control)
            || !(1..=64).contains(&request.roots.len())
            || local_kind(request.family).is_none()
        {
            return Err(invalid());
        }
        let roots = registration_paths(media_root, &request.roots).await?;
        // Old roots may have been configured using a symlink. Also check
        // their resolved location before inserting canonical paths.
        let old = sqlx::query_scalar!(
            r#"SELECT DISTINCT unnest(paths) AS "path!" FROM ferrex.libraries"#
        )
        .fetch_all(&self.pool)
        .await?;
        for path in old {
            let existing =
                crate::infra::media::catalog_file::resolve_configured_root(
                    Path::new(&path),
                )
                .await
                .map_err(|_| conflict())?;
            if roots.iter().any(|r| {
                existing.starts_with(r) || Path::new(r).starts_with(&existing)
            }) {
                return Err(conflict());
            }
        }
        let mut tx = self.pool.begin().await?;
        let account = corpus.account_id();
        let all=sqlx::query_scalar!(
            "SELECT p.all_libraries FROM ferrex.account_content_policies p
              JOIN ferrex.users u ON p.account_id=u.id CROSS JOIN ferrex.content_access_server s
              WHERE p.account_id=$1 AND p.revision=$2 AND s.server_id=$3 AND s.corpus_revision=$4 AND u.is_active
              FOR UPDATE OF p,s",
            account,corpus.policy_revision(),corpus.server_id(),corpus.corpus_revision()
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        let id = LibraryId::new();
        let private = request.family.private_by_default();
        sqlx::query!(
            "INSERT INTO ferrex.libraries(id,name,library_type,paths,watch_for_changes,
                auto_scan,analyze_on_scan,private_owner_id)
             VALUES($1,$2,$3,$4,$5,false,false,$6)",
            id.0,name,request.family.code(),&roots,request.watch_for_changes,private.then_some(account)
        ).execute(&mut *tx).await.map_err(|e| match e.as_database_error().and_then(|d|d.constraint()) {
            Some("catalog_library_roots"|"libraries_name_key")=>conflict(),
            _=>MediaError::Database(e),
        })?;
        if !all {
            sqlx::query!("INSERT INTO ferrex.account_library_grants(account_id,library_id) VALUES($1,$2)",account,id.0)
               .execute(&mut *tx).await?;
            sqlx::query!("UPDATE ferrex.account_content_policies SET revision=revision+1,updated_by=$1,updated_at=now() WHERE account_id=$1",account)
               .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(CatalogLibrary {
            id,
            name: name.into(),
            family: request.family,
            private,
            enabled: true,
        })
    }

    pub async fn set_membership(
        &self,
        corpus: &AuthorizedCorpus,
        request: &SetMembership,
    ) -> Result<()> {
        let owner = corpus.account_id();
        if owner == request.account_id || request.account_id.is_nil() {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, request.library).await?;
        sqlx::query!(
            "SELECT id FROM ferrex.libraries WHERE id=$1 AND private_owner_id=$2 FOR UPDATE",
            request.library.0,owner
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        if request.shared {
            sqlx::query!(
                "INSERT INTO ferrex.private_library_members(library_id,owner_id,account_id)
                 VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
                request.library.0,owner,request.account_id
            ).execute(&mut *tx).await.map_err(|e| if e.as_database_error().is_some_and(|db|db.is_foreign_key_violation()){
                missing()
            }else{e.into()})?;
        } else {
            sqlx::query!(
                "DELETE FROM ferrex.private_library_members WHERE library_id=$1 AND owner_id=$2 AND account_id=$3",
                request.library.0,owner,request.account_id
            ).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Internal scan-runtime inventory. Never serialize these paths.
    pub async fn watched_sources(&self) -> Result<Vec<CatalogSource>> {
        let rows=sqlx::query!(
            "SELECT id,library_type,paths FROM ferrex.libraries
              WHERE enabled AND watch_for_changes AND library_type NOT IN ('movies','tvshows')"
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let family = LibraryFamily::from_code(&r.library_type)?;
                local_kind(family)?;
                Some(CatalogSource {
                    id: LibraryId(r.id),
                    family,
                    roots: r.paths.into_iter().map(PathBuf::from).collect(),
                    watch: true,
                })
            })
            .collect())
    }

    /// Only the creator may trigger an on-demand scan of a private root.
    pub async fn scan_source(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
    ) -> Result<CatalogSource> {
        let mut tx = self.authorized(corpus, library).await?;
        let row=sqlx::query!(
            "SELECT library_type,paths,watch_for_changes FROM ferrex.libraries
              WHERE id=$1 AND enabled AND (private_owner_id IS NULL OR private_owner_id=$2)",
            library.0,corpus.account_id()
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let family =
            LibraryFamily::from_code(&row.library_type).ok_or_else(invalid)?;
        local_kind(family).ok_or_else(invalid)?;
        tx.commit().await?;
        Ok(CatalogSource {
            id: library,
            family,
            roots: row.paths.into_iter().map(PathBuf::from).collect(),
            watch: row.watch_for_changes,
        })
    }
}
