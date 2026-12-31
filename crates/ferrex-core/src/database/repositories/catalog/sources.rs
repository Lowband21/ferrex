//! Catalog registration is an administrative operation. Ordinary discovery
//! never returns roots or the owner's account ID.
use super::*;
use crate::{
    domain::{
        scan::catalog::local_kind,
        server_changes::{Change, Target},
    },
    infra::media::catalog_file::safe_relative,
};
use serde_json::json;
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

pub(super) async fn registration_paths(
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
    pub(super) async fn reserved_roots(&self) -> Result<Vec<PathBuf>> {
        let mut roots = Vec::new();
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
            roots.push(existing);
        }
        Ok(roots)
    }

    /// The HTTP boundary checks library creation permission. Bind the owner
    /// to the authenticated principal, never to a field from the request.
    pub async fn register(
        &self,
        corpus: &AuthorizedCorpus,
        media_root: &Path,
        request: &RegisterLibrary,
    ) -> Result<CatalogLibrary> {
        self.register_with_schedule(
            corpus,
            media_root,
            request,
            CatalogSchedule::default(),
            None,
            false,
        )
        .await
    }

    /// Both admin clients and the library picker use this transaction.
    pub async fn register_with_schedule(
        &self,
        corpus: &AuthorizedCorpus,
        media_root: &Path,
        request: &RegisterLibrary,
        schedule: CatalogSchedule,
        lookup: Option<AnimeLookup>,
        music_lookup: bool,
    ) -> Result<CatalogLibrary> {
        self.require_family(request.family)?;
        if lookup.is_some() && request.family != LibraryFamily::MixedVideo
            || music_lookup && request.family != LibraryFamily::Music
        {
            return Err(invalid());
        }
        let interval = schedule.interval()?;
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
        for existing in self.reserved_roots().await? {
            if roots.iter().any(|r| {
                existing.starts_with(r) || Path::new(r).starts_with(&existing)
            }) {
                return Err(conflict());
            }
        }
        let id = if matches!(
            request.family,
            LibraryFamily::Music | LibraryFamily::MixedVideo
        ) {
            crate::database::repositories::known_titles::library_id(
                &self.pool,
                request.family.code(),
                name,
                &roots,
            )
            .await?
            .unwrap_or_else(LibraryId::new)
        } else {
            LibraryId::new()
        };
        let mut tx = self.pool.begin().await?;
        let account = corpus.account_id();
        let all=sqlx::query_scalar!(
            "SELECT p.all_libraries FROM ferrex.account_content_policies p
              JOIN ferrex.users u ON p.account_id=u.id CROSS JOIN ferrex.content_access_server s
              WHERE p.account_id=$1 AND p.revision=$2 AND s.server_id=$3 AND s.corpus_revision=$4 AND u.is_active
              FOR UPDATE OF p,s",
            account,corpus.policy_revision(),corpus.server_id(),corpus.corpus_revision()
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        let private = request.family.private_by_default();
        sqlx::query!(
            "INSERT INTO ferrex.libraries(id,name,library_type,paths,watch_for_changes,
                auto_scan,analyze_on_scan,private_owner_id,enabled,scan_interval_minutes,anime_lookup,music_lookup)
             VALUES($1,$2,$3,$4,$5,$6,false,$7,$8,$9,$10,$11)",
            id.0,name,request.family.code(),&roots,request.watch_for_changes,
            schedule.regular,private.then_some(account),schedule.enabled,interval,lookup.map(AnimeLookup::code),music_lookup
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
        let change = Change::new(
            "library.create",
            Target::library(id, name),
            format!("Added the library {name}"),
        )
        .after(json!({
            "name": name,
            "library_type": request.family.code(),
            "paths": roots,
            "watch_for_changes": request.watch_for_changes,
            "private": private,
            "auto_scan": schedule.regular,
            "enabled": schedule.enabled,
            "scan_interval_minutes": interval,
            "anime_lookup":lookup,
            "music_lookup":music_lookup,
        }));
        self.author
            .with_account(Some(account))
            .record(&mut *tx, change)
            .await?;
        tx.commit().await?;
        Ok(CatalogLibrary {
            id,
            name: name.into(),
            family: request.family,
            private,
            enabled: schedule.enabled,
        })
    }

    pub async fn set_membership(
        &self,
        corpus: &AuthorizedCorpus,
        request: &SetMembership,
    ) -> Result<()> {
        self.set_reviewed_membership(corpus, request, None).await
    }

    /// The policy revision also advances on every actual membership change.
    /// Lock the recipient before the library, in the same order as policy edits.
    pub async fn set_reviewed_membership(
        &self,
        corpus: &AuthorizedCorpus,
        request: &SetMembership,
        reviewed_revision: Option<i64>,
    ) -> Result<()> {
        let owner = corpus.account_id();
        if owner == request.account_id || request.account_id.is_nil() {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, request.library).await?;
        if let Some(expected) = reviewed_revision {
            self.require_owner(&mut tx, corpus, request.library).await?;
            let row = sqlx::query!(
                r#"SELECT p.revision, (u.is_active AND (p.all_libraries OR EXISTS (
                       SELECT FROM ferrex.account_library_grants g WHERE g.account_id=p.account_id AND g.library_id=$2
                   ))) AS "eligible!"
                   FROM ferrex.account_content_policies p JOIN ferrex.users u ON u.id=p.account_id
                   WHERE p.account_id=$1 FOR UPDATE OF p"#,
                request.account_id,request.library.0
            ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
            if expected != row.revision || (request.shared && !row.eligible) {
                return Err(conflict());
            }
        }
        sqlx::query!(
            "SELECT id FROM ferrex.libraries WHERE id=$1 AND private_owner_id=$2 FOR UPDATE",
            request.library.0,owner
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let changed = if request.shared {
            sqlx::query!(
                "INSERT INTO ferrex.private_library_members(library_id,owner_id,account_id)
                 VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
                request.library.0,owner,request.account_id
            ).execute(&mut *tx).await.map_err(|e| if e.as_database_error().is_some_and(|db|db.is_foreign_key_violation()){
                missing()
            }else{e.into()})?
        } else {
            sqlx::query!(
                "DELETE FROM ferrex.private_library_members WHERE library_id=$1 AND owner_id=$2 AND account_id=$3",
                request.library.0,owner,request.account_id
            ).execute(&mut *tx).await?
        };
        if changed.rows_affected() > 0 {
            let library =
                Target::find_library(&mut *tx, request.library).await?;
            let user = Target::find_user(&mut *tx, request.account_id).await?;
            let (library_name, user) = (library.name(), user.name());
            let summary = if request.shared {
                format!("Shared the library {library_name} with {user}")
            } else {
                format!(
                    "Stopped sharing the library {library_name} with {user}"
                )
            };
            self.author
                .with_account(Some(owner))
                .record(
                    &mut *tx,
                    Change::new("library.share", library, summary),
                )
                .await?;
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

impl PostgresCatalogRepository {
    pub async fn owned_libraries(
        &self,
        corpus: &AuthorizedCorpus,
    ) -> Result<Vec<LibraryId>> {
        let rows = sqlx::query_scalar!(
            "SELECT id FROM ferrex.libraries WHERE private_owner_id=$1 AND enabled ORDER BY id",
            corpus.account_id()
        ).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(LibraryId)
            .filter(|id| corpus.permits_library(*id))
            .collect())
    }

    async fn require_owner(
        &self,
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
    ) -> Result<()> {
        sqlx::query!(
            "SELECT id FROM ferrex.libraries WHERE id=$1 AND private_owner_id=$2 AND enabled",
            library.0, corpus.account_id()
        ).fetch_optional(tx).await?.ok_or_else(missing)?;
        Ok(())
    }

    /// Without user directory permission, an owner can review and revoke
    /// existing shares and look up one exact username. Never expose other
    /// library assignments, account settings or authentication data.
    pub async fn recipients(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        username: &str,
        after: Option<&str>,
        directory: bool,
    ) -> Result<LibraryResult> {
        if username.len() > 128 || after.is_some_and(|s| s.len() > 128) {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, library).await?;
        self.require_owner(&mut tx, corpus, library).await?;
        let rows = sqlx::query!(
            r#"SELECT p.account_id, u.username::text AS "username!", p.revision,
                      (m.account_id IS NOT NULL) AS "shared!",
                      (u.is_active AND (p.all_libraries OR EXISTS (
                           SELECT FROM ferrex.account_library_grants g
                           WHERE g.account_id=p.account_id AND g.library_id=$1
                       ))) AS "eligible!"
               FROM ferrex.account_content_policies p JOIN ferrex.users u ON u.id=p.account_id
               LEFT JOIN ferrex.private_library_members m ON m.library_id=$1 AND m.account_id=u.id
               WHERE u.id<>$2 AND (m.account_id IS NOT NULL OR u.is_active)
                 AND (($3='' AND ($4 OR m.account_id IS NOT NULL)) OR lower(u.username::text)=lower($3))
                 AND ($5::text IS NULL OR u.username::text COLLATE "C">$5)
               ORDER BY u.username::text COLLATE "C" LIMIT $6"#,
               library.0,corpus.account_id(),username,directory,after,i64::from(PAGE_LIMIT)+1
        ).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        let more = rows.len() > usize::from(PAGE_LIMIT);
        let entries = rows
            .into_iter()
            .take(usize::from(PAGE_LIMIT))
            .map(|r| Recipient {
                account_id: r.account_id,
                username: r.username,
                revision: r.revision,
                eligible: r.eligible,
                shared: r.shared,
            })
            .collect();
        Ok(LibraryResult::People {
            library,
            entries,
            more,
        })
    }

    /// Present a dedicated operator-specified root without enumerating
    /// the contents of its parent or allowing access to sibling shares.
    pub async fn source_mount(
        &self,
        base: &Path,
        name: &str,
        after: Option<&str>,
    ) -> Result<LibraryResult> {
        let root =
            tokio::fs::canonicalize(base).await.map_err(|_| missing())?;
        let path = root.join(name);
        if !safe_relative(Path::new(name))
            || name.contains('/')
            || !tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir())
            || tokio::fs::canonicalize(&path)
                .await
                .map_err(|_| missing())?
                != path
        {
            return Err(missing());
        }
        let reserved = self.reserved_roots().await?;
        let mut entries = Vec::new();
        if after.is_none_or(|s| s < name)
            && !reserved.iter().any(|r| path.starts_with(r))
        {
            entries.push(SourceFolder {
                name: name.to_owned(),
                selectable: !reserved.iter().any(|r| r.starts_with(&path)),
            });
        }
        Ok(LibraryResult::Folders {
            parent: String::new(),
            entries,
            more: false,
        })
    }

    /// List directory names only. An existing root and its entire subtree
    /// are hidden regardless of the requester's access to that library.
    pub async fn source_folders(
        &self,
        base: &Path,
        parent: &str,
        after: Option<&str>,
    ) -> Result<LibraryResult> {
        use std::collections::BTreeMap;
        use tokio::fs;
        if parent.len() > 4096
            || (!parent.is_empty() && !safe_relative(Path::new(parent)))
            || after.is_some_and(|s| {
                s.is_empty() || s.len() > 255 || s.contains('/')
            })
        {
            return Err(invalid());
        }
        let root = fs::canonicalize(base).await.map_err(|_| missing())?;
        let current = if parent.is_empty() {
            root
        } else {
            root.join(parent)
        };
        let reserved = self.reserved_roots().await?;
        if reserved.iter().any(|r| current.starts_with(r))
            || fs::canonicalize(&current).await.map_err(|_| missing())?
                != current
        {
            return Err(missing());
        }
        let mut dir = fs::read_dir(&current).await.map_err(|_| missing())?;
        let mut page = BTreeMap::new();
        let limit = usize::from(PAGE_LIMIT);
        while let Some(entry) = dir.next_entry().await.map_err(|_| missing())? {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if after.is_some_and(|a| name.as_str() <= a)
                || name.len() > 255
                || name.chars().any(char::is_control)
                || !safe_relative(Path::new(&name))
                || !entry.file_type().await.is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            let path = current.join(&name);
            if reserved.iter().any(|r| path.starts_with(r)) {
                continue;
            }
            page.insert(name, !reserved.iter().any(|r| r.starts_with(&path)));
            if page.len() > limit + 1 {
                page.pop_last();
            }
        }
        if fs::canonicalize(&current).await.map_err(|_| missing())? != current {
            return Err(missing());
        }
        let more = page.len() > limit;
        let entries = page
            .into_iter()
            .take(limit)
            .map(|(name, selectable)| SourceFolder { name, selectable })
            .collect();
        Ok(LibraryResult::Folders {
            parent: parent.into(),
            entries,
            more,
        })
    }
}
