//! All rows in a transfer commit together. Retry identities and the contents
//! of the previous edit are kept separately from actual play observations.
use super::*;

pub(super) async fn apply(
    tx: &mut PgConnection,
    account: Uuid,
    library: Uuid,
    plan: Plan,
    input_hash: Vec<u8>,
) -> Result<ImportSummary> {
    let Plan {
        summary,
        changes,
        lists,
    } = plan;
    let delta = serde_json::to_value(&changes)?;
    let affected = sqlx::query!(
        "INSERT INTO ferrex.catalog_viewers AS v
          (account_id, library_id, item_id, edit_revision, favorite, rating, plays)
         SELECT $1,$2,x.id,x.preferences::integer,x.favorite,x.rating,x.added
          FROM jsonb_to_recordset($3) AS x(
            id uuid, preferences boolean, favorite boolean, rating smallint, added bigint)
         ORDER BY x.id
         ON CONFLICT(account_id,library_id,item_id) DO UPDATE SET
             edit_revision=v.edit_revision+excluded.edit_revision,
             favorite=excluded.favorite, rating=excluded.rating, plays=v.plays+excluded.plays",
        account, library, delta,
    ).execute(&mut *tx).await?.rows_affected();
    if affected as usize != changes.len() {
        return Err(conflict());
    }

    let mut created = Vec::with_capacity(lists.len());
    for (name, items) in lists {
        let id = sqlx::query_scalar!(
            "INSERT INTO ferrex.catalog_playlists(library_id,owner_id,name)
             VALUES($1,$2,$3) RETURNING id",
            library,
            account,
            name
        )
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_playlist_entries(library_id,playlist_id,item_id,position)
             SELECT $1,$2,entry,(n-1)::integer FROM unnest($3::uuid[]) WITH ORDINALITY AS t(entry,n)",
            library, id, &items,
        ).execute(&mut *tx).await?;
        created.push(id);
    }
    sqlx::query!(
        "UPDATE ferrex.catalog_listening_transfers SET undo=NULL
         WHERE account_id=$1 AND library_id=$2 AND undo IS NOT NULL",
        account,
        library
    )
    .execute(&mut *tx)
    .await?;
    let receipt = serde_json::to_value(Receipt {
        changes,
        lists: created,
    })?;
    let report = serde_json::to_value(&summary)?;
    sqlx::query!(
        "INSERT INTO ferrex.catalog_listening_transfers(account_id,library_id,snapshot,summary,undo,input_hash)
         VALUES($1,$2,$3,$4,$5,$6)", account, library, summary.snapshot, report, receipt, input_hash
    ).execute(&mut *tx).await?;
    Ok(summary)
}

pub(super) async fn undo(
    tx: &mut PgConnection,
    account: Uuid,
    library: Uuid,
    snapshot: Uuid,
) -> Result<()> {
    let prior = sqlx::query!(
        "SELECT undo,reversed_at FROM ferrex.catalog_listening_transfers
         WHERE account_id=$1 AND library_id=$2 AND snapshot=$3 FOR UPDATE",
        account,
        library,
        snapshot,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(missing)?;
    if prior.reversed_at.is_some() {
        return Ok(());
    }
    let receipt: Receipt =
        serde_json::from_value(prior.undo.ok_or_else(conflict)?)?;
    let delta = serde_json::to_value(&receipt.changes)?;
    // Later listens stay counted. A later edit wins over an imported rating.
    let affected = sqlx::query!(
        "UPDATE ferrex.catalog_viewers AS v SET
           plays=v.plays-x.added,
           favorite=CASE WHEN x.preferences AND v.edit_revision=x.revision+1
                         THEN x.old_favorite ELSE v.favorite END,
           rating=CASE WHEN x.preferences AND v.edit_revision=x.revision+1
                       THEN x.old_rating ELSE v.rating END,
           edit_revision=v.edit_revision+
             CASE WHEN x.preferences AND v.edit_revision=x.revision+1 THEN 1 ELSE 0 END
           FROM jsonb_to_recordset($3) AS x(
             id uuid,preferences boolean,old_favorite boolean,old_rating smallint,
             added bigint,revision bigint)
         WHERE v.account_id=$1 AND v.library_id=$2 AND v.item_id=x.id AND v.plays>=x.added",
        account, library, delta,
    ).execute(&mut *tx).await?.rows_affected();
    if affected as usize != receipt.changes.len() {
        return Err(conflict());
    }
    // A playlist someone has since worked on now belongs to them. Never
    // delete it as a side effect of rolling back listening preferences.
    sqlx::query!(
        "DELETE FROM ferrex.catalog_playlists WHERE owner_id=$1 AND library_id=$2
             AND id=ANY($3::uuid[]) AND revision=1",account,library,&receipt.lists,
    ).execute(&mut *tx).await?;
    sqlx::query!(
        "UPDATE ferrex.catalog_listening_transfers
         SET reversed_at=clock_timestamp(),undo=NULL
         WHERE account_id=$1 AND library_id=$2 AND snapshot=$3",
        account,
        library,
        snapshot,
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}
