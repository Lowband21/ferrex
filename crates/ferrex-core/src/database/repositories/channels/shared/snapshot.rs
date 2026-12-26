//! Project only the current and next selections. Neither a guide read nor a
//! Home refresh should load a rotation's cursors or schedule a new turn.
use super::*;

#[derive(Clone, Copy)]
pub(in super::super) struct SharedSnapshot {
    pub(in super::super) occurrence: Option<Uuid>,
    pub(in super::super) current: Option<Selection>,
    pub(in super::super) next: Option<Selection>,
    pub(in super::super) position_ms: u64,
}

impl SharedSnapshot {
    pub(in super::super) fn bookmark(
        self,
        programmes: &HashMap<MediaID, (CanonicalMediaKey, String)>,
    ) -> Option<ChannelBookmark> {
        let item = self.current?;
        let (key, title) = programmes.get(&item.media)?;
        if item.identity.is_some_and(|expected| expected != *key) {
            return None;
        }
        Some(ChannelBookmark {
            title: title.clone(),
            position_ms: self.position_ms,
        })
    }
}

/// Use the caller's transaction for both audience and catalogue authorization.
/// Each projected media id must still pass programme_identities_on before it
/// leaves the repository.
pub(in super::super) async fn snapshot_on(
    tx: &mut Transaction<'_, Postgres>,
    viewer: Uuid,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, SharedSnapshot>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let records = sqlx::query!(
        r#"SELECT c.id, c.shared_position_ms,
                  (c.shared_run->>'occurrence')::uuid AS "occurrence?",
                  c.shared_run->'items'->((c.shared_run->>'index')::int) AS "current_item?",
                  c.shared_run->'items'->((c.shared_run->>'index')::int + 1) AS "next_item?"
           FROM channels c
           WHERE c.published_by IS NULL AND c.shared_progress AND c.id=ANY($2)
             AND EXISTS (SELECT 1 FROM readable_channels v WHERE v.id=c.id AND v.owner_id=$1)"#,
        viewer, ids
    ).fetch_all(&mut **tx).await?;
    let mut snapshots = HashMap::with_capacity(records.len());
    for r in records {
        snapshots.insert(
            r.id,
            SharedSnapshot {
                occurrence: r.occurrence,
                current: r
                    .current_item
                    .map(serde_json::from_value)
                    .transpose()?,
                next: r.next_item.map(serde_json::from_value).transpose()?,
                position_ms: r.shared_position_ms as u64,
            },
        );
    }
    Ok(snapshots)
}
