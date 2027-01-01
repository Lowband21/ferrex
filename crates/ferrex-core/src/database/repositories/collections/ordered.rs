//! One revision and one lock for the manual projection and its extra occurrences.
//!
//! Compatibility and cutover
//!
//! * Manual videos keep the original keys and attribution. Membership writes
//!   share the definition lock. Extra occurrences fence partial video editors.
//! * The station repository writes existing manual playlists in place.
//!   Its revision, owner and projection checks cover both editors. Rules,
//!   visibility, audience, imports and exports keep their existing writers.
//! * Before changing a writer, run the ordered_collections contract tests on
//!   a migrated disposable database. For each visible original ID, compare
//!   every page at the original revision with the ordered projection. Check
//!   exact entry and item IDs, publisher rule order, audience, audio export,
//!   station, group runs and saved places. Abort on a collision, mismatch,
//!   partial page, access change or concurrent revision. Never repair a
//!   difference by overwriting the source. No cutover runs on startup.
use super::{
    PostgresCollectionRepository as Repository,
    atomic_edits::edit_error as conflict, authoring::bounded,
    browse_query::authority, channel_source,
};
use crate::{
    api::types::{
        catalog::{ItemId, ItemRef, LibraryFamily, PlaylistAccess, Summary},
        collections::*,
    },
    application::lab_selection::canonical_hash,
    database::repositories::catalog::{
        CatalogFeatures, PostgresCatalogRepository,
    },
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
};
use ferrex_model::{LibraryId, MediaID};
use sqlx::PgConnection;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

mod cards;

fn missing() -> MediaError {
    MediaError::NotFound("Collection or target unavailable".into())
}

struct Header {
    shared_source: bool,
    playlist: Option<LibraryPlaylist>,
    record_listens: bool,
    title: String,
    revision: u64,
    owner: bool,
    policy: CollectionDuplicatePolicy,
    scope: CollectionMediaScope,
    library: Option<Uuid>,
    generated: bool,
    access: Option<PlaylistAccess>,
}

async fn header(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    id: CollectionId,
) -> Result<Header> {
    let account = corpus.account_id();
    let row=sqlx::query!(r#"SELECT c.title,c.revision,c.media_scope,c.library_id,
            c.duplicate_policy::text AS "policy!", c.owner_user_id=$2 AS "owner!",
            c.visibility IN ('shared','public') AS "shared!",
            coalesce((SELECT p.record_listens FROM ferrex.collection_listening p WHERE p.collection_id=c.id),true) AS "history!",
            (c.kind='dynamic_rule' OR c.definition_engine<>'legacy' OR
             EXISTS(SELECT FROM live_collection_heads WHERE collection_id=c.id)) AS "generated!"
        FROM collection_definitions c WHERE c.id=$1 AND c.owner_type='user'
        AND c.visibility<>'system' AND c.deleted_at IS NULL AND c.archived_at IS NULL
        AND (c.kind='dynamic_rule' OR (c.kind='manual' AND c.source='manual'))
        AND collection_visible_to(c,$2)
        AND NOT EXISTS (SELECT FROM ferrex.catalog_playlists WHERE id=c.id)
        FOR SHARE OF c"#,id.0,account).fetch_optional(tx).await?.ok_or_else(missing)?;
    if row
        .library_id
        .is_some_and(|l| !corpus.permits_library(LibraryId(l)))
    {
        return Err(missing());
    }
    Ok(Header {
        playlist: None,
        title: row.title,
        revision: row.revision.try_into().map_err(|_| missing())?,
        owner: row.owner,
        shared_source: row.shared,
        scope: serde_json::from_value(row.media_scope)?,
        library: row.library_id,
        policy: Repository::decode_duplicate_policy(&row.policy)?,
        generated: row.generated,
        record_listens: row.history,
        access: None,
    })
}

impl Header {
    fn permits(&self, t: CollectionTarget) -> bool {
        if self.library.is_some_and(|id| id != t.library().0) {
            return false;
        }
        self.scope.allows_target(t)
    }
}

#[derive(Clone, Copy, serde::Serialize)]
struct Row {
    id: Uuid,
    target: Option<CollectionTarget>,
    native: bool,
}

async fn rows(tx: &mut PgConnection, id: CollectionId) -> Result<Vec<Row>> {
    let values=sqlx::query!(r#"SELECT e.id AS "id!", e.kind AS "kind!",e.target_id AS "item!",
            e.library_id IS NULL AS "native!", coalesce(e.library_id,v.library_id) AS "library?"
        FROM ferrex.ordered_collection_entries e
        LEFT JOIN content_media_libraries v ON e.library_id IS NULL
            AND v.kind=e.kind AND v.id=e.target_id
        WHERE e.collection_id=$1 ORDER BY e.position_key,e.id LIMIT $2"#,
        id.0,ORDERED_COLLECTION_LIMIT as i64+1).fetch_all(tx).await?;
    let mut seen = HashSet::new();
    if values.len() > ORDERED_COLLECTION_LIMIT
        || values.iter().any(|v| !seen.insert(v.id))
    {
        return Err(conflict("collection_order_incomplete"));
    }
    values
        .into_iter()
        .map(|v| {
            let target = match v.library.map(LibraryId) {
                None => None,
                Some(library) if v.kind == "catalog" => {
                    Some(CollectionTarget::Catalog {
                        target: ItemRef {
                            library,
                            item: ItemId(v.item),
                        },
                    })
                }
                Some(library) => Some(CollectionTarget::Video {
                    library,
                    media_id: channel_source::media_id(&v.kind, v.item)?,
                }),
            };
            Ok(Row {
                id: v.id,
                target,
                native: v.native,
            })
        })
        .collect()
}

struct Label {
    title: String,
    available: bool,
    catalog_kind: Option<String>,
}

/// Batch authorization and labels. Never trust a client title, a stale title
/// snapshot or an item UUID without its library.
async fn resolve(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    features: CatalogFeatures,
    targets: Vec<CollectionTarget>,
) -> Result<HashMap<CollectionTarget, Label>> {
    let mut ids = vec![];
    let mut libraries = vec![];
    let mut items = vec![];
    for t in targets.into_iter().collect::<HashSet<_>>() {
        if !corpus.permits_library(t.library()) {
            continue;
        }
        match t {
            CollectionTarget::Video { media_id, .. } => {
                ids.push(*media_id.as_uuid())
            }
            CollectionTarget::Catalog { target } => {
                libraries.push(target.library.0);
                items.push(target.item.0);
            }
        }
    }
    let mut out = HashMap::new();
    if !ids.is_empty() {
        for v in channel_source::media_on(tx, corpus, &ids).await? {
            out.insert(
                CollectionTarget::Video {
                    library: v.library_id,
                    media_id: v.media_id,
                },
                Label {
                    title: v.title,
                    available: v.available
                        || matches!(v.media_id, MediaID::Season(_)),
                    catalog_kind: None,
                },
            );
        }
    }
    if items.is_empty() {
        return Ok(out);
    }
    let values=sqlx::query!(r#"WITH wanted AS (SELECT DISTINCT * FROM unnest($1::uuid[],$2::uuid[]) k(lib,item))
        SELECT e.library_id AS "library!",e.id AS "item!",e.kind AS "kind!",e.title AS "title!",
          e.revision AS "revision!",e.available AS "available!",l.library_type AS "family!"
        FROM wanted w JOIN ferrex.catalog_entries e ON e.library_id=w.lib AND e.id=w.item
        JOIN ferrex.libraries l ON l.id=w.lib AND l.enabled
        WHERE ferrex.content_account_can_read_library($3,w.lib)"#,&libraries,&items,corpus.account_id()).fetch_all(&mut *tx).await?;
    let mut summaries = values
        .into_iter()
        .filter(|v| {
            LibraryFamily::from_code(&v.family)
                .is_some_and(|family| features.permits(family))
        })
        .map(|v| Summary {
            target: ItemRef {
                library: LibraryId(v.library),
                item: ItemId(v.item),
            },
            kind: v.kind,
            title: v.title,
            revision: v.revision,
            available: v.available,
            cover_revision: None,
            byline: None,
            gap_from: None,
        })
        .collect::<Vec<_>>();
    PostgresCatalogRepository::hide_titles_on(
        tx,
        corpus.account_id(),
        &mut summaries,
    )
    .await?;
    for s in summaries {
        out.insert(
            CollectionTarget::Catalog { target: s.target },
            Label {
                title: s.title,
                available: s.available,
                catalog_kind: Some(s.kind),
            },
        );
    }
    Ok(out)
}

fn observation(
    corpus: &AuthorizedCorpus,
    id: CollectionId,
    head: &Header,
    rows: &[Row],
) -> Result<String> {
    canonical_hash(&(
        authority(corpus),
        corpus.account_id(),
        id,
        head.revision,
        rows,
    ))
}

mod home;

impl Repository {
    async fn source_on(
        &self,
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        features: CatalogFeatures,
        id: CollectionId,
    ) -> Result<(Header, Vec<Row>)> {
        match header(tx, corpus, id).await {
            Err(MediaError::NotFound(_)) => {
                playlist(tx, corpus, features, id, true).await
            }
            Err(error) => Err(error),
            Ok(head) => {
                let entries = if head.generated
                    && let Some(items) = super::album_source::targets_on(
                        tx, corpus, id, features,
                    )
                    .await?
                {
                    items
                        .into_iter()
                        .map(|target| Row {
                            id: target.item.0,
                            target: Some(CollectionTarget::Catalog { target }),
                            native: false,
                        })
                        .collect()
                } else if head.generated {
                    let source = self.channel_source_on(tx, corpus, id).await?;
                    let ids = source
                        .members
                        .iter()
                        .map(|m| *m.media_id.as_uuid())
                        .collect::<Vec<_>>();
                    let media = channel_source::media_on(tx, corpus, &ids)
                        .await?
                        .into_iter()
                        .map(|m| (m.media_id, m.library_id))
                        .collect::<HashMap<_, _>>();
                    source
                        .members
                        .into_iter()
                        .map(|m| Row {
                            id: *m.media_id.as_uuid(),
                            native: true,
                            target: media.get(&m.media_id).map(|library| {
                                CollectionTarget::Video {
                                    library: *library,
                                    media_id: m.media_id,
                                }
                            }),
                        })
                        .collect()
                } else {
                    rows(tx, id).await?
                };
                Ok((head, entries))
            }
        }
    }

    /// A new launch binds the reviewed revision. A running snapshot may
    /// recheck the current audience and history policy without reordering
    /// the run or evaluating a smart source again.
    pub async fn ordered_record_history(
        &self,
        account: Uuid,
        id: CollectionId,
        expected_revision: Option<u64>,
        features: CatalogFeatures,
    ) -> Result<bool> {
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let result = Self::ordered_record_history_on(
                &mut tx,
                account,
                id,
                expected_revision,
                features,
            )
            .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    pub(crate) async fn ordered_record_history_on(
        tx: &mut PgConnection,
        account: Uuid,
        id: CollectionId,
        expected_revision: Option<u64>,
        features: CatalogFeatures,
    ) -> Result<bool> {
        Ok(Self::ordered_source_on(
            tx,
            account,
            id,
            expected_revision,
            features,
        )
        .await?
        .0)
    }

    pub(crate) async fn ordered_source_on(
        tx: &mut PgConnection,
        account: Uuid,
        id: CollectionId,
        expected_revision: Option<u64>,
        features: CatalogFeatures,
    ) -> Result<(bool, String)> {
        let corpus = channel_source::corpus_on(tx, account).await?;
        let head = match header(tx, &corpus, id).await {
            Err(MediaError::NotFound(_)) => {
                playlist(tx, &corpus, features, id, false).await?.0
            }
            result => result?,
        };
        if expected_revision.is_some_and(|v| v != head.revision) {
            return Err(conflict("collection_order_changed"));
        }
        Ok((head.record_listens, head.title))
    }

    pub async fn ordered_page(
        &self,
        account: Uuid,
        id: CollectionId,
        offset: usize,
        features: CatalogFeatures,
    ) -> Result<OrderedCollectionPage> {
        bounded(async {
            let mut tx = self.authoring_tx().await?;
            let result = self
                .ordered_page_on(&mut tx, account, id, offset, features)
                .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    pub(crate) async fn ordered_page_on(
        &self,
        tx: &mut PgConnection,
        account: Uuid,
        id: CollectionId,
        offset: usize,
        features: CatalogFeatures,
    ) -> Result<OrderedCollectionPage> {
        let corpus = channel_source::corpus_on(tx, account).await?;
        let (head, mut entries) =
            self.source_on(tx, &corpus, features, id).await?;
        // Only the owner may see an inaccessible slot. Shared orders
        // filter first, so counts and offsets cannot disclose private rows.
        let all = !head.owner;
        let targets = entries
            .iter()
            .skip(if all { 0 } else { offset })
            .take(if all { entries.len() } else { ORDERED_PAGE })
            .filter_map(|v| v.target)
            .collect();
        let labels = resolve(tx, &corpus, features, targets).await?;
        if all {
            entries
                .retain(|v| v.target.is_some_and(|t| labels.contains_key(&t)));
        }
        let total = entries.len();
        let requires_ordered = entries.iter().any(|entry| !entry.native);
        if offset > total || total > ORDERED_COLLECTION_LIMIT {
            return Err(conflict("collection_page_changed"));
        }
        let observation = observation(&corpus, id, &head, &entries)?;
        let mut entries = entries
            .into_iter()
            .skip(offset)
            .take(ORDERED_PAGE)
            .map(|row| {
                let label = row.target.and_then(|t| labels.get(&t));
                OrderedCollectionEntry {
                    music: None,
                    id: row.id,
                    catalog_kind: label.and_then(|v| v.catalog_kind.clone()),
                    target: row.target.filter(|_| label.is_some()),
                    title: label.map_or_else(
                        || "Unavailable".into(),
                        |v| v.title.clone(),
                    ),
                    available: label.is_some_and(|v| v.available),
                }
            })
            .collect::<Vec<_>>();
        super::listening::describe(tx, &mut entries).await?;
        Ok(OrderedCollectionPage {
            library_playlist: head.playlist,
            shared_source: head.shared_source,
            requires_ordered,
            access: head.access,
            record_listens: head.record_listens,
            collection_id: id,
            revision: head.revision,
            title: head.title,
            editable: head.owner && !head.generated,
            duplicate_policy: head.policy,
            entries,
            next: (offset + ORDERED_PAGE < total)
                .then_some(offset + ORDERED_PAGE),
            total,
            observation,
        })
    }

    pub(crate) async fn require_unique_members(
        tx: &mut PgConnection,
        id: CollectionId,
    ) -> Result<()> {
        if sqlx::query_scalar!(r#"SELECT EXISTS(SELECT FROM ferrex.collection_occurrences WHERE collection_id=$1) AS "mixed!""#,id.0).fetch_one(tx).await?{
            return Err(conflict("collection_ordered_editor_required"))
        }
        Ok(())
    }
}

impl Repository {
    pub async fn edit_ordered(
        &self,
        account: Uuid,
        id: CollectionId,
        request: EditOrderedCollection,
        features: CatalogFeatures,
    ) -> Result<OrderedCollectionReceipt> {
        use OrderedCollectionEdit::*;
        if request.operation_id.is_nil()
            || request.edits.is_empty()
            || request.edits.len() > ORDERED_BATCH
        {
            return Err(conflict("collection_order_invalid_edit"));
        }
        let mut targets = vec![];
        for edit in &request.edits {
            match edit {
                Save { target } => targets.push(*target),
                Append { targets: batch } if !batch.is_empty() => {
                    targets.extend_from_slice(batch)
                }
                Append { .. } => {
                    return Err(conflict("collection_order_empty_append"));
                }
                _ => {}
            }
        }
        // Reviewed saves of a whole order, including repeats, are
        // atomic. Other edit batches retain their smaller operation cap.
        let maximum = if matches!(request.edits.as_slice(), [Append { .. }]) {
            ORDERED_COLLECTION_LIMIT
        } else {
            ORDERED_BATCH
        };
        if targets.len() > maximum {
            return Err(conflict("collection_order_batch_limit"));
        }
        bounded(self.write_ordered(account, id, request, features, targets))
            .await
    }

    async fn write_ordered(
        &self,
        account: Uuid,
        id: CollectionId,
        request: EditOrderedCollection,
        features: CatalogFeatures,
        mut targets: Vec<CollectionTarget>,
    ) -> Result<OrderedCollectionReceipt> {
        use OrderedCollectionEdit::*;
        let payload = canonical_hash(&(id, &request))?;
        let mut tx = self.authoring_tx().await?;
        Self::authoring_fence_on(&mut tx, account).await?;
        let corpus = channel_source::corpus_on(&mut tx, account).await?;
        let native=sqlx::query!("SELECT id FROM collection_definitions WHERE id=$1 AND owner_type='user' AND owner_user_id=$2 AND visibility<>'system' AND kind='manual' AND deleted_at IS NULL AND archived_at IS NULL FOR UPDATE", id.0, account)
                .fetch_optional(&mut *tx).await?;
        let (head, mut order) = if native.is_some() {
            (
                header(&mut tx, &corpus, id).await?,
                rows(&mut tx, id).await?,
            )
        } else {
            // Take the exact same lock as the station editor. The read
            // checks library access, the feature gate and the full order.
            sqlx::query!("SELECT id FROM ferrex.catalog_playlists WHERE id=$1 AND owner_id=$2 AND rule IS NULL AND source_key IS NULL AND missing_since IS NULL FOR UPDATE",id.0,account)
                .fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
            playlist(&mut tx, &corpus, features, id, true).await?
        };
        if !head.owner || head.generated {
            return Err(missing());
        }
        if let Some(prior)=sqlx::query!("SELECT payload_hash,receipt FROM ferrex.collection_order_receipts WHERE owner_id=$1 AND operation_id=$2",account,request.operation_id)
                .fetch_optional(&mut *tx).await? {
                if prior.payload_hash!=payload{return Err(conflict("collection_operation_reused"))}
                let mut receipt:OrderedCollectionReceipt=serde_json::from_value(prior.receipt)?;
                receipt.replayed=true;
                tx.commit().await?;
                return Ok(receipt)
            }
        if request.expected_revision != head.revision
            || observation(&corpus, id, &head, &order)? != request.observation
        {
            return Err(conflict("collection_order_changed"));
        }
        let before = order.iter().map(|r| r.id).collect::<Vec<_>>();
        let mut edits = request.edits;
        match edits.as_slice() {
            [Replace { members }] => {
                if members.is_empty()
                    || members.len() > ORDERED_COLLECTION_LIMIT
                {
                    return Err(conflict("collection_order_invalid"));
                }
                // A complete replacement can delete every omitted row.
                // Resolve both sides. Never treat a withheld item as a
                // deliberate removal or a partially visible preview.
                for row in &order {
                    targets.push(row.target.ok_or_else(missing)?);
                }
                for entry in members {
                    if let ReviewedMember::Add(target) = entry {
                        targets.push(*target);
                    }
                }
            }
            [
                Copy {
                    source,
                    observation: expected,
                    count,
                },
            ] => {
                if *source == id
                    || *count == 0
                    || *count
                        > ORDERED_COLLECTION_LIMIT.saturating_sub(order.len())
                {
                    return Err(conflict("collection_order_copy_invalid"));
                }
                let (origin, source_rows) =
                    self.source_on(&mut tx, &corpus, features, *source).await?;
                if source_rows.len() != *count
                    || observation(&corpus, *source, &origin, &source_rows)?
                        != *expected
                {
                    return Err(conflict("collection_copy_changed"));
                }
                targets = source_rows
                    .into_iter()
                    .map(|v| v.target.ok_or_else(missing))
                    .collect::<Result<Vec<_>>>()?;
                edits = vec![Append {
                    targets: targets.clone(),
                }];
            }
            [UndoAdditions { operation_id }] => {
                let row=sqlx::query!("SELECT payload_hash,receipt FROM ferrex.collection_order_receipts WHERE owner_id=$1 AND operation_id=$2",account,*operation_id)
                        .fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
                let prior: OrderedCollectionReceipt =
                    serde_json::from_value(row.receipt)?;
                if prior.collection_id != id
                    || prior.revision != head.revision
                    || prior.added.is_empty()
                {
                    return Err(conflict("collection_undo_changed"));
                }
                let ids = prior.added.into_iter().collect::<HashSet<_>>();
                order.retain(|r| !ids.contains(&r.id));
                if order.len() + ids.len() != before.len() {
                    return Err(conflict("collection_undo_changed"));
                }
                edits.clear();
            }
            _ => {}
        }
        let resolved =
            resolve(&mut tx, &corpus, features, targets.clone()).await?;
        if targets.iter().any(|t| {
            !head.permits(*t) || !resolved.get(t).is_some_and(|v| v.available)
        }) {
            return Err(missing());
        }
        let policy = if request.keep_all {
            CollectionDuplicatePolicy::KeepAll
        } else {
            head.policy
        };
        let added = match edits.as_slice() {
            [Replace { members }] => {
                replace_order(&mut order, members, policy)?
            }
            _ => apply(&mut order, &edits, policy)?,
        };
        let mut revision = head.revision;
        if policy != head.policy || order.iter().map(|r| r.id).ne(before) {
            if let Some(list) = head.playlist {
                let entries = order
                    .iter()
                    .map(|entry| {
                        let Some(CollectionTarget::Catalog { target }) =
                            entry.target
                        else {
                            return Err(missing());
                        };
                        if target.library != list.library {
                            return Err(missing());
                        }
                        Ok((entry.id, target.item))
                    })
                    .collect::<Result<Vec<_>>>()?;
                PostgresCatalogRepository::commit_playlist_order_on(
                    &mut tx,
                    account,
                    list.library,
                    id.0,
                    head.revision,
                    &entries,
                    &added,
                )
                .await?;
            } else {
                persist(&mut tx, id, account, &order, &added).await?;
                let policy = Self::encode_duplicate_policy(policy);
                sqlx::query!("UPDATE collection_definitions SET duplicate_policy=$2,revision=revision+1,etag=concat('collection:',id::text,':v',revision+1),updated_at=now() WHERE id=$1",id.0,policy).execute(&mut *tx).await?;
            }
            revision += 1;
        }
        let receipt = OrderedCollectionReceipt {
            operation_id: request.operation_id,
            collection_id: id,
            revision,
            added,
            replayed: false,
        };
        sqlx::query!("INSERT INTO ferrex.collection_order_receipts(owner_id,operation_id,payload_hash,receipt) VALUES($1,$2,$3,$4)",account,request.operation_id,payload,serde_json::to_value(&receipt)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(receipt)
    }
}

// Retained entries are addressed by ID, including two copies of the
// same target. Apply the usual duplicate and legacy-video rules only to
// additions. Reassemble in linear time, including large playlists.
fn replace_order(
    rows: &mut Vec<Row>,
    members: &[ReviewedMember],
    policy: CollectionDuplicatePolicy,
) -> Result<Vec<Uuid>> {
    let mut keep = HashSet::new();
    let mut targets = Vec::new();
    for member in members {
        match member {
            ReviewedMember::Keep(id) if !keep.insert(*id) => {
                return Err(conflict("collection_entry_changed"));
            }
            ReviewedMember::Keep(_) => {}
            ReviewedMember::Add(target) => targets.push(*target),
        }
    }
    rows.retain(|r| keep.contains(&r.id));
    if rows.len() != keep.len() {
        return Err(conflict("collection_entry_changed"));
    }
    let added = if targets.is_empty() {
        vec![]
    } else {
        apply(rows, &[OrderedCollectionEdit::Append { targets }], policy)?
    };
    let mut by_id =
        rows.drain(..).map(|r| (r.id, r)).collect::<HashMap<_, _>>();
    let mut next = added.iter();
    for member in members {
        let id = match member {
            ReviewedMember::Keep(id) => id,
            ReviewedMember::Add(_) => next.next().ok_or_else(missing)?,
        };
        rows.push(by_id.remove(id).ok_or_else(missing)?);
    }
    Ok(added)
}

fn apply(
    order: &mut Vec<Row>,
    edits: &[OrderedCollectionEdit],
    policy: CollectionDuplicatePolicy,
) -> Result<Vec<Uuid>> {
    use OrderedCollectionEdit::*;
    let mut counts = HashMap::new();
    for target in order.iter().filter_map(|r| r.target) {
        *counts.entry(target).or_insert(0usize) += 1;
    }
    let mut added = vec![];
    for edit in edits {
        let targets = match edit {
            Save { target } => std::slice::from_ref(target),
            Append { targets } => targets,
            Copy { .. } | UndoAdditions { .. } | Replace { .. } => {
                return Err(conflict(
                    "collection_order_single_operation_required",
                ));
            }
            Remove { entry } | Move { entry, .. } => {
                let index = order
                    .iter()
                    .position(|r| r.id == *entry)
                    .ok_or_else(|| conflict("collection_entry_changed"))?;
                let row = order.remove(index);
                if let Move { before, .. } = edit {
                    let at = match before {
                        Some(key) => {
                            order.iter().position(|r| r.id == *key).ok_or_else(
                                || conflict("collection_anchor_changed"),
                            )?
                        }
                        None => order.len(),
                    };
                    order.insert(at, row);
                } else if let Some(target) = row.target
                    && let Some(count) = counts.get_mut(&target)
                {
                    *count -= 1;
                }
                continue;
            }
        };
        for &target in targets {
            let count = counts.entry(target).or_default();
            let present = *count > 0;
            if present {
                if matches!(edit, Save { .. }) {
                    continue;
                }
                if policy != CollectionDuplicatePolicy::KeepAll {
                    return Err(conflict(
                        "collection_repeat_requires_keep_all",
                    ));
                }
            }
            if order.len() >= ORDERED_COLLECTION_LIMIT {
                return Err(conflict("collection_order_full"));
            }
            *count += 1;
            let id = Uuid::now_v7();
            order.push(Row {
                id,
                target: Some(target),
                native: !present
                    && matches!(target, CollectionTarget::Video { .. }),
            });
            added.push(id);
        }
    }
    Ok(added)
}

// Keep existing primary keys and attribution. Only explicit removals delete a
// membership. Never rebuild a list by deleting and reinserting its survivors.
async fn persist(
    tx: &mut PgConnection,
    id: CollectionId,
    account: Uuid,
    order: &[Row],
    added: &[Uuid],
) -> Result<()> {
    let ids = order.iter().map(|r| r.id).collect::<Vec<_>>();
    sqlx::query!("DELETE FROM ferrex.collection_occurrences WHERE collection_id=$1 AND NOT(id=ANY($2))",id.0,&ids).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM collection_manual_memberships WHERE collection_id=$1 AND NOT(id=ANY($2))",id.0,&ids).execute(&mut *tx).await?;
    sqlx::query!("WITH shifted AS (SELECT id,GREATEST(MAX(position_key) OVER(),100000::numeric)+ROW_NUMBER() OVER(ORDER BY position_key,id) AS position FROM collection_manual_memberships WHERE collection_id=$1) UPDATE collection_manual_memberships m SET position_key=s.position FROM shifted s WHERE m.id=s.id",id.0).execute(&mut *tx).await?;
    sqlx::query!("UPDATE collection_manual_memberships m SET position_key=k.rank,updated_at=now() FROM unnest($2::uuid[]) WITH ORDINALITY AS k(id,rank) WHERE m.collection_id=$1 AND m.id=k.id",id.0,&ids).execute(&mut *tx).await?;
    sqlx::query!("UPDATE ferrex.collection_occurrences m SET position_key=k.rank FROM unnest($2::uuid[]) WITH ORDINALITY AS k(id,rank) WHERE m.collection_id=$1 AND m.id=k.id",id.0,&ids).execute(&mut *tx).await?;
    let added = added.iter().copied().collect::<HashSet<_>>();
    let mut insert = vec![];
    for (index, row) in order
        .iter()
        .enumerate()
        .filter(|(_, v)| added.contains(&v.id))
    {
        let target = row.target.ok_or_else(missing)?;
        let (kind, item) = match target {
            CollectionTarget::Video { media_id, .. } => (
                CollectionMediaKind::from(&media_id).as_slug(),
                *media_id.as_uuid(),
            ),
            CollectionTarget::Catalog { target } => ("catalog", target.item.0),
        };
        insert.push(serde_json::json!({"id":row.id,"library":target.library().0,"kind":kind,"item":item,"pos":index+1,"native":row.native}));
    }
    let values = serde_json::Value::Array(insert);
    sqlx::query!(r#"WITH input AS (SELECT * FROM jsonb_to_recordset($2) AS r(id uuid, library uuid,kind text,item uuid,pos bigint,native boolean)),
        video AS (INSERT INTO collection_manual_memberships(collection_id,id,item_key,media_type,media_id,position_key,added_by)
        SELECT $1,id,kind||':'||item::text,kind::media_type,item,pos,$3 FROM input WHERE native)
        INSERT INTO ferrex.collection_occurrences(collection_id,id,library_id,kind,target_id,position_key,added_by)
        SELECT $1,id,library,kind,item,pos,$3 FROM input WHERE NOT native"#,id.0,values,account).execute(tx).await?;
    Ok(())
}

/// Rehearse the published projection under precisely the original audience.
/// Fixed lists preserve occurrence IDs. Smart lists use the publisher's
/// evaluator and the same tie breaks as group playback. Expose only the
/// existing viewer's station policy, never a private rule or saved place.
async fn playlist(
    tx: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    features: CatalogFeatures,
    id: CollectionId,
    include_entries: bool,
) -> Result<(Header, Vec<Row>)> {
    let account = corpus.account_id();
    let list=sqlx::query!(r#"SELECT p.library_id AS "library!",p.owner_id,p.name AS "title!",p.revision AS "revision!",p.rule,l.library_type AS "family!"
        FROM ferrex.catalog_playlists k
        JOIN ferrex.libraries l ON l.id=k.library_id
        CROSS JOIN LATERAL ferrex.readable_playlists($1,k.library_id) p
        WHERE k.id=$2 AND p.id=k.id AND ferrex.playlist_collection_matches($1,p.library_id,p.id,p.revision)"#,account,id.0)
        .fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
    let library = LibraryId(list.library);
    let family = LibraryFamily::from_code(&list.family).ok_or_else(missing)?;
    if !corpus.permits_library(library)
        || !matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo)
        || !features.permits(family)
    {
        return Err(missing());
    }
    let access = PostgresCatalogRepository::playlist_access_on(
        tx,
        library,
        family,
        account,
        id.0,
        list.revision,
    )
    .await?;
    let row = |id, item| Row {
        id,
        native: false,
        target: Some(CollectionTarget::Catalog {
            target: ItemRef {
                library,
                item: ItemId(item),
            },
        }),
    };
    let origin = LibraryPlaylist {
        library,
        imported: list.owner_id.is_none(),
        smart: list.rule.is_some(),
        owned: list.owner_id == Some(account),
    };
    let entries = if !include_entries {
        Vec::new()
    } else if let Some(rule) = list.rule {
        let rule: crate::api::types::catalog::PlaylistRule =
            serde_json::from_value(rule)?;
        let topic = rule.filter.is_topic(true) || rule.filter.is_topic(false);
        let owner = list.owner_id.ok_or_else(missing)?;
        sqlx::query_scalar!(
                r#"SELECT item AS "item!" FROM ferrex.playlist_rule_matches($1,$2,$3,$4,$5,$6,$7,$8)
                   ORDER BY priority,label,item"#,
                library.0,owner,&rule.filter.view,&rule.filter.query,i16::from(rule.minimum_rating),
                rule.favorites_only,rule.unplayed_only,topic
            ).fetch_all(tx).await?.into_iter().map(|item|row(item,item)).collect()
    } else {
        sqlx::query!(r#"SELECT id AS "id!",item_id AS "item!" FROM ferrex.playlist_collection_entries WHERE library_id=$1 AND collection_id=$2 ORDER BY position"#,library.0,id.0)
            .fetch_all(tx).await?.into_iter().map(|v|row(v.id,v.item)).collect()
    };
    Ok((
        Header {
            playlist: Some(origin),
            shared_source: false,
            record_listens: access.is_none_or(|a| a.record_listens),
            access,
            title: list.title,
            revision: list.revision.try_into().map_err(|_| missing())?,
            owner: origin.owned,
            generated: origin.imported || origin.smart,
            scope: CollectionMediaScope::Library {
                library_id: library,
                media_types: vec![],
            },
            policy: CollectionDuplicatePolicy::KeepAll,
            library: Some(library.0),
        },
        entries,
    ))
}

impl Repository {
    pub async fn ordered_directory(
        &self,
        account: Uuid,
        after: Option<Uuid>,
        features: CatalogFeatures,
    ) -> Result<Vec<OrderedCollectionSummary>> {
        self.ordered_directory_page(account, after, features, false)
            .await
    }

    pub async fn ordered_directory_page(
        &self,
        account: Uuid,
        after: Option<Uuid>,
        features: CatalogFeatures,
        include_cards: bool,
    ) -> Result<Vec<OrderedCollectionSummary>> {
        bounded(async {
            let mut tx=self.authoring_tx().await?;
            let corpus=channel_source::corpus_on(&mut tx,account).await?;
            let libraries=corpus.library_ids().iter().map(|l|l.0).collect::<Vec<_>>();
            let values=sqlx::query!(r#"WITH choices AS (
                SELECT c.id,c.title,c.revision,c.media_scope,c.owner_user_id=$1 AS mine,NULL::uuid AS legacy,
                  c.presentation='playlist' AS playlist,false AS imported,
                  c.kind='dynamic_rule' OR c.definition_engine<>'legacy' OR EXISTS(SELECT FROM live_collection_heads h WHERE h.collection_id=c.id) AS smart
                FROM collection_definitions c
                WHERE c.owner_type='user' AND c.visibility<>'system' AND c.deleted_at IS NULL AND c.archived_at IS NULL
                  AND (c.kind='dynamic_rule' OR (c.kind='manual' AND c.source='manual'))
                  AND collection_visible_to(c,$1) AND (c.library_id IS NULL OR c.library_id=ANY($2))
                  AND NOT EXISTS(SELECT FROM ferrex.catalog_playlists p WHERE p.id=c.id)
                UNION ALL
                SELECT p.id,p.name,p.revision,NULL::jsonb,coalesce(p.owner_id=$1,false),l.id,true,p.source_key IS NOT NULL,p.rule IS NOT NULL
                FROM ferrex.libraries l CROSS JOIN LATERAL ferrex.readable_playlists($1,l.id) p
                WHERE l.id=ANY($2) AND (($3 AND l.library_type='music') OR ($4 AND l.library_type='mixed_video'))
                  AND NOT EXISTS (SELECT FROM collection_definitions c WHERE c.id=p.id)
                  AND NOT EXISTS (SELECT FROM ferrex.catalog_playlists other WHERE other.id=p.id AND other.library_id<>l.id)
            ) SELECT id AS "id!",title AS "title!",revision AS "revision!",media_scope AS "scope?",mine AS "mine!",legacy AS "legacy?",playlist AS "playlist!",imported AS "imported!",smart AS "smart!"
              FROM choices WHERE ($5::uuid IS NULL OR id>$5) ORDER BY id LIMIT $6"#,
                account,&libraries,features.music,features.anime,after,ORDERED_PAGE as i64).fetch_all(&mut *tx).await?;
            let mut page=values.into_iter().map(|v|Ok(OrderedCollectionSummary{card:None,
                collection_id:CollectionId(v.id),title:v.title,revision:v.revision.try_into().map_err(|_|missing())?,
                library_playlist:v.legacy.map(LibraryId),owned:Some(v.mine),
                editable:v.mine&&!v.smart&&!v.imported,playlist:v.playlist,imported:v.imported,smart:v.smart,
                scope:v.scope.map(serde_json::from_value).transpose()?.unwrap_or_default(),
            })).collect::<Result<Vec<_>>>()?;
            if include_cards && features.music{cards::fill(&mut tx,&corpus,features,&mut page).await?;}
            tx.commit().await?;
            Ok(page)
        }).await
    }
}
