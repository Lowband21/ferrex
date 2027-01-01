//! Remember the ordered list and the exact occurrence. Checkpointing the
//! active lease advances its clock. Other devices and past leases cannot.
use super::*;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub async fn play_queue(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        action: &QueueAction,
    ) -> Result<QueueResponse> {
        if !action.valid() {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, family) = Self::snapshot_on(&mut tx, library).await?;
        if !matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo) {
            return Err(missing());
        }
        let account = corpus.account_id();
        let (id, expected, start) = match action {
            QueueAction::Remember {
                id,
                sequence,
                lease,
                content,
                at,
                repeat,
                order,
            } => {
                let grant=sqlx::query!(
                    "SELECT l.item_id,l.manifest_revision,l.playlist_station,l.playlist_listens FROM ferrex.catalog_leases l
                     JOIN ferrex.catalog_editions e ON e.library_id=l.library_id AND e.id=l.edition_id
                       AND e.item_id=l.item_id AND e.revision=l.manifest_revision
                     WHERE l.id=$1 AND l.playlist_occurrence IS NULL AND l.account_id=$2 AND l.library_id=$3 AND l.policy_revision=$4
                       AND l.corpus_revision=$5 AND l.expires_at>clock_timestamp() FOR SHARE OF l",
                    lease,account,library.0,corpus.policy_revision(),corpus.corpus_revision()
                ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
                let mode = match repeat {
                    QueueRepeat::Off => "off",
                    QueueRepeat::One => "one",
                    QueueRepeat::All => "all",
                };
                let index = i32::from(*at);
                let station = (family == LibraryFamily::Music)
                    .then(|| listening_station(*id, *lease, *sequence));
                if let Some(order) = order {
                    let items: Vec<Uuid> =
                        order.items.iter().map(|v| v.0).collect();
                    let original: Vec<i32> =
                        order.original.iter().map(|&v| i32::from(v)).collect();
                    if items[usize::from(*at)] != grant.item_id {
                        return Err(invalid());
                    }
                    let written=sqlx::query!(
                        "INSERT INTO ferrex.catalog_play_queues AS q
                          (account_id,library_id,id,sequence,content,lease_id,active_item,manifest_revision,
                           items,original,cursor_index,repeat_mode,playlist_station,playlist_listens,listening_station)
                         SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15
                         WHERE NOT EXISTS (SELECT FROM ferrex.catalog_queue_moves m
                            WHERE m.account_id=$1 AND m.library_id=$2 AND m.queue_id=$3)
                           AND NOT EXISTS (SELECT FROM unnest($9::uuid[]) r(id) LEFT JOIN ferrex.catalog_items i
                           ON i.library_id=$2 AND i.id=r.id AND i.kind IN ('tv.episode','film.movie','music.recording')
                           WHERE i.id IS NULL)
                         ON CONFLICT(account_id,library_id,id) DO UPDATE SET
                           sequence=excluded.sequence,content=excluded.content,lease_id=excluded.lease_id,
                           active_item=excluded.active_item,manifest_revision=excluded.manifest_revision,
                           items=excluded.items,original=excluded.original,cursor_index=excluded.cursor_index,
                           repeat_mode=excluded.repeat_mode,playlist_station=excluded.playlist_station,
                           listening_station=excluded.listening_station,
                           playlist_listens=excluded.playlist_listens,updated_at=clock_timestamp(),
                           position_ms=CASE WHEN q.lease_id=excluded.lease_id THEN q.position_ms END,
                           finished=(q.lease_id=excluded.lease_id AND q.finished)
                           WHERE q.sequence<excluded.sequence AND NOT q.synchronized",
                         account,library.0,id,*sequence,content,lease,grant.item_id,grant.manifest_revision,
                         &items,&original,index,mode,grant.playlist_station,grant.playlist_listens,station
                    ).execute(&mut *tx).await?.rows_affected();
                    if written == 0 {
                        return Err(conflict());
                    }
                    sqlx::query!(
                        "DELETE FROM ferrex.catalog_play_queues q WHERE q.account_id=$1 AND q.library_id=$2
                           AND q.id IN (SELECT id FROM ferrex.catalog_play_queues
                             WHERE account_id=$1 AND library_id=$2 AND (NOT synchronized OR updated_at<now()-interval '2 days')
                              ORDER BY updated_at DESC,id OFFSET 12)",
                        account,library.0
                    ).execute(&mut *tx).await?;
                } else {
                    // A normal transition only sends a new lease and index.
                    let written=sqlx::query!(
                        "UPDATE ferrex.catalog_play_queues SET
                            sequence=$4,lease_id=$6,active_item=$7,manifest_revision=$8,cursor_index=$9,
                            repeat_mode=$10,updated_at=clock_timestamp(),listening_station=$13,
                            position_ms=CASE WHEN lease_id=$6 THEN position_ms END,
                            finished=(lease_id=$6 AND finished)
                         WHERE account_id=$1 AND library_id=$2 AND id=$3 AND content=$5 AND sequence<$4
                            AND items[$9+1]=$7 AND playlist_station IS NOT DISTINCT FROM $11::uuid AND playlist_listens=$12 AND NOT synchronized",
                        account,library.0,id,*sequence,content,lease,grant.item_id,grant.manifest_revision,index,mode,grant.playlist_station,grant.playlist_listens,station
                    ).execute(&mut *tx).await?.rows_affected();
                    if written == 0 {
                        return Ok(QueueResponse::NeedOrder);
                    }
                }
                tx.commit().await?;
                return Ok(QueueResponse::Stored {
                    id: *id,
                    sequence: *sequence,
                });
            }
            QueueAction::Move {
                id,
                sequence,
                lease,
                successor,
                content,
                revision,
            } => {
                let answer = |position: i64| QueueResponse::Moved {
                    id: *id,
                    sequence: *sequence,
                    successor: *successor,
                    lease: *lease,
                    position_ms: position as u64,
                };
                // Retrying a lost acknowledgement can only address this
                // exact destination, while it still owns the same item.
                if let Some(position)=sqlx::query_scalar!(
                    r#"SELECT coalesce(q.position_ms,0) AS "ms!" FROM ferrex.catalog_queue_moves m
                        JOIN ferrex.catalog_play_queues q ON q.account_id=m.account_id AND q.library_id=m.library_id
                          AND q.id=m.successor AND q.lease_id=m.target_lease
                        JOIN ferrex.catalog_leases l ON l.id=q.lease_id AND l.expires_at>clock_timestamp()
                       WHERE m.account_id=$1 AND m.library_id=$2 AND m.queue_id=$3 AND m.sequence=$4
                         AND m.successor=$5 AND m.target_lease=$6 AND q.content=$7 AND q.sequence=1"#,
                    account,library.0,id,sequence,successor,lease,content
                ).fetch_optional(&mut *tx).await? {return Ok(answer(position));}
                // Lock the accepted source before reading the accrued sample.
                // A conflicting edit or device checkpoint aborts the transfer.
                let old=sqlx::query!(
                    r#"SELECT old.id AS "lease!",old.expires_at,
                              coalesce(old.continued_session,old.id) AS "history!",old.resume_rank,
                              coalesce(q.position_ms,0) AS "position!",
                              greatest(old.played_before_ms,coalesce(h.played_ms,0)) AS "earned!"
                         FROM ferrex.catalog_play_queues q
                         JOIN ferrex.catalog_leases old ON old.id=q.lease_id AND old.account_id=q.account_id
                           AND old.library_id=q.library_id AND old.item_id=q.active_item
                           AND old.manifest_revision=q.manifest_revision
                         JOIN ferrex.catalog_leases dest ON dest.id=$5 AND dest.account_id=old.account_id
                           AND dest.library_id=old.library_id AND dest.edition_id=old.edition_id
                           AND dest.item_id=old.item_id AND dest.manifest_revision=old.manifest_revision
                           AND dest.rendition_id=old.rendition_id AND dest.continued_session IS NULL
                           AND old.playlist_occurrence IS NULL AND dest.playlist_occurrence IS NULL
                           AND dest.playlist_station IS NOT DISTINCT FROM old.playlist_station
                           AND dest.playlist_listens=old.playlist_listens AND dest.playlist_revision=0
                           AND (dest.progress_revision IS NULL OR dest.progress_revision=$8)
                         JOIN ferrex.catalog_editions e ON e.library_id=dest.library_id
                           AND e.id=dest.edition_id AND e.revision=dest.manifest_revision
                         LEFT JOIN ferrex.catalog_positions p ON p.account_id=q.account_id AND p.library_id=q.library_id
                           AND p.item_id=q.active_item AND p.edition_id=dest.edition_id
                         LEFT JOIN ferrex.catalog_history h ON h.account_id=q.account_id
                           AND h.session_id=coalesce(old.continued_session,old.id)
                        WHERE q.account_id=$1 AND q.library_id=$2 AND q.id=$3 AND q.sequence=$4 AND NOT q.synchronized AND NOT q.finished AND dest.id<>old.id AND dest.expires_at>clock_timestamp() AND old.expires_at>clock_timestamp()
                          AND dest.policy_revision=$6 AND dest.corpus_revision=$7
                          AND old.policy_revision=$6 AND old.corpus_revision=$7 AND CASE WHEN dest.playlist_station IS NULL THEN coalesce(p.revision,0) ELSE 0 END=$8
                          AND NOT EXISTS (SELECT FROM ferrex.catalog_history past WHERE past.session_id=$5 AND past.account_id=$1)
                        FOR UPDATE OF old,dest,q"#,
                    account,library.0,id,sequence,lease,corpus.policy_revision(),corpus.corpus_revision(),revision
                ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                sqlx::query!("DELETE FROM ferrex.catalog_queue_moves WHERE account_id=$1 AND expires_at<=now()",
                    account).execute(&mut *tx).await?;
                let accepted=sqlx::query!(
                    "INSERT INTO ferrex.catalog_queue_moves(account_id,library_id,queue_id,sequence,successor,target_lease,expires_at)
                     VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
                    account,library.0,id,sequence,successor,lease,old.expires_at
                ).execute(&mut *tx).await?.rows_affected();
                if accepted != 1 {
                    return Err(conflict());
                }
                // Moving a play keeps its listening credit and its precedence
                // relative to the other outputs on this account.
                sqlx::query!("UPDATE ferrex.catalog_leases SET continued_session=$2,played_before_ms=$3,
                               resume_rank=coalesce(nullif($4::bigint,0),resume_rank) WHERE id=$1",
                    lease,old.history,old.earned,old.resume_rank).execute(&mut *tx).await?;
                sqlx::query!(
                    "DELETE FROM ferrex.catalog_leases WHERE id=$1",
                    old.lease
                )
                .execute(&mut *tx)
                .await?;
                sqlx::query!(
                    "UPDATE ferrex.catalog_play_queues SET id=$4,lease_id=$5,sequence=1,content=$6,listening_station=NULL,updated_at=clock_timestamp()
                      WHERE account_id=$1 AND library_id=$2 AND id=$3",
                    account,library.0,id,successor,lease,content
                ).execute(&mut *tx).await?;
                tx.commit().await?;
                return Ok(answer(old.position));
            }
            QueueAction::Switch {
                id,
                sequence,
                from,
                lease,
                revision,
                position_ms,
            } => {
                if family != LibraryFamily::Music {
                    return Err(missing());
                }
                let answer = |ms: i64| QueueResponse::Switched {
                    from: *from,
                    lease: *lease,
                    position_ms: ms as u64,
                };
                // Retrying a committed handoff cannot add time twice or
                // resurrect a retired destination.
                if let Some(ms) = sqlx::query_scalar!(
                    r#"SELECT switch_ms AS "ms!" FROM ferrex.catalog_leases
                        WHERE id=$1 AND switched_from=$2 AND account_id=$3 AND library_id=$4
                          AND policy_revision=$5 AND corpus_revision=$6 AND expires_at>clock_timestamp()"#,
                    lease,from,account,library.0,corpus.policy_revision(),corpus.corpus_revision()
                ).fetch_optional(&mut *tx).await? {
                    return Ok(answer(ms));
                }
                // Both sides are live resources for this login. A client
                // clock can seek, but only acknowledged samples earn time.
                let link=sqlx::query!(
                    r#"SELECT coalesce(src.continued_session,src.id) AS "history!",src.resume_rank,
                              greatest(src.played_before_ms,coalesce(h.played_ms,0)) AS "played!",
                              dst.item_id, dst.manifest_revision,
                              least($8::bigint,links.duration_ms - 1) AS "ms!"
                         FROM ferrex.catalog_leases src
                         JOIN ferrex.catalog_leases dst ON dst.id=$2 AND dst.account_id=src.account_id
                           AND dst.library_id=src.library_id AND dst.continued_session IS NULL
                         JOIN ferrex.catalog_recording_links links ON links.library_id=src.library_id
                           AND links.item_id=src.item_id AND links.related_id=dst.item_id AND links.aligned
                         JOIN ferrex.catalog_editions a ON a.library_id=src.library_id AND a.id=src.edition_id
                           AND a.item_id=src.item_id AND a.revision=src.manifest_revision
                         JOIN ferrex.catalog_editions b ON b.library_id=dst.library_id AND b.id=dst.edition_id
                           AND b.item_id=dst.item_id AND b.revision=dst.manifest_revision
                         LEFT JOIN ferrex.catalog_positions p ON p.account_id=dst.account_id AND p.library_id=dst.library_id
                           AND p.item_id=dst.item_id AND p.edition_id=dst.edition_id
                         LEFT JOIN ferrex.catalog_history h ON h.account_id=src.account_id
                           AND h.session_id=coalesce(src.continued_session,src.id)
                        WHERE src.id=$1 AND src.playlist_occurrence IS NULL AND dst.playlist_occurrence IS NULL
                          AND dst.playlist_station IS NOT DISTINCT FROM src.playlist_station
                          AND dst.playlist_listens=src.playlist_listens AND dst.playlist_revision=0
                          AND (dst.progress_revision IS NULL OR dst.progress_revision=$7) AND src.account_id=$3 AND src.library_id=$4 AND NOT coalesce(h.finished,false)
                          AND src.policy_revision=$5 AND dst.policy_revision=$5
                          AND src.corpus_revision=$6 AND dst.corpus_revision=$6
                          AND src.expires_at>clock_timestamp() AND dst.expires_at>clock_timestamp()
                          AND CASE WHEN dst.playlist_station IS NULL THEN coalesce(p.revision,0) ELSE 0 END=$7
                          AND NOT EXISTS (SELECT FROM ferrex.catalog_history past WHERE past.account_id=$3 AND past.session_id=$2)
                          AND NOT EXISTS (SELECT FROM ferrex.catalog_play_queues q WHERE q.account_id=$3 AND q.lease_id=$2)
                        FOR UPDATE OF src,dst"#,
                    from,lease,account,library.0,corpus.policy_revision(),corpus.corpus_revision(),revision,*position_ms as i64
                ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                sqlx::query!(
                    "UPDATE ferrex.catalog_leases
                        SET continued_session=$2,played_before_ms=$3,switched_from=$4,switch_ms=$5,
                            resume_rank=coalesce(nullif($6::bigint,0),resume_rank)
                      WHERE id=$1",
                    lease,link.history,link.played,from,link.ms,link.resume_rank
                ).execute(&mut *tx).await?;
                // The player need not have published an order before a
                // very early switch. Preserve an existing order at once
                // and require the next publication to send all edits.
                sqlx::query!(
                    "UPDATE ferrex.catalog_play_queues q
                        SET items[q.cursor_index+1]=$5,active_item=$5,lease_id=$6,listening_station=NULL,
                            manifest_revision=$7,position_ms=$8,sequence=$9,
                            content=$10,updated_at=clock_timestamp()
                      WHERE q.account_id=$1 AND q.library_id=$2 AND q.id=$3 AND q.lease_id=$4
                        AND q.sequence<$9",
                    account,library.0,id,from,link.item_id,lease,link.manifest_revision,link.ms,sequence,Uuid::new_v4()
                ).execute(&mut *tx).await?;
                sqlx::query!(
                    "DELETE FROM ferrex.catalog_leases WHERE id=$1",
                    from
                )
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                return Ok(answer(link.ms));
            }
            QueueAction::Latest => (None, None, 0),
            QueueAction::More {
                id,
                sequence,
                start,
                revision: base,
            } => {
                if *base != revision {
                    return Err(conflict());
                }
                (Some(*id), Some(*sequence), *start)
            }
        };
        let first = i32::from(start) + 1;
        let last = i32::from(start) + QUEUE_PAGE as i32;
        let Some(q)=sqlx::query!(
            r#"SELECT q.id,q.sequence,q.cursor_index,q.repeat_mode,q.finished,q.synchronized,q.playlist_station,q.playlist_listens,
                     cardinality(q.items) AS "total!",q.items[$5:$6] AS "items!",q.original[$5:$6] AS "original!",
                     CASE WHEN EXISTS (SELECT FROM ferrex.catalog_editions e
                        WHERE e.library_id=$2 AND e.item_id=q.active_item AND e.revision=q.manifest_revision)
                       THEN q.position_ms END AS "position?"
                 FROM ferrex.catalog_play_queues q
                WHERE q.account_id=$1 AND q.library_id=$2
                    AND (q.playlist_station IS NULL OR EXISTS(
                        SELECT FROM ferrex.readable_playlists($1,$2) p
                        WHERE p.station=q.playlist_station AND p.record_listens=q.playlist_listens))
                    AND ($3::uuid IS NULL OR q.id=$3 AND q.sequence=$4)
                ORDER BY q.updated_at DESC,q.id LIMIT 1"#,
            account,library.0,id,expected,first,last
        ).fetch_optional(&mut *tx).await? else {
            return if id.is_none(){Ok(QueueResponse::Empty)}else{Err(conflict())};
        };
        if q.items.is_empty() {
            return Err(conflict());
        }
        let mut titles=sqlx::query!(
            r#"SELECT x.id AS "id!",e.kind AS "kind!",e.title AS "title!",e.revision AS "revision!",
                      e.available AS "available!",a.revision AS "cover?",
                      CASE WHEN e.kind='tv.episode' THEN ferrex.catalog_gap_from(e.library_id,e.id) END AS "gap_from?"
                 FROM unnest($2::uuid[]) WITH ORDINALITY x(id,n)
                 JOIN ferrex.catalog_entries e ON e.library_id=$1 AND e.id=x.id
                 LEFT JOIN ferrex.catalog_artwork a ON a.library_id=$1 AND a.item_id=x.id AND a.slot='cover'
                ORDER BY x.n"#,library.0,&q.items
        ).fetch_all(&mut *tx).await?.into_iter().map(|r|Summary{
            target:ItemRef{library,item:ItemId(r.id)},kind:r.kind,title:r.title,
            revision:r.revision,available:r.available,cover_revision:r.cover,byline:None,gap_from:r.gap_from.map(ItemId),
        }).collect::<Vec<_>>();
        if titles.len() != q.items.len() {
            return Err(conflict());
        }
        Self::hide_titles_on(&mut tx, account, &mut titles).await?;
        Self::describe_music_on(&mut tx, &mut titles).await?;
        tx.commit().await?;
        Ok(QueueResponse::Window(QueueWindow {
            synchronized: q.synchronized,
            playlist: q.playlist_station.map(|station| PersonalPlaylist {
                station,
                record_listens: q.playlist_listens,
            }),
            library,
            id: q.id,
            sequence: q.sequence,
            revision,
            total: q.total as u16,
            start,
            at: q.cursor_index as u16,
            repeat: match q.repeat_mode.as_str() {
                "off" => QueueRepeat::Off,
                "all" => QueueRepeat::All,
                "one" => QueueRepeat::One,
                _ => return Err(invalid()),
            },
            position_ms: q.position.map(|n| n as u64),
            finished: q.finished,
            titles,
            original: q.original.into_iter().map(|v| v as u16).collect(),
        }))
    }
}
