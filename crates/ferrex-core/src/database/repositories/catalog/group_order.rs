//! Resolve one exact catalog cut without issuing a lease. The eventual
//! delivery must still match this cut and this viewer's admission.
use super::*;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub async fn group_cut(
        &self,
        corpus: &AuthorizedCorpus,
        target: ItemRef,
        version: Option<Uuid>,
    ) -> Result<(Manifest, String)> {
        let detail = self.detail(corpus, target).await?;
        if !detail.summary.available {
            return Err(missing());
        }
        let mut tx = self.authorized(corpus, target.library).await?;
        let (_, family) = Self::snapshot_on(&mut tx, target.library).await?;
        for choice in detail.renditions {
            if !choice.available
                || (family != LibraryFamily::MixedVideo
                    && version.is_some_and(|v| v != choice.rendition.0))
            {
                continue;
            }
            let (manifest, delivery) = Self::manifest_on(
                &mut tx,
                target,
                choice.edition,
                choice.rendition,
            )
            .await?;
            if delivery != Delivery::CatalogResource {
                continue;
            }
            match family {
                LibraryFamily::Music if playlist_file(&manifest).is_some() => {}
                LibraryFamily::MixedVideo
                    if VideoSelection::from_manifest(&manifest)
                        .is_some_and(|video| {
                            version.is_none_or(|v| {
                                v == choice.rendition.0 || v == video.file
                            })
                        }) => {}
                _ => continue,
            }
            tx.commit().await?;
            return Ok((manifest, detail.summary.title));
        }
        Err(missing())
    }
}

impl PostgresCatalogRepository {
    /// Read all acknowledged pages from the same revision. Neither a room
    /// join nor a transport operation acquires the writer of this order.
    pub async fn group_order(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        revision: i64,
        play: Uuid,
    ) -> Result<WorkingOrder> {
        let account = corpus.account_id();
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let audience = self.order_audience(&mut tx, corpus).await?;
        let pages=sqlx::query!(
            "SELECT q.revision,q.libraries,q.total,q.cursor_state,p.body
             FROM ferrex.working_orders q JOIN ferrex.working_order_pages p USING(account_id,id)
             WHERE q.account_id=$1 AND q.id=$2 AND q.revision=$3 ORDER BY p.page",
            account,id,revision
        ).fetch_all(&mut *tx).await?;
        let mut pages = pages.into_iter();
        let first = pages.next().ok_or_else(missing)?;
        let mut order: WorkingOrder = serde_json::from_value(first.body)?;
        if first.revision != revision
            || order.id != id
            || !first.libraries.iter().all(|l| audience.contains(l))
        {
            return Err(conflict());
        }
        let mut blocks = order
            .blocks
            .iter()
            .map(|b| b.id)
            .collect::<std::collections::HashSet<_>>();
        for row in pages {
            let page: WorkingOrder = serde_json::from_value(row.body)?;
            if page.id != id
                || page.source != order.source
                || page.repeat != order.repeat
            {
                return Err(conflict());
            }
            order.entries.extend(page.entries);
            order.original.extend(page.original);
            order.blocks.extend(
                page.blocks.into_iter().filter(|b| blocks.insert(b.id)),
            );
        }
        order.cursor =
            first.cursor_state.map(serde_json::from_value).transpose()?;
        if order.entries.len()
            != usize::try_from(first.total).map_err(|_| invalid())?
            || !order.valid()
            || order
                .cursor
                .as_ref()
                .is_none_or(|c| c.finished || c.play != play)
        {
            return Err(conflict());
        }
        if let Some(source) = order.source {
            self.source_on(&mut tx, account, &audience, source, false)
                .await?;
        }
        tx.commit().await?;
        Ok(order)
    }

    /// Only the owner needs a source grant. A guest's independent check
    /// below is against the media, including the exact version if selected.
    pub async fn group_source(
        &self,
        corpus: &AuthorizedCorpus,
        source: OrderSource,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let audience = self.order_audience(&mut tx, corpus).await?;
        self.source_on(&mut tx, corpus.account_id(), &audience, source, false)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The source of a listed run must remain an explicitly shared native
    /// collection. Verify both the starter and the requesting reader.
    pub async fn group_listing(
        &self,
        corpus: &AuthorizedCorpus,
        starter: Uuid,
        collection: Uuid,
        revision: Option<i64>,
    ) -> Result<(bool, Uuid, bool)> {
        use super::super::collections::PostgresCollectionRepository;
        use crate::api::types::collections::CollectionId;
        let mut tx = self.pool.begin().await?;
        self.order_audience(&mut tx, corpus).await?;
        let account = corpus.account_id();
        let row=sqlx::query!(
            r#"SELECT c.owner_user_id AS "owner!", c.visibility AS "visibility!" FROM ferrex.collection_definitions c
                WHERE c.id=$1 AND ferrex.collection_visible_to(c,$2) AND c.owner_type='user'
                  AND ($3::bigint IS NULL OR c.revision=$3) AND c.visibility IN ('shared','public')
                  AND (c.kind='dynamic_rule' OR (c.kind='manual' AND c.source='manual'))
                  AND c.deleted_at IS NULL AND c.archived_at IS NULL
                  AND ferrex.collection_visible_to(c,$4)
                  AND NOT EXISTS (SELECT FROM ferrex.catalog_playlists WHERE id=c.id)
                FOR SHARE OF c"#, collection, starter, revision, account
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let record = PostgresCollectionRepository::ordered_record_history_on(
            &mut tx,
            account,
            CollectionId(collection),
            revision
                .map(u64::try_from)
                .transpose()
                .map_err(|_| invalid())?,
            self.features.ok_or_else(missing)?,
        )
        .await?;
        tx.commit().await?;
        Ok((record, row.owner, row.visibility == "public"))
    }

    /// Freeze only the contiguous span authorized for this starter. Never
    /// append a following season or bridge a gap in the viewer's order.
    pub async fn group_episodes(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        origin: CollectionVideoId,
    ) -> Result<Vec<(Uuid, Uuid)>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let audience = self.order_audience(&mut tx, corpus).await?;
        if !audience.contains(&library.0) {
            return Err(missing());
        }
        let span =
            Self::episode_span(&mut tx, corpus.account_id(), library, origin)
                .await?;
        tx.commit().await?;
        Ok(span.entries)
    }

    pub async fn group_targets(
        &self,
        corpus: &AuthorizedCorpus,
        targets: &[PlayTarget],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let audience = self.order_audience(&mut tx, corpus).await?;
        if !targets
            .iter()
            .all(|t| audience.contains(&t.reference.library.0))
        {
            return Err(missing());
        }
        for page in targets.chunks(ORDER_WINDOW) {
            Self::order_titles(&mut tx, corpus.account_id(), page, true)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

impl PostgresCatalogRepository {
    /// The invitation contains only a receipt operation ID. Resolve it under
    /// the owner's corpus. A group device never receives a private lease.
    pub async fn group_credit(
        &self,
        corpus: &AuthorizedCorpus,
        target: ItemRef,
        rendition: Uuid,
        receipt: Uuid,
    ) -> Result<Uuid> {
        let mut tx = self.authorized(corpus, target.library).await?;
        let session=sqlx::query_scalar!(
            r#"SELECT coalesce(l.continued_session,l.id) AS "session!"
                FROM ferrex.catalog_position_receipts credit_receipt
                JOIN ferrex.catalog_leases l
                  ON l.account_id=credit_receipt.account_id AND l.library_id=credit_receipt.library_id
                 AND l.id::text=credit_receipt.request#>>'{evidence,lease}'
                JOIN ferrex.catalog_editions e ON e.library_id=l.library_id
                  AND e.item_id=l.item_id AND e.id=l.edition_id AND e.revision=l.manifest_revision
                WHERE credit_receipt.account_id=$1 AND credit_receipt.operation_id=$2
                  AND l.library_id=$3 AND l.item_id=$4 AND l.rendition_id=$5
                  AND l.policy_revision=$6 AND l.corpus_revision=$7 AND l.expires_at>clock_timestamp()
                  AND l.playlist_occurrence IS NULL AND l.playlist_listens
                FOR SHARE OF l,e"#,
            corpus.account_id(),receipt,target.library.0,target.item.0,rendition,
            corpus.policy_revision(),corpus.corpus_revision()
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        tx.commit().await?;
        Ok(session)
    }
}
