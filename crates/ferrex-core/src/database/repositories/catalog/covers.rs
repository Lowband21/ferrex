//! Music release and artist artwork. A pin is a normal, versioned catalog
//! slot. Scanning and restoration both use the current group membership.
use super::*;
use uuid::Uuid;

struct Selected {
    hash: String,
    jpeg: Vec<u8>,
    width: i32,
    height: i32,
}

impl PostgresCatalogRepository {
    /// Called only after a full-session library manager check. No file or
    /// external URL can be supplied to the catalog writer.
    pub async fn music_covers(
        &self,
        corpus: &AuthorizedCorpus,
        request: &MusicCoverRequest,
        archive_enabled: bool,
    ) -> Result<MusicCoverOptions> {
        self.require_family(LibraryFamily::Music)?;
        let target = request.target;
        let library = target.library.0;
        let id = target.item.0;
        let mut tx = self.authorized(corpus, target.library).await?;
        let row=sqlx::query!(
            r#"SELECT i.kind,i.revision FROM ferrex.catalog_items i
               JOIN ferrex.libraries l ON l.id=i.library_id AND l.library_type='music'
                  AND l.enabled AND l.private_owner_id IS NULL
               JOIN ferrex.catalog_groups g ON g.library_id=i.library_id AND g.item_id=i.id
               JOIN ferrex.catalog_entries e ON e.library_id=i.library_id AND e.id=i.id
              WHERE i.library_id=$1 AND i.id=$2 AND i.kind IN ('music.release','music.artist')"#,
            library,id
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        if request.revision != row.revision {
            return Err(conflict());
        }
        let mut candidates = Vec::new();
        if request.action == MusicCoverAction::Inspect {
            // Return one representative per distinct image. Repeated covers
            // on an entire disc must not push the other disc out of the list.
            let rows=sqlx::query!(
                r#"SELECT DISTINCT ON (a.fingerprint) i.id,i.kind,i.title,i.revision,
                          a.revision AS cover_revision
                     FROM ferrex.catalog_placements p
                     JOIN ferrex.catalog_items i ON i.library_id=p.library_id AND i.id=p.child_id
                     JOIN ferrex.catalog_entries e ON e.library_id=i.library_id AND e.id=i.id AND e.available
                     JOIN ferrex.catalog_artwork a ON a.library_id=i.library_id AND a.item_id=i.id
                       AND a.slot='cover' AND a.provenance<>'local:album'
                    WHERE p.library_id=$1 AND p.parent_id=$2 AND p.local_sort IS NOT NULL
                      AND p.scheme IN ('album','videos','albums','songs','music_videos')
                      AND NOT EXISTS (SELECT FROM ferrex.catalog_artwork cur
                         WHERE cur.library_id=$1 AND cur.item_id=$2 AND cur.slot='cover'
                           AND cur.fingerprint=a.fingerprint)
                    ORDER BY a.fingerprint,(p.scheme='albums') DESC,p.local_sort COLLATE "C",p.child_id
                    LIMIT $3"#,library,id,COVER_CHOICES as i64
            ).fetch_all(&mut *tx).await?;
            candidates = rows
                .into_iter()
                .map(|r| Summary {
                    target: ItemRef {
                        library: target.library,
                        item: ItemId(r.id),
                    },
                    kind: r.kind,
                    title: r.title,
                    revision: r.revision,
                    available: true,
                    cover_revision: Some(r.cover_revision),
                    byline: None,
                    gap_from: None,
                })
                .collect();
            candidates.sort_by(|a, b| {
                a.title
                    .cmp(&b.title)
                    .then_with(|| a.target.item.0.cmp(&b.target.item.0))
            });
        } else {
            // An item's public revision is the optimistic lock even when the
            // previous cover was absent. Failed attachments roll it back.
            let version=sqlx::query_scalar!(
                "UPDATE ferrex.catalog_items SET title=title
                  WHERE library_id=$1 AND id=$2 AND revision=$3 RETURNING revision",
                library,id,row.revision
            ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
            if request.action == MusicCoverAction::Automatic {
                let deleted=sqlx::query!("DELETE FROM ferrex.catalog_artwork
                    WHERE library_id=$1 AND item_id=$2 AND slot='cover' AND pinned
                      AND provenance='manual:music'",library,id)
                    .execute(&mut *tx).await?;
                if deleted.rows_affected() != 1 {
                    return Err(conflict());
                }
            } else {
                let image = selected(
                    &mut tx,
                    corpus.account_id(),
                    library,
                    id,
                    request.action,
                )
                .await?;
                sqlx::query!("INSERT INTO ferrex.catalog_pictures(library_id,fingerprint,jpeg)
                     VALUES($1,$2,$3) ON CONFLICT DO NOTHING",library,image.hash,image.jpeg)
                    .execute(&mut *tx).await?;
                let pinned=sqlx::query!("INSERT INTO ferrex.catalog_artwork AS a
                       (library_id,item_id,slot,revision,provenance,pinned,fingerprint,picture,width,height)
                     VALUES ($1,$2,'cover',$3,'manual:music',true,$4,$4,$5,$6)
                     ON CONFLICT(library_id,item_id,slot) DO UPDATE
                      SET revision=greatest(a.revision+1,excluded.revision),
                          provenance=excluded.provenance,pinned=true,fingerprint=excluded.fingerprint,
                          jpeg=NULL,picture=excluded.picture,width=excluded.width,height=excluded.height
                      WHERE NOT a.pinned OR a.provenance='manual:music'",
                    library,id,version,image.hash,image.width,image.height)
                    .execute(&mut *tx).await?;
                if pinned.rows_affected() != 1 {
                    return Err(conflict());
                }
            }
            sqlx::query!(
                "SELECT ferrex.catalog_refresh_music_cover($1,$2,$3)",
                library,
                id,
                archive_enabled
            )
            .execute(&mut *tx)
            .await?;
            if row.kind == "music.release" {
                let artists=sqlx::query_scalar!("SELECT DISTINCT parent_id FROM ferrex.catalog_placements
                    WHERE library_id=$1 AND child_id=$2 AND scheme='albums' AND local_sort IS NOT NULL
                    ORDER BY parent_id",library,id).fetch_all(&mut *tx).await?;
                for artist in artists {
                    sqlx::query!(
                        "SELECT ferrex.catalog_refresh_music_cover($1,$2,$3)",
                        library,
                        artist,
                        archive_enabled
                    )
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        let result=sqlx::query!(
            r#"SELECT i.revision,a.provenance AS "provenance?",a.pinned AS "pinned?"
                 FROM ferrex.catalog_items i LEFT JOIN ferrex.catalog_artwork a
                  ON a.library_id=i.library_id AND a.item_id=i.id AND a.slot='cover'
                WHERE i.library_id=$1 AND i.id=$2"#,library,id
        ).fetch_one(&mut *tx).await?;
        let source = match result.provenance.as_deref() {
            None => MusicCoverSource::Missing,
            Some("manual:music") if result.pinned == Some(true) => {
                MusicCoverSource::Manual
            }
            Some("musicbrainz:front") => MusicCoverSource::Archive,
            Some(_) => MusicCoverSource::Library,
        };
        let hint = if source != MusicCoverSource::Missing
            || request.action != MusicCoverAction::Inspect
        {
            None
        } else if row.kind == "music.artist" {
            Some(MusicCoverHint::Artist)
        } else if !archive_enabled {
            Some(MusicCoverHint::ArchiveOff)
        } else {
            let status=sqlx::query!(
                r#"SELECT l.music_lookup,
                     EXISTS(SELECT FROM ferrex.catalog_scans s
                          WHERE s.library_id=l.id AND s.completed_at IS NOT NULL) AS "scanned!",
                     EXISTS(SELECT FROM ferrex.catalog_music_cover_candidates c
                          WHERE c.library_id=l.id AND c.album_id=$2) AS "eligible!",
                     EXISTS(SELECT FROM ferrex.catalog_music_fronts f
                          WHERE f.library_id=l.id AND f.item_id=$2 AND f.retry_at>now()) AS "cooldown!"
                    FROM ferrex.libraries l WHERE l.id=$1 AND l.enabled AND l.library_type='music'"#,
                library,id
            ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
            Some(if !status.scanned {
                MusicCoverHint::AwaitScan
            } else if status.eligible {
                MusicCoverHint::Pending
            } else if status.cooldown {
                MusicCoverHint::RetryLater
            } else if status.music_lookup {
                MusicCoverHint::CheckMatches
            } else {
                MusicCoverHint::NeedsRelease
            })
        };
        tx.commit().await?;
        Ok(MusicCoverOptions {
            target,
            revision: result.revision,
            hint,
            source,
            candidates,
        })
    }
}

async fn selected(
    tx: &mut PgConnection,
    account: Uuid,
    library: Uuid,
    parent: Uuid,
    action: MusicCoverAction,
) -> Result<Selected> {
    match action {
        MusicCoverAction::Upload { upload } => {
            let row=sqlx::query!("DELETE FROM ferrex.artwork_uploads
                WHERE id=$1 AND owner_id=$2 AND channel_id IS NULL AND collection_id IS NULL
                  AND expires_at>now() RETURNING token,jpeg,width,height",upload,account)
                .fetch_optional(tx).await?.ok_or_else(missing)?;
            Ok(Selected {
                hash: format!("manual:{}", row.token),
                jpeg: row.jpeg,
                width: row.width,
                height: row.height,
            })
        }
        MusicCoverAction::Member { item, revision } => {
            let row=sqlx::query!(
               r#"SELECT a.fingerprint,coalesce(a.jpeg,pic.jpeg) AS "jpeg!",a.width,a.height
                    FROM ferrex.catalog_placements p
                    JOIN ferrex.catalog_entries i ON i.library_id=p.library_id AND i.id=p.child_id AND i.available
                    JOIN ferrex.catalog_artwork a ON a.library_id=p.library_id AND a.item_id=p.child_id
                        AND a.slot='cover' AND a.provenance<>'local:album'
                    LEFT JOIN ferrex.catalog_pictures pic ON pic.library_id=a.library_id AND pic.fingerprint=a.picture
                   WHERE p.library_id=$1 AND p.parent_id=$2 AND p.child_id=$3 AND p.local_sort IS NOT NULL
                     AND p.scheme IN ('album','videos','albums','songs','music_videos') AND a.revision=$4 LIMIT 1"#,
                library,parent,item.0,revision
            ).fetch_optional(tx).await?.ok_or_else(conflict)?;
            Ok(Selected {
                hash: row.fingerprint,
                jpeg: row.jpeg,
                width: row.width,
                height: row.height,
            })
        }
        _ => Err(invalid()),
    }
}
