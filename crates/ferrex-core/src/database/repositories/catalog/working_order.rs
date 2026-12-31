//! Personal queues are account-scoped. No snapshot grants permission to
//! play a title. Recheck the complete library audience and resolve each
//! visible window against the current catalog, including spoiler masks.
use super::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

fn json<T: Serialize>(value: T) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| invalid())
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| invalid())
}

fn cursor(value: Option<Value>) -> Result<Option<PlayCursor>> {
    value.map(decode).transpose()
}

fn allowed(libraries: &[Uuid], audience: &HashSet<Uuid>) -> bool {
    !libraries.is_empty() && libraries.iter().all(|id| audience.contains(id))
}

fn visible_in_recent(order: &WorkingOrder) -> bool {
    order.cursor.is_none_or(|cursor| !cursor.finished)
        || order
            .current_index()
            .is_some_and(|index| index + 1 < order.entries.len())
}

#[derive(Debug)]
struct Write {
    output: Uuid,
    expected: i64,
    change: Uuid,
    active: bool,
}

impl Write {
    fn check(&self) -> Result<()> {
        if self.output.is_nil() || self.change.is_nil() || self.expected < 0 {
            return Err(invalid());
        }
        Ok(())
    }
}

impl PostgresCatalogRepository {
    /// A queue keeps its copy of the order when its owner edits the source.
    /// Access and Independent history remain live. A legacy station can
    /// also predate the migration to revisioned collection IDs.
    pub(crate) async fn source_on(
        &self,
        tx: &mut PgConnection,
        account: Uuid,
        audience: &HashSet<Uuid>,
        source: OrderSource,
        launch: bool,
    ) -> Result<()> {
        use super::super::collections::PostgresCollectionRepository;
        use crate::api::types::collections::CollectionId;
        if !source.valid() {
            return Err(invalid());
        }
        let features = self.features.unwrap_or(CatalogFeatures {
            music: true,
            anime: true,
            rehearsal: true,
        });
        if let Some(id) = source.collection {
            let revision = if launch {
                source.revision.map(|n| n as u64)
            } else {
                None
            };
            let policy =
                PostgresCollectionRepository::ordered_record_history_on(
                    tx,
                    account,
                    CollectionId(id),
                    revision,
                    features,
                )
                .await?;
            if source.record_history != policy {
                return Err(missing());
            }
        }
        if let Some(station) = source.station {
            if !features.music {
                return Err(missing());
            }
            let libraries: Vec<_> = audience.iter().copied().collect();
            let visible = sqlx::query_scalar!(
                r#"SELECT EXISTS(
                    SELECT FROM ferrex.catalog_playlists p
                    CROSS JOIN LATERAL ferrex.readable_playlists($1,p.library_id) v
                     WHERE p.station=$2 AND p.library_id=ANY($3::uuid[])
                       AND v.station=p.station AND v.owner_id IS NOT NULL
                       AND v.record_listens=$4 AND ($5::uuid IS NULL OR v.id=$5)
                ) AS "visible!""#,
                account, station, &libraries, source.record_history, source.collection
            ).fetch_one(&mut *tx).await?;
            if !visible {
                return Err(missing());
            }
        }
        Ok(())
    }

    pub(crate) async fn order_audience(
        &self,
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
    ) -> Result<HashSet<Uuid>> {
        let current = corpus_on(tx, corpus.account_id()).await?;
        if current.server_id() != corpus.server_id()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.policy_revision() != corpus.policy_revision()
        {
            return Err(conflict());
        }
        let ids = current.intersect_libraries(corpus.library_ids());
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| corpus.permits_library(*id))
            .map(|id| id.0)
            .collect();
        let rows = sqlx::query!(
            r#"SELECT library_id AS "library!",library_type AS "family!"
                 FROM ferrex.catalog_directory WHERE enabled AND library_id=ANY($1)"#,
            &ids
        ).fetch_all(tx).await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let family = LibraryFamily::from_code(&r.family)?;
                self.features
                    .is_none_or(|features| features.permits(family))
                    .then_some(r.library)
            })
            .collect())
    }

    /// The pairs come from an authorized order. Resolve in batches, even on
    /// initial validation of a large import. The same title may occur twice.
    pub(crate) async fn order_titles(
        tx: &mut PgConnection,
        account: Uuid,
        targets: &[PlayTarget],
        validate: bool,
    ) -> Result<Vec<String>> {
        let mut libraries = Vec::with_capacity(targets.len());
        let mut items = Vec::with_capacity(targets.len());
        for t in targets {
            libraries.push(t.reference.library.0);
            items.push(t.reference.item.0);
        }
        let rows = sqlx::query!(
            r#"WITH wanted AS (
                  SELECT DISTINCT * FROM unnest($1::uuid[],$2::uuid[]) AS pair(library,item)
               )
               SELECT e.library_id AS "library!", e.id AS "item!", e.kind AS "kind!",
                      left(e.title,256) AS "title!"
                 FROM wanted w JOIN ferrex.catalog_entries e
                   ON (e.library_id,e.id)=(w.library,w.item)"#,
            &libraries, &items
        ).fetch_all(&mut *tx).await?;
        let mut found = HashMap::with_capacity(rows.len());
        for row in rows {
            found.insert((row.library, row.item), (row.kind, row.title));
        }
        let hidden = if !validate
            && found.values().any(|(kind, _)| kind == "tv.episode")
        {
            Self::episode_masks_on(tx, account, &libraries, &items).await?
        } else {
            HashMap::new()
        };
        targets
            .iter()
            .map(|target| {
                let key = (target.reference.library.0, target.reference.item.0);
                if let Some((kind, title)) = found.get(&key) {
                    let timed = match target.kind {
                        QueueMedia::Movie => kind == "film.movie",
                        QueueMedia::Episode => kind == "tv.episode",
                        QueueMedia::Catalog => matches!(
                            kind.as_str(),
                            "music.recording"
                                | "tv.episode"
                                | "film.movie"
                                | "personal.video"
                                | "creator.video"
                                | "podcast.episode"
                        ),
                    };
                    if timed {
                        return Ok(if validate {
                            String::new()
                        } else {
                            hidden.get(&key).unwrap_or(title).clone()
                        });
                    }
                }
                if validate {
                    Err(missing())
                } else {
                    Ok("Unavailable".into())
                }
            })
            .collect()
    }

    /// Retire inactive orders only. Heartbeats keep paused sessions and
    /// handoffs protected. Stop releases protection immediately.
    async fn trim_orders(tx: &mut PgConnection, account: Uuid) -> Result<()> {
        sqlx::query!(
            r#"WITH idle AS (
                  SELECT id, updated_at, show_recent,
                         count(*) FILTER (WHERE show_recent) OVER
                           (ORDER BY updated_at DESC,id) AS rank
                    FROM ferrex.working_orders
                   WHERE account_id=$1 AND (protected_until IS NULL OR protected_until<=now())
               )
               DELETE FROM ferrex.working_orders o USING idle i
                WHERE o.account_id=$1 AND o.id=i.id
                  AND (i.updated_at < now() - make_interval(days => $2)
                       OR (i.rank>$3 AND i.show_recent)
                       OR (NOT i.show_recent AND i.updated_at < now() - interval '5 minutes'))"#,
            account, RECENT_QUEUE_DAYS, RECENT_QUEUE_LIMIT as i64
        ).execute(tx).await?;
        Ok(())
    }

    async fn recent_orders(
        &self,
        tx: &mut PgConnection,
        account: Uuid,
        audience: &HashSet<Uuid>,
    ) -> Result<OrderReply> {
        let ids: Vec<_> = audience.iter().copied().collect();
        let rows = sqlx::query!(
            r#"SELECT id,revision,target,cursor_state,total,cursor_index,
                      snapshot->'source' AS "source!",
                      coalesce(protected_until>now(),false) AS "active!",
                      (extract(epoch FROM updated_at)*1000)::bigint AS "updated!"
                 FROM ferrex.working_orders
                WHERE account_id=$1 AND libraries <@ $2::uuid[] AND show_recent
                  AND NOT (cursor_index=total-1 AND coalesce((cursor_state->>'finished')::bool,false))
                ORDER BY updated_at DESC,id LIMIT $3"#,
            account, &ids, RECENT_QUEUE_LIMIT as i64
        ).fetch_all(&mut *tx).await?;
        let mut orders = Vec::with_capacity(rows.len());
        let mut targets = Vec::with_capacity(rows.len());
        for row in rows {
            let source = decode::<Option<OrderSource>>(row.source)?;
            if let Some(source) = source {
                match self.source_on(tx, account, audience, source, false).await
                {
                    Ok(()) => (),
                    Err(MediaError::NotFound(_)) => continue,
                    Err(error) => return Err(error),
                }
            }
            let target = decode(row.target)?;
            targets.push(target);
            orders.push(RecentOrder {
                collection: source.and_then(|s| s.collection),
                id: row.id,
                revision: row.revision,
                target,
                title: String::new(),
                cursor: cursor(row.cursor_state)?,
                total: row.total as u16,
                index: row.cursor_index as u16,
                active: row.active,
                updated_ms: row.updated,
            });
        }
        if !targets.is_empty() {
            let titles =
                Self::order_titles(tx, account, &targets, false).await?;
            for (item, title) in orders.iter_mut().zip(titles) {
                item.title = title;
            }
        }
        Ok(OrderReply::Recent(orders))
    }

    async fn order_window(
        &self,
        tx: &mut PgConnection,
        account: Uuid,
        audience: &HashSet<Uuid>,
        id: Uuid,
        revision: i64,
        offset: u16,
    ) -> Result<OrderReply> {
        let start = usize::from(offset);
        if !start.is_multiple_of(ORDER_WINDOW) {
            return Err(invalid());
        }
        let row = sqlx::query!(
            r#"SELECT q.revision, q.libraries, q.total, q.cursor_state, p.body
               FROM ferrex.working_orders q
               JOIN ferrex.working_order_pages p USING (account_id, id)
              WHERE q.account_id = $1 AND q.id = $2 AND p.page = $3"#,
            account,
            id,
            (start / ORDER_WINDOW) as i32
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(missing)?;
        if !allowed(&row.libraries, audience) {
            return Err(missing());
        }
        if row.revision != revision {
            return Err(conflict());
        }
        let order: WorkingOrder = decode(row.body)?;
        if let Some(source) = order.source {
            self.source_on(tx, account, audience, source, false).await?;
        }
        let total = row.total as usize;
        if order.id != id
            || start >= total
            || order.entries.len() != (total - start).min(ORDER_WINDOW)
        {
            return Err(invalid());
        }
        let targets: Vec<_> = order.entries.iter().map(|e| e.target).collect();
        let titles = Self::order_titles(tx, account, &targets, false).await?;
        Ok(OrderReply::Window(OrderWindow {
            id,
            revision,
            source: order.source,
            offset,
            total: total as u16,
            entries: order.entries,
            titles,
            blocks: order.blocks,
            original: order.original,
            repeat: order.repeat,
            cursor: cursor(row.cursor_state)?,
        }))
    }

    async fn store_pages(
        tx: &mut PgConnection,
        account: Uuid,
        order: &WorkingOrder,
    ) -> Result<()> {
        let blocks: HashMap<_, _> = order
            .blocks
            .iter()
            .map(|block| (block.id, *block))
            .collect();
        let mut pages =
            Vec::with_capacity(order.entries.len().div_ceil(ORDER_WINDOW));
        for (index, entries) in order.entries.chunks(ORDER_WINDOW).enumerate() {
            let start = index * ORDER_WINDOW;
            let original = if order.original.is_empty() {
                vec![]
            } else {
                order.original[start..start + entries.len()].to_vec()
            };
            let mut seen = HashSet::new();
            let blocks = entries
                .iter()
                .filter_map(|entry| entry.block)
                .filter(|id| seen.insert(*id))
                .filter_map(|id| blocks.get(&id).copied())
                .collect();
            pages.push(json(WorkingOrder {
                id: order.id,
                source: order.source,
                cursor: None,
                blocks,
                original,
                repeat: order.repeat,
                entries: entries.to_vec(),
            })?);
        }
        sqlx::query!(
            r#"DELETE FROM ferrex.working_order_pages
                WHERE account_id=$1 AND id=$2 AND page >= $3"#,
            account,
            order.id,
            pages.len() as i32
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            r#"INSERT INTO ferrex.working_order_pages AS p (account_id,id,page,body)
               SELECT $1, $2, (n-1)::integer, body
                 FROM jsonb_array_elements($3) WITH ORDINALITY AS input(body,n)
               ON CONFLICT (account_id,id,page)
               DO UPDATE SET body=excluded.body WHERE p.body<>excluded.body"#,
            account, order.id, Value::Array(pages)
        ).execute(tx).await?;
        Ok(())
    }

    async fn store_order(
        tx: &mut PgConnection,
        account: Uuid,
        audience: &HashSet<Uuid>,
        mut order: WorkingOrder,
        write: Write,
    ) -> Result<OrderReply> {
        write.check()?;
        if !order.valid() || (write.active && order.cursor.is_none()) {
            return Err(invalid());
        }
        let targets: Vec<_> =
            order.entries.iter().map(|entry| entry.target).collect();
        let mut libraries: Vec<_> = targets
            .iter()
            .map(|target| target.reference.library.0)
            .collect();
        libraries.sort_unstable();
        libraries.dedup();
        if !allowed(&libraries, audience) {
            return Err(missing());
        }
        Self::order_titles(tx, account, &targets, true).await?;
        let index = order.current_index().unwrap_or(0);
        let target = json(targets[index])?;
        let recent = visible_in_recent(&order);
        let time = order.cursor.take().map(json).transpose()?;
        let snapshot =
            serde_json::json!({"source": order.source, "repeat": order.repeat});
        let count = targets.len() as i32;
        let written = sqlx::query!(
            r#"INSERT INTO ferrex.working_orders AS q
               (account_id,id,revision,change_id,writer,libraries,snapshot,cursor_state,
                target,cursor_index,total,show_recent,protected_until)
               SELECT $1,$2,1,$3,$4,$5,$6,$7,$8,$9,$10,$11,
                      CASE WHEN $12 THEN now()+interval '3 minutes' END
                WHERE $13::bigint=0 OR EXISTS (
                   SELECT FROM ferrex.working_orders WHERE account_id=$1 AND id=$2
                )
               ON CONFLICT (account_id,id) DO UPDATE SET
                  revision=q.revision+1,change_id=excluded.change_id,writer=excluded.writer,
                  libraries=excluded.libraries,snapshot=excluded.snapshot,
                  cursor_state=excluded.cursor_state,target=excluded.target,
                  cursor_index=excluded.cursor_index,total=excluded.total,
                  show_recent=excluded.show_recent,protected_until=excluded.protected_until,
                  updated_at=clock_timestamp()
               WHERE q.revision=$13 AND q.change_id<>excluded.change_id
                 AND (q.writer=excluded.writer OR q.protected_until IS NULL OR q.protected_until<=now())
                 AND q.snapshot->'source'=excluded.snapshot->'source'
               RETURNING revision"#,
            account, order.id, write.change, write.output, &libraries,
            snapshot, time, target, index as i32, count, recent, write.active, write.expected
        ).fetch_optional(&mut *tx).await?;
        if let Some(row) = written {
            Self::store_pages(tx, account, &order).await?;
            return Ok(OrderReply::Stored {
                revision: row.revision,
            });
        }
        Self::write_retry(tx, account, order.id, &write).await
    }

    /// A lost HTTP response may be retried. A stale revision, another device
    /// or a different command must never become a successful overwrite.
    async fn write_retry(
        tx: &mut PgConnection,
        account: Uuid,
        id: Uuid,
        write: &Write,
    ) -> Result<OrderReply> {
        let row = sqlx::query!(
            r#"SELECT revision FROM ferrex.working_orders
                WHERE account_id=$1 AND id=$2 AND writer=$3 AND change_id=$4"#,
            account,
            id,
            write.output,
            write.change
        )
        .fetch_optional(tx)
        .await?
        .ok_or_else(conflict)?;
        if row.revision.checked_sub(1) != Some(write.expected) {
            return Err(conflict());
        }
        Ok(OrderReply::Stored {
            revision: row.revision,
        })
    }

    async fn checkpoint_order(
        &self,
        tx: &mut PgConnection,
        account: Uuid,
        audience: &HashSet<Uuid>,
        id: Uuid,
        current: PlayCursor,
        write: Write,
    ) -> Result<OrderReply> {
        write.check()?;
        if current.position_ms > i64::MAX as u64
            || current.play.is_nil()
            || current.occurrence.is_nil()
            || write.expected == 0
        {
            return Err(invalid());
        }
        let ids: Vec<_> = audience.iter().copied().collect();
        let time = json(current)?;
        let written = sqlx::query!(
            r#"UPDATE ferrex.working_orders SET
                   revision=revision+1, change_id=$5, cursor_state=$6,
                   updated_at=clock_timestamp(),
                   protected_until=CASE WHEN $7 THEN now()+interval '3 minutes' END
                WHERE account_id=$1 AND id=$2 AND writer=$3 AND revision=$4 AND change_id<>$5
                  AND libraries <@ $8::uuid[]
                  AND cursor_state->'play'=$6::jsonb->'play'
                  AND cursor_state->'occurrence'=$6::jsonb->'occurrence'
                  AND (cursor_state->'finished'='false'::jsonb OR cursor_state=$6)
               RETURNING revision,snapshot->'source' AS "source!""#,
            account, id, write.output, write.expected, write.change, time, write.active, &ids
        ).fetch_optional(&mut *tx).await?;
        if let Some(row) = written {
            // A final checkpoint may release an output even after revocation.
            // Rejecting a renewal here rolls back both cursor and lease.
            if write.active
                && let Some(source) = decode::<Option<OrderSource>>(row.source)?
            {
                self.source_on(tx, account, audience, source, false).await?;
            }
            return Ok(OrderReply::Stored {
                revision: row.revision,
            });
        }
        Self::write_retry(tx, account, id, &write).await
    }

    /// Shared recovery for editable, finite queues. Synchronized sessions and
    /// channel schedules stay under their own clock and controller policy.
    pub async fn working_order(
        &self,
        corpus: &AuthorizedCorpus,
        action: OrderAction,
    ) -> Result<OrderReply> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let audience = self.order_audience(&mut tx, corpus).await?;
        let account = corpus.account_id();
        let reply = match action {
            OrderAction::Verify { source, launch } => {
                self.source_on(&mut tx, account, &audience, source, launch)
                    .await?;
                OrderReply::Verified { source }
            }
            OrderAction::Store {
                change,
                output,
                expected,
                order,
                active,
            } => {
                let write = Write {
                    change,
                    output,
                    expected,
                    active,
                };
                if let Some(source) = order.source {
                    self.source_on(&mut tx, account, &audience, source, false)
                        .await?;
                }
                let reply = Self::store_order(
                    &mut tx, account, &audience, order, write,
                )
                .await?;
                Self::trim_orders(&mut tx, account).await?;
                reply
            }
            OrderAction::Checkpoint {
                id,
                change,
                output,
                expected,
                cursor,
                active,
            } => {
                let write = Write {
                    change,
                    output,
                    expected,
                    active,
                };
                self.checkpoint_order(
                    &mut tx, account, &audience, id, cursor, write,
                )
                .await?
            }
            OrderAction::Recent => {
                Self::trim_orders(&mut tx, account).await?;
                self.recent_orders(&mut tx, account, &audience).await?
            }
            OrderAction::Read {
                id,
                revision,
                offset,
            } => {
                if offset == 0 {
                    Self::trim_orders(&mut tx, account).await?;
                }
                self.order_window(
                    &mut tx, account, &audience, id, revision, offset,
                )
                .await?
            }
            OrderAction::Discard {
                id,
                expected,
                output,
            } => {
                if id.is_nil() || output.is_nil() || expected <= 0 {
                    return Err(invalid());
                }
                let rows = sqlx::query!(
                    r#"DELETE FROM ferrex.working_orders
                        WHERE account_id=$1 AND id=$2 AND revision=$3
                          AND (writer=$4 OR protected_until IS NULL OR protected_until<=now())"#,
                    account, id, expected, output
                ).execute(&mut *tx).await?.rows_affected();
                if rows != 1 {
                    return Err(conflict());
                }
                OrderReply::Discarded
            }
        };
        tx.commit().await?;
        Ok(reply)
    }
}
