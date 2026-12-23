//! Snapshot paging and invalidation for a single authorized library.
use super::*;

impl PostgresCatalogRepository {
    async fn snapshot_on(
        tx: &mut PgConnection,
        library: LibraryId,
    ) -> Result<(i64, LibraryFamily)> {
        let row=sqlx::query!(
            r#"SELECT revision AS "revision!",library_type AS "family!" FROM ferrex.catalog_directory
                WHERE library_id=$1 AND enabled"#,library.0
        ).fetch_optional(tx).await?.ok_or_else(missing)?;
        Ok((
            row.revision,
            LibraryFamily::from_code(&row.family).ok_or_else(invalid)?,
        ))
    }

    pub async fn page(
        &self,
        corpus: &AuthorizedCorpus,
        request: &PageRequest,
    ) -> Result<Page> {
        if !request.valid() {
            return Err(invalid());
        }
        let library = request.library;
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, _) = Self::snapshot_on(&mut tx, library).await?;
        if request
            .cursor
            .as_ref()
            .is_some_and(|c| c.revision != revision)
        {
            return Err(conflict());
        }
        let rows = sqlx::query!(
            r#"SELECT e.id AS "id!", e.kind AS "kind!", e.title AS "title!",
                      e.revision AS "revision!", e.available AS "available!",
                      a.revision AS "cover_revision?"
                 FROM ferrex.catalog_entries e
                 LEFT JOIN ferrex.catalog_artwork a ON a.library_id=e.library_id AND a.item_id=e.id AND a.slot='cover'
                WHERE e.library_id=$1 AND ($2::uuid IS NULL OR
                    (lower(e.title),e.id) > (SELECT lower(p.title),p.id FROM ferrex.catalog_entries p
                                              WHERE p.library_id=$1 AND p.id=$2))
                ORDER BY lower(e.title),e.id LIMIT $3"#,
            library.0,request.cursor.as_ref().map(|c|c.after.0),i64::from(request.limit)+1
        ).fetch_all(&mut *tx).await?;
        if rows.is_empty() && request.cursor.is_some() {
            return Err(conflict());
        }
        let more = rows.len() > usize::from(request.limit);
        let entries: Vec<_> = rows
            .into_iter()
            .take(usize::from(request.limit))
            .map(|r| Summary {
                target: ItemRef {
                    library,
                    item: ItemId(r.id),
                },
                kind: r.kind,
                title: r.title,
                revision: r.revision,
                available: r.available,
                cover_revision: r.cover_revision,
            })
            .collect();
        let next = entries.last().filter(|_| more).map(|item| Cursor {
            library,
            revision,
            after: item.target.item,
        });
        tx.commit().await?;
        let mut page = Page {
            library,
            revision,
            entries,
            next,
        };
        // Reserve space for the version, verified scope and success envelope.
        const ENVELOPE_BUDGET: usize = 1024;
        while serde_json::to_vec(&page)?.len()
            > MAX_PAGE_BYTES - ENVELOPE_BUDGET
        {
            page.entries.pop();
            let last = page.entries.last().ok_or_else(invalid)?;
            page.next = Some(Cursor {
                library,
                revision,
                after: last.target.item,
            });
        }
        Ok(page)
    }

    pub async fn changes(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ChangesRequest,
    ) -> Result<Changes> {
        if request.after < 0 || !(1..=PAGE_LIMIT).contains(&request.limit) {
            return Err(invalid());
        }
        let library = request.library;
        let mut tx = self.authorized(corpus, library).await?;
        let (head, family) = Self::snapshot_on(&mut tx, library).await?;
        if request.after > head {
            return Err(conflict());
        }
        // Film projections have a snapshot generation only. The existing
        // archive reader handles fine-grained catch-up for those families.
        let reset = family.video_library().is_some() && head != request.after;
        let mut entries = Vec::new();
        if !reset && request.after < head {
            entries=sqlx::query!(
                "SELECT item_id,revision,removed FROM ferrex.catalog_changes
                  WHERE library_id=$1 AND revision>$2 ORDER BY revision LIMIT $3",
                library.0,request.after,i64::from(request.limit)
            ).fetch_all(&mut *tx).await?.into_iter().map(|r|Change {
                target:ItemRef {library,item:ItemId(r.item_id)}, revision:r.revision,removed:r.removed,
            }).collect();
            if entries.is_empty() {
                return Err(conflict());
            }
        }
        let through = entries.last().map_or(head, |c| c.revision);
        tx.commit().await?;
        Ok(Changes {
            library,
            head,
            through,
            reset,
            entries,
        })
    }

    pub async fn children(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ChildrenRequest,
    ) -> Result<Children> {
        if !request.valid() {
            return Err(invalid());
        }
        let parent = request.parent;
        let library = parent.library;
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, _) = Self::snapshot_on(&mut tx, library).await?;
        if request
            .cursor
            .as_ref()
            .is_some_and(|c| c.revision != revision)
        {
            return Err(conflict());
        }
        let kind=sqlx::query_scalar!(
            r#"SELECT kind AS "kind!" FROM ferrex.catalog_entries WHERE library_id=$1 AND id=$2"#,
            library.0,parent.item.0
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let parent_kind = ItemKind::from_code(&kind).ok_or_else(invalid)?;
        let rows=sqlx::query!(
            r#"SELECT o.id AS "id!",o.child_id AS "child!",e.kind AS "kind!",
                      o.edition_id AS "edition?",o.position AS "position!",
                      e.title AS "title!",e.revision AS "revision!",e.available AS "available!",
                      a.revision AS "cover_revision?"
                 FROM ferrex.catalog_orderings o JOIN ferrex.catalog_entries e
                   ON o.library_id=e.library_id AND o.child_id=e.id
                 LEFT JOIN ferrex.catalog_artwork a ON a.library_id=e.library_id AND a.item_id=e.id AND a.slot='cover'
                WHERE o.library_id=$1 AND o.parent_id=$2 AND o.scheme=$3 AND o.position>$4
                ORDER BY o.position LIMIT $5"#,
            library.0,parent.item.0,request.scheme,
            request.cursor.as_ref().map_or(-1,|c|c.after as i32),i64::from(request.limit)+1
        ).fetch_all(&mut *tx).await?;
        let more = rows.len() > usize::from(request.limit);
        let mut entries = Vec::with_capacity(rows.len());
        let mut titles = Vec::with_capacity(rows.len());
        for r in rows.into_iter().take(usize::from(request.limit)) {
            let entry = Placement {
                id: PlacementId(r.id),
                parent,
                child: ItemRef {
                    library,
                    item: ItemId(r.child),
                },
                edition: r.edition.map(EditionId),
                scheme: request.scheme.clone(),
                position: u32::try_from(r.position).map_err(|_| invalid())?,
            };
            if !entry.valid_for(
                parent_kind,
                ItemKind::from_code(&r.kind).ok_or_else(invalid)?,
            ) {
                return Err(invalid());
            }
            titles.push(Summary {
                target: entry.child,
                kind: r.kind,
                title: r.title,
                revision: r.revision,
                available: r.available,
                cover_revision: r.cover_revision,
            });
            entries.push(entry);
        }
        let next = entries.last().filter(|_| more).map(|p| OrderCursor {
            parent,
            scheme: request.scheme.clone(),
            revision,
            after: p.position,
        });
        tx.commit().await?;
        let mut children = Children {
            parent,
            revision,
            entries,
            titles,
            next,
        };
        while serde_json::to_vec(&children)?.len() > MAX_PAGE_BYTES - 1024 {
            children.entries.pop();
            children.titles.pop();
            let last = children.entries.last().ok_or_else(invalid)?;
            children.next = Some(OrderCursor {
                parent,
                scheme: request.scheme.clone(),
                revision,
                after: last.position,
            });
        }
        Ok(children)
    }
}
