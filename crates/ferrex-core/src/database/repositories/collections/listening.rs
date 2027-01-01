//! Listening preferences share the collection lock and revision. A preview
//! covers the full eligible sequence, even if a client only reads one page.
use super::*;
use crate::{
    api::types::collections::*, application::lab_selection::canonical_hash,
    domain::content_access::AuthorizedCorpus,
};
use ferrex_model::LibraryId;

fn changed() -> MediaError {
    MediaError::Conflict("collection_listening_changed".into())
}
fn missing() -> MediaError {
    MediaError::NotFound("Listening options".into())
}

impl PostgresCollectionRepository {
    pub async fn listening(
        &self,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
        action: CollectionListeningAction,
        bridge: bool,
    ) -> Result<ListeningPreview> {
        authoring::bounded(
            self.listening_transaction(corpus, id, action, bridge),
        )
        .await
    }

    async fn listening_transaction(
        &self,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
        action: CollectionListeningAction,
        bridge: bool,
    ) -> Result<ListeningPreview> {
        let account = corpus.account_id();
        let mut tx = self.authoring_tx().await?;
        Self::authoring_fence_on(&mut tx, account).await?;
        let current = channel_source::corpus_on(&mut tx, account).await?;
        if browse_query::authority(&current) != browse_query::authority(corpus)
        {
            return Err(changed());
        }
        let head = sqlx::query_file!(
            "src/database/repositories/collections/listening/owner.sql",
            id.0,
            account
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(missing)?;
        if head
            .library_id
            .is_some_and(|source| !corpus.permits_library(LibraryId(source)))
        {
            return Err(missing());
        }
        let allowed = corpus
            .library_ids()
            .iter()
            .filter(|l| head.library_id.is_none_or(|id| id == l.0))
            .map(|l| l.0)
            .collect::<Vec<_>>();
        let mut revision =
            u64::try_from(head.revision).map_err(|_| missing())?;
        let entries = usize::try_from(head.entries).map_err(|_| changed())?;
        let (library, offset) = match &action {
            CollectionListeningAction::Page {
                library, offset, ..
            } if *offset <= ORDERED_COLLECTION_LIMIT => {
                (Some(library.0), *offset)
            }
            CollectionListeningAction::Page { .. } => return Err(changed()),
            _ => (None, 0),
        };
        let rows = sqlx::query_file!(
            "src/database/repositories/collections/listening/preview.sql",
            id.0,
            &allowed,
            &head.enabled,
            library,
            offset as i64,
            LISTENING_SAMPLE as i64
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut signatures = Vec::new();
        let mut projections = Vec::new();
        for row in rows {
            let at = if Some(row.library) == library {
                offset
            } else {
                0
            };
            if row.tracks > ORDERED_COLLECTION_LIMIT as i64 {
                return Err(MediaError::InvalidMedia(
                    "collection_audio_limit".into(),
                ));
            }
            signatures.push((row.library, canonical_hash(&row.members)?));
            projections.push(ListeningProjection {
                library: LibraryId(row.library),
                name: row.name,
                enabled: head.enabled.contains(&row.library),
                tracks: row.tracks as usize,
                included: row.included as usize,
                offset: at,
                titles: row.titles,
            });
        }
        let public = head.visibility == "public";
        let stamp =
            |v: u64| canonical_hash(&(account, id, v, bridge, &signatures));
        let mut record_listens = head.history;
        let digest = stamp(revision)?;
        match &action {
            CollectionListeningAction::Inspect => {}
            CollectionListeningAction::Page {
                revision: expected,
                digest: hash,
                library,
                ..
            } => {
                if digest != *hash
                    || revision != *expected
                    || !projections
                        .iter()
                        .any(|p| p.library == *library && offset < p.tracks)
                {
                    return Err(changed());
                }
            }
            CollectionListeningAction::Update {
                operation_id,
                revision: expected,
                digest: hash,
                record_listens: record,
                libraries,
            } => {
                let payload = canonical_hash(&(id, &action))?;
                if operation_id.is_nil() {
                    return Err(changed());
                }
                if head.change == Some(*operation_id) {
                    if head.digest.as_deref() != Some(payload.as_str())
                        || expected.checked_add(1) != Some(revision)
                    {
                        return Err(changed());
                    }
                } else {
                    if digest != *hash
                        || revision != *expected
                        || libraries.len() > projections.len()
                    {
                        return Err(changed());
                    }
                    let mut chosen =
                        libraries.iter().map(|l| l.0).collect::<Vec<_>>();
                    chosen.sort_unstable();
                    chosen.dedup();
                    if chosen.len() != libraries.len()
                        || !chosen.is_empty() && !public
                        || chosen.iter().any(|id| {
                            !projections.iter().any(|p| {
                                p.library.0 == *id
                                    && (p.enabled || bridge && p.tracks > 0)
                            })
                        })
                    {
                        return Err(changed());
                    }
                    let updated=sqlx::query_scalar!(
                        "UPDATE ferrex.collection_definitions SET revision=revision+1,
                           etag=concat('collection:',id::text,':v',revision+1),updated_at=now()
                         WHERE id=$1 AND revision=$2 RETURNING revision",
                        id.0,head.revision
                    ).fetch_one(&mut *tx).await?;
                    sqlx::query!("INSERT INTO ferrex.collection_listening(collection_id,record_listens,libraries,last_change,last_digest)
                            VALUES($1,$2,$3,$4,$5)
                            ON CONFLICT(collection_id) DO UPDATE SET record_listens=excluded.record_listens,
                            libraries=excluded.libraries,last_change=excluded.last_change,last_digest=excluded.last_digest",
                            id.0,*record,&chosen,*operation_id,payload).execute(&mut *tx).await?;
                    revision = u64::try_from(updated).map_err(|_| changed())?;
                    record_listens = *record;
                    for row in &mut projections {
                        row.enabled = chosen.contains(&row.library.0);
                    }
                }
            }
        }
        let answer = ListeningPreview {
            collection_id: id,
            title: head.title,
            revision,
            public,
            record_listens,
            bridge,
            entries,
            digest: stamp(revision)?,
            projections,
        };
        if !answer.valid(id) {
            return Err(changed());
        }
        tx.commit().await?;
        Ok(answer)
    }
}

pub(crate) async fn describe(
    tx: &mut sqlx::PgConnection,
    entries: &mut [OrderedCollectionEntry],
) -> Result<()> {
    let mut shelves = Vec::new();
    let mut items = Vec::new();
    let mut occurrences = Vec::new();
    for entry in entries.iter() {
        if entry.available
            && entry
                .catalog_kind
                .as_deref()
                .is_some_and(|k| k.starts_with("music."))
            && let Some(CollectionTarget::Catalog { target }) = entry.target
        {
            shelves.push(target.library.0);
            items.push(target.item.0);
            occurrences.push(entry.id);
        }
    }
    if items.is_empty() {
        return Ok(());
    }
    let data = sqlx::query_file!(
        "src/database/repositories/collections/listening/music.sql",
        &shelves,
        &items,
        &occurrences
    )
    .fetch_all(tx)
    .await?;
    let mut by_id = data
        .into_iter()
        .map(|row| {
            (
                row.occurrence,
                CollectionMusic {
                    revision: row.revision,
                    cover_revision: row.cover,
                    artist: row.artist.filter(|v| !v.trim().is_empty()),
                    album: row.album.filter(|v| !v.trim().is_empty()),
                    duration_ms: row
                        .tag_ms
                        .as_deref()
                        .and_then(|v| v.parse::<u64>().ok())
                        .or_else(|| {
                            row.duration_ms.and_then(|v| u64::try_from(v).ok())
                        })
                        .filter(|v| *v > 0),
                },
            )
        })
        .collect::<std::collections::HashMap<_, _>>();
    for entry in entries {
        entry.music = by_id.remove(&entry.id);
    }
    Ok(())
}
