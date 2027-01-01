//! Per-account listening and viewing facts. Authorization and edition
//! validation happen inside the same transaction as the position receipt.
use super::*;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub(super) async fn viewer_on(
        tx: &mut PgConnection,
        account: Uuid,
        target: ItemRef,
    ) -> Result<ViewerFacts> {
        let inherited_dialogue = sqlx::query_scalar!(
            r#"SELECT v.dialogue AS "dialogue!" FROM ferrex.catalog_placements child
               LEFT JOIN ferrex.catalog_placements parent
                 ON parent.library_id=child.library_id AND parent.child_id=child.parent_id AND parent.scheme='season'
               JOIN ferrex.catalog_viewers v ON v.account_id=$1 AND v.library_id=$2
                 AND v.item_id IN (child.parent_id,parent.parent_id)
               JOIN ferrex.catalog_items src ON src.library_id=v.library_id AND src.id=v.item_id
               WHERE child.library_id=$2 AND child.child_id=$3 AND v.dialogue IS NOT NULL
                 AND child.scheme IN ('story','absolute','season','episode','release','broadcast','disc','chronological')
               ORDER BY (child.scheme='episode' AND child.parent_id=v.item_id) DESC, (src.kind='tv.franchise'), v.item_id LIMIT 1"#,
            account, target.library.0, target.item.0
        ).fetch_optional(&mut *tx).await?;
        let row = sqlx::query!(
            "SELECT edit_revision, favorite, rating, plays, position_ms, finished, lyric_offset_ms, dialogue, watch_order, hide_episode_titles
              FROM ferrex.catalog_viewers WHERE account_id=$1 AND library_id=$2 AND item_id=$3",
            account, target.library.0, target.item.0
        ).fetch_optional(&mut *tx).await?;
        let mut viewer =
            row.map_or_else(ViewerFacts::default, |v| ViewerFacts {
                revision: v.edit_revision,
                favorite: v.favorite,
                rating: v.rating as u8,
                plays: v.plays as u64,
                position_ms: v.position_ms.map(|ms| ms as u64),
                finished: v.finished,
                lyric_offset_ms: v.lyric_offset_ms,
                dialogue: v.dialogue,
                watch_order: v.watch_order,
                hide_episode_titles: v.hide_episode_titles,
                inherited_dialogue: None,
            });
        // A completed episode is shared across confirmed versions. Position,
        // dialogue overrides, edits and CAS revisions stay with their own cut.
        let seen = sqlx::query!(
            r#"SELECT sum(v.plays)::bigint AS "plays?",bool_or(v.finished OR v.plays>0) AS "finished?"
                 FROM ferrex.catalog_watch_peers p JOIN ferrex.catalog_viewers v
                   ON v.account_id=$1 AND v.library_id=p.library_id AND v.item_id=p.peer_id
                WHERE p.library_id=$2 AND p.item_id=$3"#,
            account,target.library.0,target.item.0
        ).fetch_one(&mut *tx).await?;
        if let Some(plays) = seen.plays {
            viewer.plays = plays as u64;
        }
        viewer.finished |= seen.finished.unwrap_or(false);
        if let Some(shared)=sqlx::query!(r#"SELECT is_watched AS "watched!",completion_count AS "count!"
             FROM ferrex.shared_catalog_completions WHERE account_id=$1 AND library_id=$2 AND item_id=$3"#,
             account,target.library.0,target.item.0).fetch_optional(&mut *tx).await? {
            viewer.finished=shared.watched;
            viewer.plays=shared.count as u64;
        }
        viewer.inherited_dialogue = inherited_dialogue;
        Ok(viewer)
    }

    /// Updates are absolute, revision-checked and safe to retry on a lost
    /// reply. Playback never consumes a revision of the user's edits.
    pub async fn edit_viewer(
        &self,
        corpus: &AuthorizedCorpus,
        edit: &ViewerEdit,
    ) -> Result<Detail> {
        if !(0..i64::MAX).contains(&edit.revision)
            || edit.rating > 5
            || edit.lyric_offset_ms.unsigned_abs() > 30_000
        {
            return Err(invalid());
        }
        if edit.dialogue.as_deref().is_some_and(|value| {
            !crate::api::types::catalog::valid_dialogue(value)
        }) {
            return Err(invalid());
        }
        if edit
            .watch_order
            .as_deref()
            .is_some_and(|s| !crate::api::types::catalog::anime_order(s))
        {
            return Err(invalid());
        }
        let target = edit.target;
        let mut tx = self.authorized(corpus, target.library).await?;
        let account = corpus.account_id();
        let library = target.library.0;
        let item = target.item.0;
        if self.features.is_none_or(|f| f.anime)
            && Self::profile_viewer(&mut tx, account, target)
                .await?
                .is_some()
        {
            Self::save_profile(&mut tx, account, edit).await?;
            tx.commit().await?;
            return self.detail(corpus, target).await;
        }
        let affected = sqlx::query!(
            "INSERT INTO ferrex.catalog_viewers AS v
                (account_id,library_id,item_id,edit_revision,favorite,rating,lyric_offset_ms,dialogue,watch_order,order_chosen_at,hide_episode_titles)
             SELECT $1,$2,$3,1,$5,$6,$7,$8::text,$9::text,CASE WHEN $9::text IS NOT NULL THEN now() END,coalesce($10::boolean,false) FROM ferrex.catalog_items i
              WHERE i.library_id=$2 AND i.id=$3 AND i.family IN ('music','mixed_video')
                AND ($8::text IS NULL OR i.family='mixed_video')
                AND ($10::boolean IS NULL OR (i.family='mixed_video' AND i.kind='tv.series'))
                AND ($9::text IS NULL OR (i.family='mixed_video' AND i.kind IN ('tv.series','tv.franchise')
                    AND EXISTS (SELECT FROM ferrex.catalog_placements p WHERE p.library_id=$2 AND p.parent_id=$3 AND p.scheme=$9)))
                AND ($4::bigint=0 OR EXISTS (SELECT FROM ferrex.catalog_viewers old
                       WHERE old.account_id=$1 AND old.library_id=$2 AND old.item_id=$3))
             ON CONFLICT(account_id,library_id,item_id) DO UPDATE SET
                edit_revision=v.edit_revision+1,favorite=excluded.favorite,
                rating=excluded.rating,lyric_offset_ms=excluded.lyric_offset_ms,dialogue=excluded.dialogue,watch_order=coalesce(excluded.watch_order,v.watch_order),
                order_chosen_at=coalesce(excluded.order_chosen_at,v.order_chosen_at),
                hide_episode_titles=coalesce($10::boolean,v.hide_episode_titles)
             WHERE v.edit_revision=$4",
            account,library,item,edit.revision,edit.favorite,i16::from(edit.rating),edit.lyric_offset_ms,edit.dialogue.as_deref(),edit.watch_order.as_deref(),edit.hide_episode_titles
        ).execute(&mut *tx).await?.rows_affected();
        if affected == 0 {
            let saved = Self::viewer_on(&mut tx, account, target).await?;
            if saved.revision != edit.revision + 1
                || saved.favorite != edit.favorite
                || edit
                    .hide_episode_titles
                    .is_some_and(|hide| hide != saved.hide_episode_titles)
                || (edit.watch_order.is_some()
                    && saved.watch_order != edit.watch_order)
                || saved.dialogue != edit.dialogue
                || saved.rating != edit.rating
                || saved.lyric_offset_ms != edit.lyric_offset_ms
            {
                return Err(conflict());
            }
        }
        tx.commit().await?;
        self.detail(corpus, target).await
    }

    pub(super) fn earned(
        family: &str,
        manifest: &Manifest,
        elapsed: i64,
        finished: bool,
    ) -> bool {
        match family {
            "music" => {
                let duration =
                    manifest.parts.iter().try_fold(0_u64, |sum, part| {
                        let length = match part.extent {
                            Extent::Whole => part.duration_ms?,
                            Extent::Segment { start_ms, end_ms } => {
                                end_ms.checked_sub(start_ms)?
                            }
                            Extent::Shared { .. } => return None,
                        };
                        sum.checked_add(length)
                    });
                let threshold = duration
                    .map_or(240_000, |ms| ms.div_ceil(2).clamp(1, 240_000));
                elapsed >= threshold as i64
            }
            _ => finished,
        }
    }

    pub(super) async fn history_on(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: &PlaybackEvidence,
        manifest: &Manifest,
    ) -> Result<()> {
        Self::record_history(tx, corpus, command, evidence, manifest, true)
            .await
    }

    pub(super) async fn record_history(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: &PlaybackEvidence,
        manifest: &Manifest,
        owns_resume: bool,
    ) -> Result<()> {
        let b = &command.bookmark;
        let Locator::Time { offset_ms, .. } = b.location else {
            return Err(invalid());
        };
        let ms = i64::try_from(offset_ms).map_err(|_| invalid())?;
        if evidence.lease.is_nil() || (evidence.finished && ms != 0) {
            return Err(invalid());
        }
        let account = corpus.account_id();
        let library = b.target.library.0;
        let item = b.target.item.0;
        let accepted = sqlx::query!(
            "SELECT i.family,l.continued_session,l.played_before_ms,l.playlist_station,l.resume_rank FROM ferrex.catalog_leases l JOIN ferrex.catalog_items i
               ON i.library_id=l.library_id AND i.id=l.item_id
             WHERE l.id=$1 AND l.account_id=$2 AND l.library_id=$3 AND l.item_id=$4
               AND l.edition_id=$5 AND l.rendition_id=$6 AND l.manifest_revision=$7
               AND l.policy_revision=$8 AND l.corpus_revision=$9
               AND l.expires_at > clock_timestamp() FOR SHARE OF l",
            evidence.lease,account,library,item,b.edition.0,command.rendition.0,
            b.manifest_revision,corpus.policy_revision(),corpus.corpus_revision()
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        if !matches!(accepted.family.as_str(), "music" | "mixed_video") {
            return Ok(());
        }
        let elapsed = i64::try_from(evidence.played_ms.unwrap_or(0))
            .map_err(|_| invalid())?;
        if elapsed > 4 * 60 * 60 * 1000 {
            return Err(invalid());
        }
        let elapsed = elapsed
            .checked_add(accepted.played_before_ms)
            .ok_or_else(invalid)?;
        let history = accepted.continued_session.unwrap_or(evidence.lease);
        let earned = Self::earned(
            &accepted.family,
            manifest,
            elapsed,
            evidence.finished,
        );
        // The immutable receipt already deduplicates a retried command. The
        // history row also deduplicates distinct samples of a single listen.
        // Only a new open can count another play of the same recording.
        // Credit the item that began the listen even when the threshold
        // was reached after an aligned switch. The active lease still
        // owns delivery, its bookmark and the queue position.
        let origin = sqlx::query_scalar!(
            "INSERT INTO ferrex.catalog_history AS h
                (account_id,library_id,item_id,session_id,finished,played_ms)
             VALUES($1,$2,$3,$4,$5,$6)
             ON CONFLICT(account_id,session_id) DO UPDATE SET
               last_play=now(),finished=h.finished OR excluded.finished,
               played_ms=greatest(h.played_ms,excluded.played_ms)
             RETURNING h.item_id",
            account,
            library,
            item,
            history,
            evidence.finished,
            elapsed
        )
        .fetch_one(&mut *tx)
        .await?;
        let increment = if earned {
            sqlx::query!(
                "UPDATE ferrex.catalog_history SET counted_at=now()
                   WHERE account_id=$1 AND session_id=$2 AND counted_at IS NULL",
                account, history
            ).execute(&mut *tx).await?.rows_affected() as i64
        } else {
            0
        };
        // A scoped queue or a group owns its own place. Reflect a
        // listen in Recent and play counts without making Home offer
        // a personal Resume position that the item open cannot load.
        // Another device can be further along with a newer play. Count
        // this occurrence without changing its Resume position.
        let isolated = !owns_resume || accepted.playlist_station.is_some();
        // A title can have several editions. Each keeps its own position,
        // but only the latest active play supplies the shared title card.
        // Linked audio and video continue to credit the original item.
        sqlx::query!(
            "WITH clock AS (
                UPDATE ferrex.catalog_play_queues SET position_ms=$5,finished=$6,updated_at=clock_timestamp()
                 WHERE account_id=$1 AND library_id=$2 AND active_item=$3 AND lease_id=$7
             ), visibility AS (
                SELECT NOT $9 AND ($10::bigint=0 OR NOT EXISTS (
                    SELECT FROM ferrex.catalog_positions
                     WHERE account_id=$1 AND library_id=$2 AND item_id=$8 AND resume_rank>$10
                )) AS publish
             )
             INSERT INTO ferrex.catalog_viewers AS v
                (account_id,library_id,item_id,plays,last_play,position_ms,finished)
             SELECT $1,$2,$8,$4,now(),CASE WHEN publish THEN $5 END, publish AND $6
               FROM visibility WHERE true
             ON CONFLICT(account_id,library_id,item_id) DO UPDATE SET
                plays=v.plays+excluded.plays,last_play=excluded.last_play,
                position_ms=coalesce(excluded.position_ms,v.position_ms),
                finished=CASE WHEN excluded.position_ms IS NULL THEN v.finished ELSE excluded.finished END",
            account,library,item,increment,ms,evidence.finished,evidence.lease,origin,isolated,accepted.resume_rank
        ).execute(&mut *tx).await?;
        Ok(())
    }
}
