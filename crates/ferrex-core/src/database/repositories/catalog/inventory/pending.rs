//! The review inbox owns unlisted releases. Saving a proposal cannot add a
//! catalog, search or playback target. Publication runs under the same write
//! transaction as the review receipt and rechecks the observed file.
use super::*;
use crate::domain::scan::catalog::{
    Artwork, LocalFields, LocalItem, path::observe,
};

impl PostgresCatalogRepository {
    pub(super) async fn propose_release(
        conn: &mut PgConnection,
        library: LibraryId,
        asset: AssetId,
        kind: ItemKind,
        fields: &LocalFields,
        artwork: &[Artwork],
        dependencies: &[String],
        metadata_revision: &str,
        replacing: Option<ItemId>,
        issue: Option<TmdbIssue>,
    ) -> Result<()> {
        let evidence = serde_json::to_value(fields)?;
        let pictures = serde_json::to_value(artwork)?;
        let diagnostic = issue.map(serde_json::to_value).transpose()?;
        let saved=sqlx::query!(r#"
          INSERT INTO ferrex.catalog_anime_proposals AS p
              (library_id,asset_id,item_id,replacing,input_kind,evidence,artwork,dependencies,metadata_revision,lookup_issue,stamp)
          SELECT a.library_id,a.id,coalesce($8::uuid,gen_random_uuid()),$8 IS NOT NULL,$3,$4,$5,$6,$7,$9,jsonb_build_array(a.root_path,a.relative_path,a.byte_len,a.modified_ns,a.file_key)
            FROM ferrex.catalog_assets a
           WHERE a.library_id=$1 AND a.id=$2 AND a.available
             AND (($8 IS NULL AND NOT EXISTS(SELECT FROM ferrex.catalog_parts t WHERE t.library_id=$1 AND t.asset_id=$2))
                 OR EXISTS (SELECT FROM ferrex.catalog_local_bindings b
                     WHERE b.library_id=$1 AND b.asset_id=$2 AND b.item_id=$8))
          ON CONFLICT(library_id,asset_id) DO UPDATE SET
              lookup_issue=excluded.lookup_issue,input_kind=excluded.input_kind,evidence=excluded.evidence,artwork=excluded.artwork,
              dependencies=excluded.dependencies,metadata_revision=excluded.metadata_revision,stamp=excluded.stamp,revision=p.revision+1
            WHERE p.replacing=excluded.replacing AND (NOT p.replacing OR p.item_id=excluded.item_id)
              AND (p.input_kind,p.evidence,p.artwork,p.dependencies,p.metadata_revision,p.lookup_issue,p.stamp)
              IS DISTINCT FROM (excluded.input_kind,excluded.evidence,excluded.artwork,excluded.dependencies,excluded.metadata_revision,excluded.lookup_issue,excluded.stamp)
        "#,library.0,asset.0,kind.code(),evidence,pictures,dependencies,metadata_revision,replacing.map(|item|item.0),diagnostic).execute(&mut *conn).await?;
        if saved.rows_affected() == 0 {
            return Ok(());
        }
        if let Some(item) = replacing {
            sqlx::query!("UPDATE ferrex.catalog_review_sources SET revision=revision+1 WHERE library_id=$1 AND item_id=$2",
                library.0,item.0).execute(&mut *conn).await?;
        }
        let mut retained = Vec::new();
        for slot in artwork {
            if let Selection::Selected(pic) = &slot.selection {
                retained.push(pic.fingerprint.clone());
                sqlx::query!("INSERT INTO ferrex.catalog_pictures(library_id,fingerprint,jpeg)
                  VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",library.0,pic.fingerprint,pic.jpeg)
                  .execute(&mut *conn).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_proposed_pictures(library_id,asset_id,picture)
                  VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",library.0,asset.0,pic.fingerprint)
                  .execute(&mut *conn).await?;
            }
        }
        sqlx::query!(
            "DELETE FROM ferrex.catalog_proposed_pictures
            WHERE library_id=$1 AND asset_id=$2 AND picture<>ALL($3)",
            library.0,
            asset.0,
            &retained
        )
        .execute(conn)
        .await?;
        Ok(())
    }

    pub(super) async fn publish_proposal(
        conn: &mut PgConnection,
        target: ItemRef,
        version: i64,
    ) -> Result<()> {
        // Scans lock the asset before touching a proposal. Preserve that order.
        let library = target.library;
        let asset=sqlx::query_scalar!(r#"
            SELECT a.id AS "id!" FROM ferrex.catalog_assets a
              JOIN ferrex.catalog_anime_proposals p ON p.library_id=a.library_id AND p.asset_id=a.id
              LEFT JOIN ferrex.catalog_review_sources r ON p.replacing AND r.library_id=p.library_id AND r.item_id=p.item_id
             WHERE p.library_id=$1 AND p.item_id=$2 AND a.available
               AND (CASE WHEN p.replacing THEN r.revision ELSE p.revision END)=$3
             FOR UPDATE OF a"#,library.0,target.item.0,version)
             .fetch_optional(&mut *conn).await?.ok_or_else(conflict)?;
        let row=sqlx::query!(r#"
            SELECT p.input_kind,p.artwork,p.dependencies,p.evidence,p.metadata_revision,p.replacing,a.content,
                   a.root_path,a.relative_path,a.byte_len,a.modified_ns,a.file_key
              FROM ferrex.catalog_anime_proposals p
              JOIN ferrex.catalog_assets a ON a.library_id=p.library_id AND a.id=p.asset_id
              JOIN ferrex.libraries l ON l.id=p.library_id AND l.enabled AND l.library_type='mixed_video'
                   AND l.private_owner_id IS NULL AND a.root_path=ANY(l.paths)
              LEFT JOIN ferrex.catalog_review_sources r ON p.replacing AND r.library_id=p.library_id AND r.item_id=p.item_id
             WHERE p.library_id=$1 AND p.item_id=$2 AND p.asset_id=$4 AND a.available
               AND (CASE WHEN p.replacing THEN r.revision ELSE p.revision END)=$3
               AND p.stamp=jsonb_build_array(a.root_path,a.relative_path,a.byte_len,a.modified_ns,a.file_key)
               AND ((NOT p.replacing AND NOT EXISTS (SELECT FROM ferrex.catalog_parts t WHERE t.library_id=p.library_id AND t.asset_id=p.asset_id))
                    OR (p.replacing AND EXISTS (SELECT FROM ferrex.catalog_local_bindings b
                        WHERE b.library_id=p.library_id AND b.item_id=p.item_id AND b.asset_id=p.asset_id)))
             FOR UPDATE OF p"#,library.0,target.item.0,version,asset).fetch_optional(&mut *conn).await?.ok_or_else(conflict)?;
        let stamp = Observation {
            byte_len: row.byte_len,
            modified_ns: row.modified_ns,
            file_key: row.file_key,
        };
        let root = Path::new(&row.root_path);
        let file = Path::new(&row.relative_path);
        let current = tokio::time::timeout(Duration::from_secs(3), async {
            let revision =
                crate::domain::scan::catalog::release_revision(root, file)
                    .await
                    .map_err(|_| conflict())?;
            let media = observe(root, file).await.map_err(|_| conflict())?;
            Ok::<_, MediaError>((revision, media))
        })
        .await
        .map_err(|_| conflict())??;
        if current.0 != row.metadata_revision || current.1 != stamp {
            return Err(conflict());
        }
        let mut artwork: Vec<Artwork> = serde_json::from_value(row.artwork)?;
        for slot in &mut artwork {
            if let Selection::Selected(pic) = &mut slot.selection {
                pic.jpeg=sqlx::query_scalar!("SELECT a.jpeg FROM ferrex.catalog_pictures a
                    JOIN ferrex.catalog_proposed_pictures p ON p.library_id=a.library_id AND p.picture=a.fingerprint
                    WHERE p.library_id=$1 AND p.asset_id=$2 AND p.picture=$3",
                    library.0,asset,pic.fingerprint).fetch_optional(&mut *conn).await?.ok_or_else(conflict)?;
            }
        }
        // Install the reviewed source under the *same* item. The editor
        // applies the overlay and advances its revision in this transaction.
        let previous = if row.replacing {
            let saved=sqlx::query!("UPDATE ferrex.catalog_review_sources SET input_kind=$4,evidence=$5
                WHERE library_id=$1 AND item_id=$2 AND revision=$3",library.0,target.item.0,
                version,row.input_kind,row.evidence).execute(&mut *conn).await?;
            if saved.rows_affected() != 1 {
                return Err(conflict());
            }
            Some(Previous {
                id: AssetId(asset),
                root: root.into(),
                relative: file.into(),
                observed: stamp,
                facts: None,
                available: true,
                item: Some(target.item),
                curated: false,
                arrival: false,
                confirming: false,
                pending: false,
                metadata_key: None,
            })
        } else {
            None
        };
        let local = LocalItem {
            kind: ItemKind::from_code(&row.input_kind).ok_or_else(invalid)?,
            fields: serde_json::from_value(row.evidence)?,
            sidecars: row.dependencies.into_iter().map(PathBuf::from).collect(),
            metadata_invalid: false,
            artwork,
            release_revision: Some(row.metadata_revision),
        };
        let content =
            Content::from_code(row.content.as_deref().ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
        match Self::publish_local(
            conn,
            library,
            AssetId(asset),
            LibraryFamily::MixedVideo,
            content,
            local,
            previous.as_ref(),
            Decision::Reviewed(target.item, version),
        )
        .await?
        {
            Publication::Published => Ok(()),
            _ => Err(conflict()),
        }
    }
}

/// A rescan can enrich an approved release. Reassigning it to another
/// title, episode, cut or set of file intervals requires a new decision.
/// Keep the published version readable until that decision is made.
pub(super) async fn reassigned(
    tx: &mut PgConnection,
    target: ItemRef,
    asset: AssetId,
    kind: ItemKind,
    fields: &LocalFields,
) -> Result<bool> {
    let row = sqlx::query!(
        "SELECT input_kind,evidence FROM ferrex.catalog_review_sources
           WHERE library_id=$1 AND item_id=$2",
        target.library.0,
        target.item.0
    )
    .fetch_optional(&mut *tx)
    .await?;
    let changed = if let Some(row) = row {
        row.input_kind != kind.code()
            || assignment(&row.evidence)
                != assignment(&serde_json::to_value(fields)?)
    } else {
        false
    };
    if !changed {
        sqlx::query!(
            "WITH removed AS (DELETE FROM ferrex.catalog_anime_proposals
                WHERE library_id=$1 AND asset_id=$2 AND item_id=$3 AND replacing RETURNING item_id)
             UPDATE ferrex.catalog_review_sources r SET revision=r.revision+1 FROM removed p
              WHERE r.library_id=$1 AND r.item_id=p.item_id",target.library.0,asset.0,target.item.0
        ).execute(tx).await?;
    }
    Ok(changed)
}

fn assignment(fields: &serde_json::Value) -> serde_json::Value {
    let tag = &fields["notes"]["anime"];
    // In particular, aliases, subtitle labels, theme markers and descriptive
    // credits are not evidence of a new identity.
    serde_json::json!([
        fields["title"],
        fields["episodes"],
        fields["references"],
        tag["series"],
        tag["season"],
        tag["episode"],
        tag["absolute"],
        tag["series_key"],
        tag["episode_key"],
        tag["year"],
        tag["version"],
        tag["cut"],
        tag["timeline"]
    ])
}

#[test]
fn catalog_review_assignment_distinguishes_renumbering_from_labels() {
    let old = serde_json::json!({"title":"Harbor","notes":{"anime":{"series":"H","season":1,"episode":"13"}}});
    let mut new = old.clone();
    new["notes"]["anime"]["aliases"] = serde_json::json!(["港"]);
    new["notes"]["markers"] = serde_json::json!([{"kind":"ending"}]);
    assert_eq!(assignment(&old), assignment(&new));
    for (name, value) in [
        ("series", "Other"),
        ("episode", "14"),
        ("cut", "Recut"),
        ("episode_key", "tmdb:episode:12"),
    ] {
        let mut changed = new.clone();
        changed["notes"]["anime"][name] = serde_json::json!(value);
        assert_ne!(assignment(&old), assignment(&changed));
    }
    new["references"] = serde_json::json!(["episode tmdb 41"]);
    assert_ne!(assignment(&old), assignment(&new));
}
