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
        let sources = sqlx::query_scalar!(
            "SELECT b.item_id
               FROM unnest($3::text[]) WITH ORDINALITY AS line(path,ord)
               JOIN ferrex.catalog_assets a ON a.library_id=$1 AND a.root_path=$2 AND a.relative_path=line.path
               JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
               JOIN ferrex.catalog_items i ON i.library_id=b.library_id AND i.id=b.item_id
              WHERE i.kind='music.recording' ORDER BY line.ord",
            library, root, &import.paths
        ).fetch_all(&mut *tx).await?;
        let skipped = import.skipped
            + import.paths.len().saturating_sub(sources.len()) as u64;
        report.warnings += skipped;
        if !sources.is_empty() && (existing.is_none() || skipped == 0) {
            if let Some(items) = expansion(&mut tx, library, &sources).await? {
                let (id, old_name) = if let Some(list) = existing {
                    sqlx::query!(
                        "UPDATE ferrex.catalog_playlists SET imported_items=$3
                         WHERE library_id=$1 AND id=$2 AND imported_items IS DISTINCT FROM $3",
                         library, list.id, &sources
                    ).execute(&mut *tx).await?;
                    (list.id, Some(list.name))
                } else {
                    let id = sqlx::query_scalar!(
                        "INSERT INTO ferrex.catalog_playlists(library_id,name,source_key,seen_generation,imported_items)
                         VALUES ($1,$2,$3,$4,$5) RETURNING id",
                        library, import.name, source, run.generation, &sources
                    ).fetch_one(&mut *tx).await?;
                    (id, None)
                };
                project(
                    &mut tx,
                    library,
                    id,
                    old_name.as_deref(),
                    &import.name,
                    &items,
                )
                .await?;
            } else {
                report.warnings += 1;
            }
        } else if skipped == 0 {
            report.warnings += 1;
        }
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn refresh_imported_lists(
        tx: &mut PgConnection,
        item: ItemRef,
    ) -> Result<()> {
        let library = item.library.0;
        let rows=sqlx::query!(
            r#"SELECT id,name,imported_items AS "sources!" FROM ferrex.catalog_playlists
               WHERE library_id=$1 AND owner_id IS NULL AND imported_items @> ARRAY[$2::uuid]
               ORDER BY id FOR UPDATE"#, library,item.item.0
        ).fetch_all(&mut *tx).await?;
        for row in rows {
            if let Some(items) = expansion(tx, library, &row.sources).await? {
                project(
                    tx,
                    library,
                    row.id,
                    Some(&row.name),
                    &row.name,
                    &items,
                )
                .await?;
            }
        }
        Ok(())
    }
}

// Bound the expanded count even for a repeated large disc. Never publish
// a prefix of an over-limit playlist.
async fn expansion(
    tx: &mut PgConnection,
    library: Uuid,
    sources: &[Uuid],
) -> Result<Option<Vec<Uuid>>> {
    let items = sqlx::query_scalar!(
        r#"SELECT coalesce(c.item_id,line.id) AS "item!"
             FROM unnest($2::uuid[]) WITH ORDINALITY AS line(id,ord)
             LEFT JOIN ferrex.catalog_cue_tracks c
               ON c.library_id=$1 AND c.source_id=line.id AND c.active
            ORDER BY line.ord,c.first_frame LIMIT $3"#,
        library,
        sources,
        (PLAYLIST_LIMIT + 1) as i64
    )
    .fetch_all(&mut *tx)
    .await?;
    Ok((items.len() <= PLAYLIST_LIMIT).then_some(items))
}

async fn project(
    tx: &mut PgConnection,
    library: Uuid,
    id: Uuid,
    old_name: Option<&str>,
    name: &str,
    items: &[Uuid],
) -> Result<()> {
    let mut old: HashMap<Uuid, VecDeque<Uuid>> = HashMap::new();
    if let Some(old_name) = old_name {
        let rows = sqlx::query!(
            "SELECT id,item_id FROM ferrex.catalog_playlist_entries
                   WHERE library_id=$1 AND playlist_id=$2 ORDER BY position",
            library,
            id
        )
        .fetch_all(&mut *tx)
        .await?;
        if old_name == name && rows.iter().map(|r| &r.item_id).eq(items.iter())
        {
            return Ok(());
        }
        for row in rows {
            old.entry(row.item_id).or_default().push_back(row.id);
        }
        sqlx::query!(
                "UPDATE ferrex.catalog_playlists SET name=$3,revision=revision+1,changed_at=clock_timestamp()
                 WHERE library_id=$1 AND id=$2 AND owner_id IS NULL",
                library, id, name
            ).execute(&mut *tx).await?;
        sqlx::query!(
                "DELETE FROM ferrex.catalog_playlist_entries WHERE library_id=$1 AND playlist_id=$2",
                library, id
            ).execute(&mut *tx).await?;
    }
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
            library, id, &entries, items
        ).execute(&mut *tx).await?;
    Ok(())
}
