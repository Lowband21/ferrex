use super::*;
mod personal;

struct Order {
    entries: Option<Vec<Uuid>>,
    tracks: Vec<Uuid>,
}

impl Order {
    fn entries(&self) -> &[Uuid] {
        self.entries.as_deref().unwrap_or(&self.tracks)
    }
}

struct Turn {
    index: usize,
    manifest: Manifest,
    file: Uuid,
    title: String,
}

impl Published {
    async fn order(&self, tx: &mut PgConnection) -> Result<Order> {
        if let Some(rule) = &self.rule {
            let topic =
                rule.filter.is_topic(true) || rule.filter.is_topic(false);
            sqlx::query!("SET LOCAL plan_cache_mode = force_custom_plan")
                .execute(&mut *tx)
                .await?;
            let tracks=sqlx::query_scalar!(
                r#"SELECT item AS "item!" FROM ferrex.playlist_rule_matches($1,$2,$3,$4,$5,$6,$7,$8)
                   ORDER BY priority,label,item"#,
                self.library.0,self.owner,&rule.filter.view,&rule.filter.query,i16::from(rule.minimum_rating),
                rule.favorites_only,rule.unplayed_only,topic
            ).fetch_all(tx).await?;
            // A rule produces each recording once. The stable occurrence key
            // is local to this list, including when it changes sort position.
            Ok(Order {
                entries: None,
                tracks,
            })
        } else {
            let rows = sqlx::query!(
                "SELECT id,item_id FROM ferrex.catalog_playlist_entries
                WHERE library_id=$1 AND playlist_id=$2 ORDER BY position",
                self.library.0,
                self.id
            )
            .fetch_all(tx)
            .await?;
            let (entries, tracks) =
                rows.into_iter().map(|r| (r.id, r.item_id)).unzip();
            Ok(Order {
                entries: Some(entries),
                tracks,
            })
        }
    }

    async fn turn(
        &self,
        tx: &mut PgConnection,
        order: &Order,
        start: usize,
        back: bool,
    ) -> Result<Option<Turn>> {
        if start >= order.tracks.len() {
            return Ok(None);
        }
        // Most lookups visit one row. Bounded windows avoid one round trip
        // per track when a share loses a whole directory.
        let mut at = start;
        loop {
            let (lo, hi) = if back {
                (at.saturating_sub(63), at + 1)
            } else {
                (at, (at + 64).min(order.tracks.len()))
            };
            let rows=sqlx::query!(
                r#"SELECT s.ord AS "ordinal!", e.id AS "id!",e.title AS "title!",
                          p.edition_id AS "edition!",p.rendition_id AS "rendition!"
                     FROM unnest($2::uuid[]) WITH ORDINALITY s(item,ord)
                     JOIN ferrex.catalog_entries e ON e.library_id=$1 AND e.id=s.item
                     JOIN ferrex.catalog_manifest_parts p ON p.library_id=$1 AND p.item_id=e.id
                    WHERE e.kind='music.recording' AND e.available AND p.available AND NOT p.film_file AND p.position=0
                    ORDER BY CASE WHEN $3::boolean THEN -s.ord ELSE s.ord END,p.preference,p.edition_id,p.rendition_id"#,
                self.library.0,&order.tracks[lo..hi],back
            ).fetch_all(&mut *tx).await?;
            for row in rows {
                let target = ItemRef {
                    library: self.library,
                    item: ItemId(row.id),
                };
                let manifest = match PostgresCatalogRepository::manifest_on(
                    tx,
                    target,
                    EditionId(row.edition),
                    RenditionId(row.rendition),
                )
                .await
                {
                    Ok((m, Delivery::CatalogResource)) => m,
                    Ok(_) | Err(MediaError::NotFound(_)) => continue,
                    Err(error) => return Err(error),
                };
                let Some(file) = playlist_file(&manifest) else {
                    continue;
                };
                return Ok(Some(Turn {
                    index: lo + row.ordinal as usize - 1,
                    manifest,
                    file,
                    title: row.title,
                }));
            }
            if back {
                if lo == 0 {
                    break;
                }
                at = lo - 1;
            } else {
                if hi == order.tracks.len() {
                    break;
                }
                at = hi;
            }
        }
        Ok(None)
    }

    // A single membership refresh resolves one file. Navigation walks
    // bounded slices so a 500,000-track list doesn't cross the wire again.
    async fn from_run(
        &self,
        tx: &mut PgConnection,
        run: Uuid,
        start: usize,
        count: usize,
        back: bool,
        exact: bool,
    ) -> Result<Option<(Turn, Uuid)>> {
        let mut at = start;
        while at < count {
            let (lo, hi) = if exact {
                (at, at + 1)
            } else if back {
                (at.saturating_sub(63), at + 1)
            } else {
                (at, (at + 64).min(count))
            };
            let slice=sqlx::query!(
                r#"SELECT entries[$2:$3] AS "entries?",tracks[$2:$3] AS "tracks!"
                   FROM ferrex.catalog_playlist_runs WHERE occurrence=$1"#,
                run,(lo+1) as i32,hi as i32
            ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
            let order = Order {
                entries: slice.entries,
                tracks: slice.tracks,
            };
            if let Some(mut turn) = self.turn(tx, &order, at - lo, back).await?
            {
                let entry = order.entries()[turn.index];
                turn.index += lo;
                return Ok(Some((turn, entry)));
            }
            if exact || (back && lo == 0) {
                break;
            }
            at = if back { lo - 1 } else { hi };
        }
        Ok(None)
    }

    pub(super) async fn resolve(
        &self,
        tx: &mut PgConnection,
        actor: Uuid,
        change: PlaylistChange,
    ) -> Result<Option<PlaylistProgramme>> {
        let repeat = self.queue.map_or(QueueRepeat::Off, |q| q.repeat);
        let wrap = repeat == QueueRepeat::All;
        let (turn, entry, occurrence, count, bookmark) = match change {
            PlaylistChange::Start if self.queue.is_some() => {
                let (turn, entry, occurrence, count) = self
                    .personal_start(tx, self.queue.ok_or_else(invalid)?)
                    .await?;
                (turn, entry, occurrence, count, None)
            }
            PlaylistChange::Start => {
                let order = self.order(tx).await?;
                let place=sqlx::query!("SELECT entry,media,position_ms FROM ferrex.catalog_playlist_places
                    WHERE station=$1 AND viewer IS NOT DISTINCT FROM $2::uuid",self.station,(!self.shared).then_some(actor))
                    .fetch_optional(&mut *tx).await?;
                let saved = place.and_then(|b| {
                    order
                        .entries()
                        .iter()
                        .position(|e| *e == b.entry)
                        .map(|i| (i, b.media, b.position_ms as u64))
                });
                let start = saved.map_or(0, |v| v.0);
                let mut turn = self.turn(tx, &order, start, false).await?;
                if turn.is_none() && start > 0 {
                    turn = self.turn(tx, &order, 0, false).await?;
                }
                let Some(turn) = turn else {
                    return Ok(None);
                };
                let slot =
                    i32::try_from(turn.index + 1).map_err(|_| invalid())?;
                let occurrence = Uuid::new_v4();
                // Only the hub can start a fresh room. Keep superseded
                // orders for pending admissions and final screen receipts,
                // then retire them on the next start. Idle rooms on other
                // stations live at most a day and get a separate allowance.
                sqlx::query!("DELETE FROM ferrex.catalog_playlist_runs
                    WHERE touched_at<transaction_timestamp()-interval '2 days'
                       OR (station=$1 AND touched_at<transaction_timestamp()-interval '1 minute')",self.station)
                    .execute(&mut *tx).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_playlist_runs(station,starter,shared,record_listens,entries,tracks,slot,occurrence,media)
                    VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",self.station,actor,self.shared,self.listens,order.entries.as_deref(),&order.tracks,slot,occurrence,turn.file)
                    .execute(&mut *tx).await?;
                let entry = order.entries()[turn.index];
                (turn, entry, occurrence, order.tracks.len(), saved)
            }
            PlaylistChange::Current(id)
            | PlaylistChange::Previous(id)
            | PlaylistChange::Next(id)
            | PlaylistChange::Finished(id)
            | PlaylistChange::Pick(id, _) => {
                let selected = if let PlaylistChange::Pick(_, entry) = change {
                    Some(entry)
                } else {
                    None
                };
                let run=sqlx::query!(
                    r#"SELECT slot,media,starter,launch_edition,launch_rendition,current_entry,current_item,track_count AS "length!",
                        CASE WHEN $5::uuid IS NOT NULL THEN array_position(coalesce(entries,tracks),$5) END AS "picked?"
                       FROM ferrex.catalog_playlist_runs
                       WHERE occurrence=$1 AND station=$2 AND shared=$3 AND record_listens=$4"#,
                    id,self.station,self.shared,self.listens,selected
                ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
                let current = (run.slot - 1) as usize;
                let count = run.length as usize;
                if !self.shared
                    && actor != run.starter
                    && !matches!(change, PlaylistChange::Current(_))
                {
                    return Err(missing());
                }
                let start = match change {
                    PlaylistChange::Finished(_)
                        if repeat == QueueRepeat::One =>
                    {
                        current
                    }
                    PlaylistChange::Next(_) | PlaylistChange::Finished(_) => {
                        current + 1
                    }
                    PlaylistChange::Previous(_) if current == 0 && wrap => {
                        count - 1
                    }
                    PlaylistChange::Previous(_) => {
                        if current == 0 {
                            return Ok(None);
                        } else {
                            current - 1
                        }
                    }
                    PlaylistChange::Pick(..) => match run.picked {
                        Some(slot) if slot != run.slot => (slot - 1) as usize,
                        _ => return Ok(None),
                    },
                    _ => current,
                };
                let same = matches!(change, PlaylistChange::Current(_))
                    || (matches!(change, PlaylistChange::Finished(_))
                        && repeat == QueueRepeat::One);
                let choice = if same
                    && let (Some(edition), Some(rendition)) =
                        (run.launch_edition, run.launch_rendition)
                {
                    Some((
                        self.exact(
                            tx,
                            current,
                            run.current_item,
                            edition,
                            rendition,
                        )
                        .await?,
                        run.current_entry,
                    ))
                } else if same {
                    let order = Order {
                        entries: Some(vec![run.current_entry]),
                        tracks: vec![run.current_item],
                    };
                    self.turn(tx, &order, 0, false).await?.map(|mut turn| {
                        turn.index = current;
                        (turn, run.current_entry)
                    })
                } else {
                    let back = matches!(change, PlaylistChange::Previous(_));
                    let found = if start < count {
                        self.from_run(
                            tx,
                            id,
                            start,
                            count,
                            back,
                            selected.is_some(),
                        )
                        .await?
                    } else {
                        None
                    };
                    if found.is_none()
                        && wrap
                        && selected.is_none()
                        && !(back && start == count - 1)
                    {
                        self.from_run(
                            tx,
                            id,
                            if back { count - 1 } else { 0 },
                            count,
                            back,
                            false,
                        )
                        .await?
                    } else {
                        found
                    }
                };
                let Some((turn, entry)) = choice else {
                    if matches!(
                        change,
                        PlaylistChange::Next(_) | PlaylistChange::Finished(_)
                    ) {
                        if self.queue.is_some() {
                            sqlx::query!("UPDATE ferrex.catalog_play_queues SET finished=true,position_ms=0,
                               updated_at=clock_timestamp(),sequence=sequence+1 WHERE listening_station=$1 AND lease_id=$2",
                               self.station,id).execute(&mut *tx).await?;
                        }
                        sqlx::query!("DELETE FROM ferrex.catalog_playlist_places b USING ferrex.catalog_playlist_runs r
                              WHERE r.station=b.station AND r.occurrence=$1 AND b.started_at<=r.started_at
                                AND b.viewer IS NOT DISTINCT FROM CASE WHEN r.shared THEN NULL ELSE r.starter END",id)
                            .execute(&mut *tx).await?;
                        let deleted=sqlx::query!("DELETE FROM ferrex.catalog_playlist_runs WHERE occurrence=$1",id)
                            .execute(&mut *tx).await?;
                        if deleted.rows_affected() != 1 {
                            return Err(conflict());
                        }
                    } else if matches!(change, PlaylistChange::Current(_)) {
                        return Err(conflict());
                    }
                    return Ok(None);
                };
                let occurrence = if matches!(change, PlaylistChange::Current(_))
                {
                    if run.media != turn.file {
                        return Err(conflict());
                    }
                    id
                } else {
                    let occurrence = Uuid::new_v4();
                    let slot =
                        i32::try_from(turn.index + 1).map_err(|_| invalid())?;
                    let applied=sqlx::query!("UPDATE ferrex.catalog_playlist_runs
                        SET slot=$2,occurrence=$3,media=$4,touched_at=clock_timestamp(),
                        prior_session=NULL,prior_ms=0,launch_edition=$5,launch_rendition=$6 WHERE occurrence=$1",
                        id,slot,occurrence,turn.file,turn.manifest.edition.0,turn.manifest.rendition.0).execute(&mut *tx).await?;
                    if applied.rows_affected() != 1 {
                        return Err(conflict());
                    }
                    if let Some(q) = self.queue {
                        let updated=sqlx::query!(
                            "UPDATE ferrex.catalog_play_queues
                                SET sequence=sequence+1,lease_id=$3,active_item=$4,cursor_index=$5,
                                    manifest_revision=$6,position_ms=0,finished=false,updated_at=clock_timestamp()
                              WHERE queue_key=$1 AND lease_id=$2 AND synchronized AND listening_station=$7
                                AND items[$5+1]=$4",
                            q.key,id,occurrence,turn.manifest.target.item.0,slot-1,
                            turn.manifest.revision,self.station
                        ).execute(&mut *tx).await?;
                        if updated.rows_affected() != 1 {
                            return Err(conflict());
                        }
                    }
                    occurrence
                };
                (turn, entry, occurrence, count, None)
            }
        };
        let part = &turn.manifest.parts[0];
        let duration_ms = match part.extent {
            Extent::Whole => part.duration_ms,
            Extent::Segment { start_ms, end_ms } => Some(end_ms - start_ms),
            Extent::Shared { .. } => return Err(invalid()),
        };
        let position_ms = bookmark
            .filter(|(i, file, ms)| {
                *i == turn.index
                    && *file == turn.file
                    && duration_ms.is_none_or(|d| *ms < d)
            })
            .map_or(0, |b| b.2);
        Ok(Some(PlaylistProgramme {
            occurrence,
            entry,
            file: turn.file,
            target: turn.manifest.target,
            rendition: turn.manifest.rendition,
            title: turn.title,
            name: self.name.clone(),
            personal_queue: self.queue.is_some(),
            previous: wrap || turn.index > 0,
            next: wrap || turn.index + 1 < count,
            shared: self.shared,
            record_listens: self.listens,
            duration_ms,
            position_ms,
        }))
    }
}
