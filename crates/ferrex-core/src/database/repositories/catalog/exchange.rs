//! Import one user's own portable listening history. Matching and preview
//! use the same authorized inventory and a fresh snapshot at confirmation.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use uuid::Uuid;

mod planning;
mod writing;

struct Track {
    id: Uuid,
    revision: i64,
    facts: ListeningRecord,
}

#[derive(Serialize, Deserialize)]
struct Change {
    id: Uuid,
    old_favorite: bool,
    old_rating: u8,
    favorite: bool,
    rating: u8,
    added: u32,
    revision: i64,
    preferences: bool,
}

struct Plan {
    summary: ImportSummary,
    changes: Vec<Change>,
    lists: Vec<(String, Vec<Uuid>)>,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    changes: Vec<Change>,
    lists: Vec<Uuid>,
}

impl PostgresCatalogRepository {
    pub async fn listening_transfer(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        action: ListeningAction,
    ) -> Result<ListeningResult> {
        let account = corpus.account_id();
        let mut tx = self.authorized(corpus, library).await?;
        let (_, family) = Self::snapshot_on(&mut tx, library).await?;
        if family != LibraryFamily::Music {
            return Err(missing());
        }
        let id = library.0;
        let result = match action {
            ListeningAction::ListenBrainz { .. } => return Err(invalid()),
            ListeningAction::Latest => {
                let prior = sqlx::query_scalar!(
                    "SELECT summary FROM ferrex.catalog_listening_transfers
                     WHERE account_id=$1 AND library_id=$2 AND undo IS NOT NULL",
                    account, id
                ).fetch_optional(&mut *tx).await?;
                ListeningResult::Latest {
                    summary: prior.map(serde_json::from_value).transpose()?,
                }
            }
            ListeningAction::Undo { snapshot } => {
                writing::undo(&mut tx, account, id, snapshot).await?;
                ListeningResult::Undone { snapshot }
            }
            ListeningAction::Export => export(&mut tx, account, id).await?,
            action @ (ListeningAction::Preview { .. }
            | ListeningAction::Import { .. }) => {
                let (archive, confirmed) = match action {
                    ListeningAction::Preview { archive } => (archive, None),
                    ListeningAction::Import { archive, check } => {
                        (archive, Some(check))
                    }
                    _ => unreachable!(),
                };
                if !archive.valid() {
                    return Err(invalid());
                }
                let input_hash =
                    Sha256::digest(serde_json::to_vec(&archive)?).to_vec();
                let previous = sqlx::query!(
                    r#"SELECT summary,input_hash,reversed_at,undo IS NOT NULL AS "latest!" FROM ferrex.catalog_listening_transfers
                     WHERE account_id=$1 AND library_id=$2 AND snapshot=$3"#,
                    account, id, archive.snapshot,
                ).fetch_optional(&mut *tx).await?;
                if let Some(row) = previous {
                    if row.input_hash != input_hash || row.reversed_at.is_some()
                    {
                        return Err(conflict());
                    }
                    let summary: ImportSummary =
                        serde_json::from_value(row.summary)?;
                    if confirmed.as_ref().is_some_and(|v| v != &summary.check) {
                        return Err(conflict());
                    }
                    ListeningResult::Imported {
                        summary,
                        repeated: true,
                        latest: row.latest,
                    }
                } else {
                    let local = tracks(&mut tx, account, id).await?;
                    let plan = planning::plan(&archive, &local)?;
                    if let Some(check) = confirmed {
                        if check != plan.summary.check
                            || (plan.changes.is_empty()
                                && plan.lists.is_empty())
                        {
                            return Err(conflict());
                        }
                        let summary = writing::apply(
                            &mut tx, account, id, plan, input_hash,
                        )
                        .await?;
                        ListeningResult::Imported {
                            summary,
                            repeated: false,
                            latest: true,
                        }
                    } else {
                        ListeningResult::Preview {
                            summary: plan.summary,
                        }
                    }
                }
            }
        };
        tx.commit().await?;
        Ok(result)
    }
}

async fn tracks(
    tx: &mut PgConnection,
    account: Uuid,
    library: Uuid,
) -> Result<Vec<Track>> {
    let rows = sqlx::query!(
        r#"SELECT a.id AS "id!", i.title, s.relative_path,
                  n.notes #>> '{music,release_track_id}' AS track_mbid,
                  n.notes #>> '{music,recording_id}' AS recording_mbid,
                  n.notes #>> '{music,release_id}' AS album_mbid,
                  n.notes #>> '{music,artists,0}' AS artist,
                  n.notes #>> '{music,album}' AS album,
                  n.notes #>> '{music,disc}' AS disc,
                  n.notes #>> '{music,track}' AS track,
                  coalesce(v.favorite,false) AS "favorite!",coalesce(v.rating,0) AS "rating!",
                  coalesce(v.plays,0) AS "plays!",coalesce(v.edit_revision,0) AS "revision!"
           FROM ferrex.catalog_music_audio a
           JOIN ferrex.catalog_items i ON i.library_id=a.library_id AND i.id=a.id
           JOIN ferrex.catalog_assets s ON s.library_id=a.library_id AND s.id=a.asset_id
           LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=a.library_id AND n.item_id=a.id
           LEFT JOIN ferrex.catalog_viewers v ON v.library_id=a.library_id AND v.item_id=a.id AND v.account_id=$1
           WHERE a.library_id=$2 ORDER BY a.id LIMIT $3"#,
        account, library, (ARCHIVE_TRACKS + 1) as i64,
    ).fetch_all(&mut *tx).await?;
    if rows.len() > ARCHIVE_TRACKS {
        return Err(invalid());
    }
    let mut local = Vec::with_capacity(rows.len());
    for row in rows {
        let id = row.id;
        local.push(Track {
            id,
            revision: row.revision,
            facts: ListeningRecord {
                release_track_id: row.track_mbid.and_then(|v| v.parse().ok()),
                recording_id: row.recording_mbid.and_then(|v| v.parse().ok()),
                release_id: row.album_mbid.and_then(|v| v.parse().ok()),
                path: Some(row.relative_path),
                title: row.title,
                artist: row.artist.unwrap_or_default(),
                album: row.album.unwrap_or_default(),
                disc: row.disc.and_then(|s| s.parse().ok()),
                track: row.track.and_then(|s| s.parse().ok()),
                favorite: row.favorite,
                rating: row.rating as u8,
                plays: u32::try_from(row.plays).map_err(|_| invalid())?,
            },
        });
    }
    Ok(local)
}

async fn export(
    tx: &mut PgConnection,
    account: Uuid,
    library: Uuid,
) -> Result<ListeningResult> {
    let local = tracks(tx, account, library).await?;
    let mut indexes = HashMap::new();
    let mut recordings = Vec::with_capacity(local.len());
    for track in local {
        indexes.insert(track.id, recordings.len() as u32);
        recordings.push(ListeningRecord {
            path: None,
            ..track.facts
        });
    }
    let rows = sqlx::query!(
        r#"SELECT p.name,p.rule IS NULL AS "manual!",
                  array(SELECT e.item_id FROM ferrex.catalog_playlist_entries e
                         WHERE e.library_id=p.library_id AND e.playlist_id=p.id ORDER BY e.position
                         LIMIT 32769) AS "entries!"
           FROM ferrex.catalog_playlists p
           WHERE p.library_id=$1 AND p.owner_id=$2 AND p.missing_since IS NULL
           ORDER BY p.id LIMIT $3"#, library,account,(ARCHIVE_LISTS + 1) as i64
    ).fetch_all(&mut *tx).await?;
    if rows.len() > ARCHIVE_LISTS {
        return Err(invalid());
    }
    let mut lists = Vec::new();
    let total = rows.len();
    for row in rows {
        if !row.manual || row.entries.is_empty() {
            continue;
        }
        if let Some(entries) = row
            .entries
            .iter()
            .map(|i| indexes.get(i).copied())
            .collect::<Option<Vec<_>>>()
        {
            lists.push(ListeningList {
                name: row.name,
                entries,
            });
        }
    }
    let omitted_lists = (total - lists.len()) as u32;
    let archive = ListeningArchive {
        format: 1,
        source: "Ferrex".to_owned(),
        snapshot: Uuid::new_v4(),
        recordings,
        lists,
    };
    if !archive.valid() || serde_json::to_vec(&archive)?.len() > ARCHIVE_BYTES {
        return Err(invalid());
    }
    Ok(ListeningResult::Export {
        archive,
        omitted_lists,
    })
}
