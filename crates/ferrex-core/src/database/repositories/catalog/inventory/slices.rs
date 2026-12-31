//! Explicit episode boundaries in one source. The combined and individual
//! manifests keep separate identities when the mapping is changed or removed.
use super::*;
use crate::domain::scan::catalog::{EpisodeSlice, LocalFields};

fn segment(
    fields: &LocalFields,
    notes: &MediaNotes,
    slice: &EpisodeSlice,
) -> Result<(LocalFields, MediaNotes)> {
    let mut detail = fields.clone();
    detail.episodes.clear();
    if let Some(themes) = &slice.themes {
        detail.themes.clone_from(themes);
    }
    let mut selected = notes.clone();
    let tags = selected.anime.as_mut().ok_or_else(invalid)?;
    tags.episode = Some(slice.episode.clone());
    tags.episode_key = slice.episode_key.clone();
    tags.season = slice.season.or(tags.season);
    tags.absolute = slice.absolute.clone();
    tags.order = slice.order;
    tags.broadcast = None;
    tags.disc_order = None;
    tags.chronological = None;
    tags.timeline = None;
    tags.preferred_cut = false;
    detail.title = Some(slice.title.clone().unwrap_or_else(|| {
        format!(
            "{} · {}",
            tags.series.as_deref().unwrap_or("Episode"),
            slice.episode
        )
    }));
    selected.markers.retain_mut(|marker| {
        if marker.start_ms < slice.start_ms || marker.end_ms > slice.end_ms {
            return false;
        }
        marker.start_ms -= slice.start_ms;
        marker.end_ms -= slice.start_ms;
        true
    });
    detail.notes = Some(selected.clone());
    Ok((detail, selected))
}

impl PostgresCatalogRepository {
    pub(super) async fn organize(
        tx: &mut PgConnection,
        item: ItemRef,
        kind: ItemKind,
        fields: &LocalFields,
        notes: &MediaNotes,
    ) -> Result<()> {
        let library = item.library.0;
        let source = item.item.0;
        if kind == ItemKind::Recording && notes.music.is_some() {
            return Self::organize_cues(tx, item, fields, notes).await;
        }
        if notes.anime.is_none() {
            return Self::organize_one(tx, item, kind, fields, notes).await;
        }
        let active = kind == ItemKind::Episode && !fields.episodes.is_empty();
        let keys: Vec<_> = if active {
            fields.episodes.iter().map(|s| s.key.clone()).collect()
        } else {
            Vec::new()
        };
        let withdrawn=sqlx::query_scalar!(
            "UPDATE ferrex.catalog_episode_slices SET active=false
              WHERE library_id=$1 AND source_id=$2 AND active AND NOT (slice_key=ANY($3::text[]))
              RETURNING item_id",library,source,&keys
        ).fetch_all(&mut *tx).await?;
        Self::withdraw_ranges(
            tx,
            item,
            active,
            withdrawn,
            LibraryFamily::MixedVideo,
        )
        .await?;
        if !active {
            return Self::organize_one(tx, item, kind, fields, notes).await;
        }
        Self::prune_placements(
            tx,
            item,
            vec![],
            vec![],
            LibraryFamily::MixedVideo,
        )
        .await?;
        let binding=sqlx::query!(
            "SELECT a.id,a.content FROM ferrex.catalog_local_bindings b
               JOIN ferrex.catalog_assets a ON a.library_id=b.library_id AND a.id=b.asset_id
              WHERE b.library_id=$1 AND b.item_id=$2",library,source
        ).fetch_one(&mut *tx).await?;
        let content = binding.content.ok_or_else(invalid)?;
        for slice in &fields.episodes {
            let (detail, selected) = segment(fields, notes, slice)?;
            let start = i64::try_from(slice.start_ms).map_err(|_| invalid())?;
            let end = i64::try_from(slice.end_ms).map_err(|_| invalid())?;
            let title = detail.title.as_deref().ok_or_else(invalid)?;
            let found = sqlx::query!(
                "SELECT item_id,active FROM ferrex.catalog_episode_slices
                  WHERE library_id=$1 AND source_id=$2 AND slice_key=$3",
                library,
                source,
                slice.key
            )
            .fetch_optional(&mut *tx)
            .await?;
            let child = if let Some(prior) = found {
                if !prior.active {
                    sqlx::query!(
                        "UPDATE ferrex.catalog_episode_slices SET active=true
                        WHERE library_id=$1 AND item_id=$2",
                        library,
                        prior.item_id
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query!(
                    "UPDATE ferrex.catalog_items SET title=CASE WHEN title_pinned THEN title ELSE $3 END,
                        published_on=$4 WHERE library_id=$1 AND id=$2",library,prior.item_id,title,detail.published_on
                ).execute(&mut *tx).await?;
                sqlx::query!(
                    "UPDATE ferrex.catalog_parts p SET start_ms=$3,end_ms=$4
                       FROM ferrex.catalog_editions e JOIN ferrex.catalog_renditions r
                          ON r.library_id=e.library_id AND r.edition_id=e.id
                      WHERE e.library_id=$1 AND e.item_id=$2 AND p.rendition_id=r.id
                        AND p.library_id=$1 AND p.asset_id=$5
                        AND ROW(p.start_ms,p.end_ms) IS DISTINCT FROM ROW($3,$4)",
                    library,prior.item_id,start,end,binding.id
                ).execute(&mut *tx).await?;
                prior.item_id
            } else {
                let id = Uuid::new_v4();
                let edition = Uuid::new_v4();
                let rendition = Uuid::new_v4();
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_items(library_id,id,kind,family,title,published_on)
                     VALUES ($1,$2,'tv.episode','mixed_video',$3,$4)",library,id,title,detail.published_on
                ).execute(&mut *tx).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_editions(library_id,id,item_id) VALUES($1,$2,$3)",
                    library,edition,id).execute(&mut *tx).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_renditions(library_id,id,edition_id,content) VALUES($1,$2,$3,$4)",
                    library,rendition,edition,content).execute(&mut *tx).await?;
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_parts(library_id,rendition_id,position,asset_id,start_ms,end_ms)
                     VALUES ($1,$2,0,$3,$4,$5)",library,rendition,binding.id,start,end
                ).execute(&mut *tx).await?;
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_episode_slices(library_id,source_id,slice_key,item_id)
                     VALUES ($1,$2,$3,$4)",library,source,slice.key,id
                ).execute(&mut *tx).await?;
                id
            };
            Self::slice_art(tx, library, source, child).await?;
            Self::organize_one(
                tx,
                ItemRef {
                    library: item.library,
                    item: ItemId(child),
                },
                kind,
                &detail,
                &selected,
            )
            .await?;
        }
        Ok(())
    }

    pub(super) async fn withdraw_ranges(
        tx: &mut PgConnection,
        item: ItemRef,
        active: bool,
        mut withdrawn: Vec<Uuid>,
        family: LibraryFamily,
    ) -> Result<()> {
        let library = item.library.0;
        let source = item.item.0;
        for id in &withdrawn {
            Self::prune_placements(
                tx,
                ItemRef {
                    library: item.library,
                    item: ItemId(*id),
                },
                vec![],
                vec![],
                family,
            )
            .await?;
        }
        if active {
            withdrawn.push(source);
        }
        if !withdrawn.is_empty() {
            // Visibility changes revoke delivery, not the timeline. Restoring
            // an unchanged interval can resolve the same bookmark again.
            sqlx::query!(
                "DELETE FROM ferrex.catalog_leases
                    WHERE library_id=$1 AND item_id=ANY($2)",
                library,
                &withdrawn
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "DELETE FROM ferrex.catalog_offline_permits
                    WHERE library_id=$1 AND item_id=ANY($2)",
                library,
                &withdrawn
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "UPDATE ferrex.catalog_items SET title=title
                    WHERE library_id=$1 AND id=ANY($2)",
                library,
                &withdrawn
            )
            .execute(&mut *tx)
            .await?;
        }
        Ok(())
    }

    pub(super) async fn slice_art(
        tx: &mut PgConnection,
        library: Uuid,
        source: Uuid,
        child: Uuid,
    ) -> Result<()> {
        sqlx::query!(
            "DELETE FROM ferrex.catalog_artwork a WHERE library_id=$1 AND item_id=$3 AND NOT pinned
                AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork s
                    WHERE s.library_id=$1 AND s.item_id=$2 AND s.slot=a.slot AND s.fingerprint=a.fingerprint)",
            library,source,child
        ).execute(&mut *tx).await?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_artwork(library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height,picture)
             SELECT a.library_id,i.id,a.slot,i.revision,a.provenance,a.fingerprint,a.jpeg,a.width,a.height,a.picture
               FROM ferrex.catalog_artwork a JOIN ferrex.catalog_items i ON i.library_id=a.library_id AND i.id=$3
              WHERE a.library_id=$1 AND a.item_id=$2 ON CONFLICT DO NOTHING",library,source,child
        ).execute(&mut *tx).await?;
        Ok(())
    }
}
