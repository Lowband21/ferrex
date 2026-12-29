use super::*;
use crate::domain::scan::catalog::m3u::Import;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};

impl PostgresCatalogRepository {
    pub(crate) async fn import_playlist(
        &self,
        run: &Inventory,
        root: &Path,
        relative: &Path,
        import: Option<Import>,
        report: &mut ScanReport,
    ) -> Result<()> {
        let mut tx = self.current_scan(run).await?;
        let library = run.library.0;
        let (root, relative) = (text(root)?, text(relative)?);
        let source = format!(
            "{:x}",
            Sha256::digest(format!("{root}\0{relative}").as_bytes())
        );
        // An interrupted write, empty mount or damaged document must not
        // erase a previously good list.
        let existing = sqlx::query!(
            "UPDATE ferrex.catalog_playlists SET seen_generation=$3,missing_since=NULL
              WHERE library_id=$1 AND source_key=$2 AND owner_id IS NULL RETURNING id,name",
            library, source, run.generation
        ).fetch_optional(&mut *tx).await?;
        let Some(import) = import else {
            report.warnings += 1;
            tx.commit().await?;
            return Ok(());
        };
        let items = sqlx::query_scalar!(
            "SELECT b.item_id
               FROM unnest($3::text[]) WITH ORDINALITY AS line(path,ord)
               JOIN ferrex.catalog_assets a ON a.library_id=$1 AND a.root_path=$2 AND a.relative_path=line.path
               JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
               JOIN ferrex.catalog_items i ON i.library_id=b.library_id AND i.id=b.item_id
              WHERE i.kind='music.recording' ORDER BY line.ord",
            library, root, &import.paths
        ).fetch_all(&mut *tx).await?;
        let skipped = import.skipped
            + import.paths.len().saturating_sub(items.len()) as u64;
        report.warnings += skipped;
        if items.is_empty() || (existing.is_some() && skipped > 0) {
            if skipped == 0 {
                report.warnings += 1;
            }
            tx.commit().await?;
            return Ok(());
        }
        let mut old: HashMap<Uuid, VecDeque<Uuid>> = HashMap::new();
        let id = if let Some(list) = existing {
            let rows = sqlx::query!(
                "SELECT id,item_id FROM ferrex.catalog_playlist_entries
                   WHERE library_id=$1 AND playlist_id=$2 ORDER BY position",
                library,
                list.id
            )
            .fetch_all(&mut *tx)
            .await?;
            if list.name == import.name
                && rows.iter().map(|r| &r.item_id).eq(items.iter())
            {
                tx.commit().await?;
                return Ok(());
            }
            for row in rows {
                old.entry(row.item_id).or_default().push_back(row.id);
            }
            sqlx::query!(
                "UPDATE ferrex.catalog_playlists SET name=$3,revision=revision+1,changed_at=clock_timestamp()
                 WHERE library_id=$1 AND id=$2 AND owner_id IS NULL",
                library, list.id, import.name
            ).execute(&mut *tx).await?;
            sqlx::query!(
                "DELETE FROM ferrex.catalog_playlist_entries WHERE library_id=$1 AND playlist_id=$2",
                library, list.id
            ).execute(&mut *tx).await?;
            list.id
        } else {
            sqlx::query_scalar!(
                "INSERT INTO ferrex.catalog_playlists(library_id,name,source_key,seen_generation)
                 VALUES ($1,$2,$3,$4) RETURNING id",
                library, import.name, source, run.generation
            ).fetch_one(&mut *tx).await?
        };
        let entries: Vec<Uuid> = items
            .iter()
            .map(|item| {
                old.get_mut(item)
                    .and_then(VecDeque::pop_front)
                    .unwrap_or_else(Uuid::new_v4)
            })
            .collect();
        sqlx::query!(
            "INSERT INTO ferrex.catalog_playlist_entries(library_id,playlist_id,id,item_id,position)
             SELECT $1,$2,s.id,s.item,(s.ord-1)::integer
               FROM unnest($3::uuid[], $4::uuid[]) WITH ORDINALITY AS s(id,item,ord)",
            library, id, &entries, &items
        ).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
