//! A bound viewing has two separate decisions. Its most recent sample owns
//! live Resume. Only closure of that viewing can add a historical watch.
use super::*;
use crate::database::repositories::transaction_retry::{
    TransactionIsolation, retry_transaction,
};

/// Computed by the server for the selected presentation. This value never
/// comes from an observation or from the client's copy of the cues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrdinaryEnding {
    pub file_id: Uuid,
    /// Revision of the physical presentation, independent of review edits.
    pub revision: Uuid,
    pub duration_ms: u64,
    pub finish_at_ms: u64,
    pub first_roll_ms: Option<u64>,
}

/// The viewer selected a file. Recalculating the ending on a retry or
/// quality switch must not change the command or its pinned decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EndingSource {
    file_id: Uuid,
    source_revision: Uuid,
    duration_ms: u64,
}

impl OrdinaryEnding {
    pub(super) fn source(self) -> EndingSource {
        EndingSource {
            file_id: self.file_id,
            source_revision: self.revision,
            duration_ms: self.duration_ms,
        }
    }

    fn valid(&self) -> bool {
        // Zero is a permitted percentage fallback for a configured server.
        // Every real credit interval starts before the end of the file.
        (1..=i64::MAX as u64).contains(&self.duration_ms)
            && self.finish_at_ms <= self.duration_ms
            && self.first_roll_ms.is_none_or(|ms| ms < self.duration_ms)
    }

    fn compatible_clock(&self, duration: u64) -> bool {
        ferrex_model::playback::cues::compatible_duration(
            self.duration_ms,
            duration,
        )
    }

    fn finished(&self, position: u64, duration: u64) -> bool {
        if self.compatible_clock(duration) {
            position >= self.finish_at_ms
        } else {
            WatchObservationIntent::Heartbeat.qualifies_completion(
                position,
                Some(duration),
                PostgresWatchStatusRepository::watch_policy(),
            )
        }
    }
}

impl ViewingRow {
    pub(super) fn ending(&self) -> Option<OrdinaryEnding> {
        Some(OrdinaryEnding {
            file_id: self.ending_file_id?,
            revision: self.ending_revision?,
            duration_ms: self.ending_duration_ms? as u64,
            finish_at_ms: self.finish_at_ms? as u64,
            first_roll_ms: self.first_roll_ms.map(|v| v as u64),
        })
    }
}

pub(super) async fn current_cut_on(
    tx: &mut Tx<'_>,
    media: MediaID,
    ending: OrdinaryEnding,
) -> Result<bool> {
    // resolve_on has already checked library authority and current identity.
    // Recheck the physical file and lock just the map and file for this write.
    Ok(sqlx::query_scalar!(
        r#"SELECT p.file_id FROM playback_markers p
           JOIN media_files f ON f.id=p.file_id AND f.media_id=p.media_id
             AND f.is_available AND f.tombstoned_at IS NULL
           JOIN ferrex.playback_marker_sources s ON s.file_id=f.id AND s.media_id=f.media_id
           WHERE p.file_id=$1 AND p.source_revision=$2 AND NOT p.stale
             AND p.media_id=$3 AND p.duration_ms=$4
           FOR SHARE OF p,f"#,
        ending.file_id,
        ending.revision,
        media.as_uuid(),
        signed(ending.duration_ms)?
    )
    .fetch_optional(&mut **tx)
    .await?
    .is_some())
}

pub(super) async fn bind_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    viewing: Uuid,
    end: OrdinaryEnding,
) -> Result<()> {
    sqlx::query!(
        r#"UPDATE watch_viewings v SET ending_file_id=$3,ending_revision=$4,
               ending_duration_ms=$5,finish_at_ms=$6,first_roll_ms=$7,
               ending_watch_revision=coalesce(v.ending_watch_revision,(
                   SELECT m.revision FROM watch_ordinary_mutations m
                   WHERE m.owner_id=v.owner_id AND m.canonical_media_key=v.canonical_media_key
               ),0),last_report_at=clock_timestamp()
           WHERE v.owner_id=$1 AND v.viewing_id=$2"#,
        owner,
        viewing,
        end.file_id,
        end.revision,
        signed(end.duration_ms)?,
        signed(end.finish_at_ms)?,
        end.first_roll_ms.map(signed).transpose()?
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn record_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    row: &ViewingRow,
    key: CanonicalMediaKey,
) -> Result<bool> {
    let applied = sqlx::query!(
        r#"INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,
                                    count_contribution,status_contribution,viewing_id)
           VALUES($1,$2,$3,$4,'completion',1,true,$5) ON CONFLICT DO NOTHING"#,
        owner,
        Uuid::now_v7(),
        &row.canonical_media_key,
        &row.media_id,
        row.viewing_id
    )
    .execute(&mut **tx)
    .await?
    .rows_affected() > 0;
    if applied {
        project_on(tx, owner, key).await?;
    }
    Ok(applied)
}

/// Replacement and idle expiry consume the last accepted sample in place.
/// No synthetic Stop, new bookmark timestamp or new ordinary mutation.
pub(super) async fn retire_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    row: &ViewingRow,
) -> Result<()> {
    if row.playback_closed {
        return Ok(());
    }
    let owner = corpus.account_id();
    let mut recorded = false;
    if let Some(end) = row.ending()
        && row.has_confirmed_sample
        && !row.completion_recorded
        && row.current_watch_revision
        && let Some(duration) = row.duration_ms
        && end.finished(unsigned(row.position_ms)?, unsigned(duration)?)
    {
        let media: MediaID = serde_json::from_value(row.media_id.clone())?;
        // A removed/hidden title or a reassignment can only retire the
        // delivery. Propagate database errors so the job can retry.
        match resolve_on(tx, corpus, media).await {
            Ok((current, key))
                if current == media
                    && key.storage_key() == row.canonical_media_key
                    && current_cut_on(tx, media, end).await? =>
            {
                recorded = record_on(tx, owner, row, key).await?;
            }
            Ok(_)
            | Err(MediaError::NotFound(_))
            | Err(MediaError::InvalidMedia(_))
            | Err(MediaError::Conflict(_)) => {}
            Err(error) => return Err(error),
        }
    }
    sqlx::query!(
        r#"UPDATE watch_viewings SET playback_closed=true,revision=revision+1,
                  completion_recorded=completion_recorded OR $3
           WHERE owner_id=$1 AND viewing_id=$2"#,
        owner,
        row.viewing_id,
        recorded
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A new playback on this device replaces its previous mapped title. Close
/// other direct deliveries of this title when handing off to or from a
/// mapped one. Otherwise an old percentage-based Stop could clear a late
/// bookmark. Keep the selected quality switch and separate channel clocks.
pub(super) async fn retire_replaced_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    device: Uuid,
    key: CanonicalMediaKey,
    keep: Option<Uuid>,
    mapped: bool,
) -> Result<()> {
    let owner = corpus.account_id();
    let ids = sqlx::query_scalar!(
        r#"SELECT viewing_id FROM watch_viewings
           WHERE owner_id=$1 AND device_id IS NOT NULL AND channel_id IS NULL
             AND channel_screen IS NULL AND progress_policy='ordinary'
             AND viewing_id IS DISTINCT FROM $4 AND NOT playback_closed
             AND ((ending_file_id IS NOT NULL AND (device_id=$2 OR canonical_media_key=$3))
                   OR ($5::boolean AND canonical_media_key=$3))
           ORDER BY viewing_id FOR UPDATE"#,
        owner,
        device,
        key.storage_key(),
        keep,
        mapped
    )
    .fetch_all(&mut **tx)
    .await?;
    for id in ids {
        let row = viewing_on(tx, owner, id).await?;
        retire_on(tx, corpus, &row).await?;
    }
    Ok(())
}

pub(super) async fn apply_on(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    row: &ViewingRow,
    end: OrdinaryEnding,
    sample: &ConfirmedObservation,
    media: MediaID,
    key: CanonicalMediaKey,
) -> Result<ObservationResult> {
    if row.expired
        || !row.current_watch_revision
        || !current_cut_on(tx, media, end).await?
    {
        return Err(conflict("watch_stale_observation"));
    }
    let owner = corpus.account_id();
    if sample.intent == WatchObservationIntent::Skip {
        // An internal control carries counters, never a decoder position.
        let revision = sqlx::query_scalar!(
            r#"UPDATE watch_viewings SET revision=revision+1,
                      local_engine_generation=$3,event_sequence=$4
               WHERE owner_id=$1 AND viewing_id=$2 RETURNING revision"#,
            owner,
            row.viewing_id,
            signed(sample.local_engine_generation)?,
            signed(sample.event_sequence)?
        )
        .fetch_one(&mut **tx)
        .await?;
        return Ok(ObservationResult {
            viewing_revision: unsigned(revision)?,
            ordinary_revision: 0,
            completion_applied: false,
            playback_closed: false,
        });
    }

    let duration = sample
        .duration_ms
        .or(row.duration_ms.map(unsigned).transpose()?)
        .unwrap_or(end.duration_ms);
    let position = sample.position_ms;
    if position > duration {
        return Err(invalid("watch_observation_bounds"));
    }
    let closed = matches!(
        sample.intent,
        WatchObservationIntent::Eof | WatchObservationIntent::Stop
    );
    let finished = sample.intent == WatchObservationIntent::Eof
        || end.finished(position, duration);
    let mut prepared = prepare_target_on(tx, corpus, media).await?;
    if finished {
        mark_ordinary_on(tx, owner, &prepared, position, Some(duration))
            .await?;
    } else if position == 0 {
        clear_ordinary_on(tx, owner, &prepared).await?;
    } else {
        prepared.progress.position = position as f32 / 1000.;
        prepared.progress.duration = duration as f32 / 1000.;
        let mapped =
            end.compatible_clock(duration)
                .then_some(progress::PendingEnding {
                    file_id: end.file_id,
                    source_revision: end.revision,
                    reached_credits: end
                        .first_roll_ms
                        .is_some_and(|roll| position >= roll),
                });
        PostgresWatchStatusRepository::apply_prepared_on(
            tx, owner, &prepared, mapped,
        )
        .await?;
    }
    let ordinary_revision =
        bump_ordinary_on(tx, owner, key, None, Some(row.viewing_id)).await?;
    let applied = closed
        && finished
        && !row.completion_recorded
        && record_on(tx, owner, row, key).await?;
    let revision = sqlx::query_scalar!(
        r#"UPDATE watch_viewings SET local_engine_generation=$3,event_sequence=$4,
                  position_ms=$5,duration_ms=$6,completion_recorded=$7,playback_closed=$8,
                  ending_watch_revision=$9,revision=revision+1,
                  last_report_at=clock_timestamp(),last_confirmed_at=clock_timestamp()
           WHERE owner_id=$1 AND viewing_id=$2 RETURNING revision"#,
        owner,
        row.viewing_id,
        signed(sample.local_engine_generation)?,
        signed(sample.event_sequence)?,
        signed(position)?,
        signed(duration)?,
        applied,
        closed,
        signed(ordinary_revision)?
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(ObservationResult {
        viewing_revision: unsigned(revision)?,
        ordinary_revision,
        completion_applied: applied,
        playback_closed: closed,
    })
}

/// The command receipt stores the immutable binding. On each delivery,
/// including retries, the same transaction checks the proposed position
/// and whether the viewing has already contributed its watch.
#[derive(Clone, Debug)]
pub struct FileViewingStart {
    pub binding: OrdinaryViewingBinding,
    /// Only an active bookmark may authorize automatic Resume.
    pub cue_resume_ms: Option<u64>,
    /// A completed title requires the explicit Play from last position action.
    pub cue_last_ms: Option<u64>,
    pub completion_recorded: bool,
    pub item_revision: u64,
}

struct StoredPosition {
    position_ms: u64,
    pending: bool,
}

impl PostgresWatchStatusRepository {
    /// A cold Home card can request a late seek before the client learns
    /// that a server permits ordinary Resume beyond 95% or inside a minute.
    /// Only confirm its current direct bookmark, never a completed position,
    /// a channel sample, or a point that requires a physical revision.
    async fn percentage_resume_on(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        media: MediaID,
        file: Uuid,
        point: u64,
    ) -> Result<Option<u64>> {
        let policy = Self::watch_policy();
        if point == 0
            || (policy.completion_threshold <= DEFAULT_COMPLETION_THRESHOLD
                && policy.resume_min_remaining_seconds
                    >= DEFAULT_RESUME_MIN_REMAINING_SECONDS)
        {
            return Ok(None);
        }
        let libraries: Vec<_> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        // Choose the latest logical or file alias before checking eligibility.
        // The playback source view excludes ambiguous multi-episode files.
        let saved = sqlx::query!(
            r#"SELECT r.position AS "position!",r.duration AS "duration!",
                      r.ending_file_id AS "ending_file_id?",s.duration AS "clock?"
               FROM (
                   SELECT w.position,w.duration,w.ending_file_id,w.last_watched,w.media_uuid=$2 AS logical
                   FROM user_resume_movies w
                   WHERE $4::boolean AND w.user_id=$1 AND w.media_type=0
                     AND w.media_uuid IN ($2,$3)
                     AND EXISTS (SELECT FROM movie_references m WHERE m.id=$2 AND m.file_id=$3)
                   UNION ALL
                   SELECT e.position,e.duration,e.ending_file_id,e.last_watched,true
                   FROM ferrex.episode_resume_history e
                   WHERE NOT $4 AND e.user_id=$1 AND e.episode_id=$2
                     AND e.file_id=$3 AND NOT e.is_completed
               ) r
               JOIN ferrex.playback_marker_sources s
                 ON s.media_id=$2 AND s.file_id=$3 AND s.is_movie=$4 AND s.library_id=ANY($5)
               ORDER BY r.last_watched DESC,r.logical DESC LIMIT 1"#,
            corpus.account_id(),
            media.as_uuid(),
            file,
            matches!(media, MediaID::Movie(_)),
            &libraries
        )
        .fetch_optional(&mut **tx)
        .await?;
        Ok(saved
            .filter(|r| {
                r.ending_file_id.is_none()
                    && r.position.is_finite()
                    && r.duration.is_finite()
                    && (f64::from(r.position) * 1000.).round() as u64 == point
                    && policy.is_resume_eligible(r.position, r.duration)
                    && !WatchResumePolicy::default()
                        .is_resume_eligible(r.position, r.duration)
                    && r.clock.is_none_or(|seconds| {
                        ferrex_model::playback::cues::compatible_duration(
                            (seconds * 1000.).round() as u64,
                            (f64::from(r.duration) * 1000.).round() as u64,
                        )
                    })
            })
            .map(|_| point))
    }

    pub async fn begin_ordinary_with_ending(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        request: &BeginOrdinaryViewingRequest,
        ending: &OrdinaryEnding,
    ) -> Result<OrdinaryViewingBinding> {
        self.begin_ordinary_for_file(
            corpus,
            device,
            request,
            ending.file_id,
            Some(*ending),
            None,
        )
        .await
        .map(|issued| issued.binding)
    }

    /// Verify a proposed automatic seek under the same account and source
    /// locks as delivery issuance, including when a start receipt is replayed.
    /// The proposal is read-only and never becomes a watch observation.
    pub async fn begin_ordinary_for_file(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        request: &BeginOrdinaryViewingRequest,
        file_id: Uuid,
        ending: Option<OrdinaryEnding>,
        cue_resume_ms: Option<u64>,
    ) -> Result<FileViewingStart> {
        if ending.is_some_and(|end| !end.valid()) {
            return Err(invalid("watch_ending_bounds"));
        }
        let selected = SelectedFile { file_id, ending };
        retry_transaction(
            &self.pool,
            TransactionIsolation::ReadCommitted,
            "watch_retry",
            |tx| {
                let corpus = corpus.clone();
                let request = request.clone();
                Box::pin(async move {
                    let (binding, pinned) = begin_screen_on(
                        tx, &corpus, device, &request, None, Some(selected),
                    ).await?;
                    let (cue_resume_ms, cue_last_ms) = if let (Some(point), Some(end)) =
                        (cue_resume_ms, pinned)
                        && request.intent == OrdinaryViewingStartIntent::Resume
                        && request.resume_viewing_id.is_none()
                        && point > 0
                        && point < end.duration_ms
                        && let Some(stored) = Self::last_position_on(
                            tx,
                            corpus.account_id(),
                            binding.media_id,
                            binding.canonical_media_key,
                            end.file_id,
                            end.revision,
                        ).await?
                        // Resume projections store single-precision seconds.
                        && stored.position_ms > 0
                        && stored.position_ms < end.duration_ms
                        && stored.position_ms.abs_diff(point) <= 10
                    {
                        if stored.pending {
                            let eligible = Self::is_resume_eligible(
                                &Self::watch_policy(),
                                stored.position_ms as f32 / 1000.,
                                end.duration_ms as f32 / 1000.,
                                true,
                            );
                            (eligible.then_some(point), None)
                        } else {
                            (None, Some(point))
                        }
                    } else if let Some(point) = cue_resume_ms
                        && pinned.is_none()
                        && ending.is_none()
                        && request.intent == OrdinaryViewingStartIntent::Resume
                        && request.resume_viewing_id.is_none()
                    {
                        let resume = Self::percentage_resume_on(
                            tx, &corpus, binding.media_id, file_id, point,
                        ).await?;
                        (resume, None)
                    } else {
                        (None, None)
                    };
                    // The previous viewing may have been retired as part
                    // of this start. Its completion changes the revision
                    // used by a later manual Finish on the new delivery.
                    let state = sqlx::query!(
                        r#"SELECT v.completion_recorded, coalesce(g.revision,0) AS "revision!"
                             FROM watch_viewings v
                             LEFT JOIN user_global_watch_state g ON g.owner_id=v.owner_id
                               AND g.canonical_media_key=v.canonical_media_key
                            WHERE v.owner_id=$1 AND v.viewing_id=$2"#,
                        corpus.account_id(), binding.viewing_id
                    )
                    .fetch_one(&mut **tx)
                    .await?;
                    Ok(FileViewingStart {
                        binding,
                        cue_resume_ms,
                        cue_last_ms,
                        completion_recorded: state.completion_recorded,
                        item_revision: unsigned(state.revision)?,
                    })
                })
            },
        )
        .await
    }

    /// A paused player can renew its own live delivery. No sample, order
    /// counter, watch revision, completion or activity timestamp is created.
    pub async fn renew_ordinary_ending(
        &self,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        binding: &OrdinaryViewingBinding,
    ) -> Result<()> {
        let mut tx = self.identified_tx(corpus).await?;
        let owner = corpus.account_id();
        require_ready_on(&mut tx, owner).await?;
        let (media, key) =
            resolve_on(&mut tx, corpus, binding.media_id).await?;
        let row = viewing_on(&mut tx, owner, binding.viewing_id).await?;
        let end = row.ending().ok_or_else(|| conflict("watch_unbound"))?;
        if binding.version != 1
            || binding.progress_policy != ChannelProgressPolicy::Ordinary
            || binding.canonical_media_key != key
            || binding.media_id != media
            || binding.device_id != device
            || row.media_id != serde_json::to_value(media)?
            || row.canonical_media_key != key.storage_key()
            || row.device_id != Some(device)
            || row.delivery_id != Some(binding.delivery_id)
            || row.server_generation != signed(binding.server_generation)?
            || row.delivery_revision != signed(binding.revision)?
            || row.playback_closed
            || row.expired
            || !row.current_watch_revision
            || !current_cut_on(&mut tx, media, end).await?
        {
            return Err(conflict("watch_stale_observation"));
        }
        sqlx::query!(
            "UPDATE watch_viewings SET last_report_at=clock_timestamp()
             WHERE owner_id=$1 AND viewing_id=$2",
            owner,
            binding.viewing_id
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Scan the partial index without taking tuple locks before the account
    /// fence. Re-read each candidate (including its age and generation) under
    /// that fence. A concurrent renewal, Stop or manual edit wins.
    pub async fn expire_ordinary_endings(&self, limit: u32) -> Result<u64> {
        let due = sqlx::query!(
            r#"SELECT owner_id,viewing_id,server_generation FROM watch_viewings
               WHERE ending_file_id IS NOT NULL AND NOT playback_closed
                 AND last_report_at < statement_timestamp()-interval '10 minutes'
               ORDER BY last_report_at,owner_id,viewing_id LIMIT $1"#,
            i64::from(limit.min(256))
        )
        .fetch_all(&self.pool)
        .await?;
        let mut count = 0;
        for item in due {
            let mut tx = self.pool.begin().await?;
            let owner = item.owner_id;
            match Self::lock_watch_account(&mut tx, owner).await {
                Ok(()) => {}
                Err(MediaError::NotFound(_)) => continue,
                Err(error) => return Err(error),
            }
            let row = viewing_on(&mut tx, owner, item.viewing_id).await?;
            if row.expired
                && !row.playback_closed
                && row.server_generation == item.server_generation
            {
                match corpus_on(&mut tx, owner).await {
                    Ok(corpus) => retire_on(&mut tx, &corpus, &row).await?,
                    Err(MediaError::NotFound(_)) => {
                        // A disabled account cannot earn a watch or stall
                        // unrelated candidates at the head of the due index.
                        sqlx::query!(
                            "UPDATE watch_viewings SET playback_closed=true,revision=revision+1
                             WHERE owner_id=$1 AND viewing_id=$2",
                            owner,
                            item.viewing_id
                        )
                        .execute(&mut *tx)
                        .await?;
                    }
                    Err(error) => return Err(error),
                }
                count += 1;
            }
            tx.commit().await?;
        }
        Ok(count)
    }

    /// Details may offer this point even after completion. It is a real
    /// observation on this exact cut, independent of the Resume projection.
    pub async fn last_ordinary_position(
        &self,
        corpus: &AuthorizedCorpus,
        media: MediaID,
        file_id: Uuid,
        revision: Uuid,
    ) -> Result<Option<u64>> {
        let mut tx = self.identified_tx(corpus).await?;
        let owner = corpus.account_id();
        let (media, key) = resolve_on(&mut tx, corpus, media).await?;
        let point = Self::last_position_on(
            &mut tx, owner, media, key, file_id, revision,
        )
        .await?;
        tx.commit().await?;
        Ok(point.map(|stored| stored.position_ms))
    }

    async fn last_position_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        media: MediaID,
        key: CanonicalMediaKey,
        file_id: Uuid,
        revision: Uuid,
    ) -> Result<Option<StoredPosition>> {
        // Resolve the newest physical sample first. A manual Finish keeps
        // it for details but deletes its pending Resume projection. A later
        // Undo can restore that projection without creating a new sample.
        let point = sqlx::query!(
            r#"SELECT CASE WHEN abs(v.duration_ms-v.ending_duration_ms)
                                 <= least(v.ending_duration_ms/100,1000)
                           THEN v.position_ms END AS "point?",
                   EXISTS (SELECT FROM user_completed_media c
                         WHERE c.user_id=v.owner_id AND c.media_uuid=$6) AS "completed!",
                   (EXISTS (SELECT FROM user_watch_progress w
                         WHERE w.user_id=v.owner_id AND w.media_uuid=$6 AND w.ending_file_id=$2
                           AND w.ending_source_revision=$3
                           AND abs(w.position::float8*1000-v.position_ms)<=10)
                   OR EXISTS (SELECT FROM user_resume_movies r
                         WHERE r.user_id=v.owner_id AND r.media_uuid=$6 AND r.ending_file_id=$2
                           AND r.ending_source_revision=$3
                           AND abs(r.position::float8*1000-v.position_ms)<=10)
                   OR EXISTS (SELECT FROM episode_resume_history r
                         WHERE r.user_id=v.owner_id AND r.episode_id=$6
                           AND r.ending_file_id=$2 AND r.ending_source_revision=$3
                           AND NOT r.is_completed
                           AND abs(r.position::float8*1000-v.position_ms)<=10)) AS "pending!"
               FROM watch_viewings v
               JOIN playback_markers p ON p.file_id=v.ending_file_id AND p.source_revision=v.ending_revision
                 AND NOT p.stale AND p.media_id=$6 AND p.duration_ms=v.ending_duration_ms
               JOIN ferrex.playback_marker_sources s ON s.file_id=p.file_id AND s.media_id=p.media_id
               WHERE v.owner_id=$1 AND v.ending_file_id=$2 AND v.ending_revision=$3
                 AND v.canonical_media_key=$4 AND v.media_id=$5 AND v.last_confirmed_at IS NOT NULL
               ORDER BY v.last_confirmed_at DESC,v.viewing_id DESC LIMIT 1"#,
            owner,
            file_id,
            revision,
            key.storage_key(),
            serde_json::to_value(media)?,
            media.as_uuid()
        )
        .fetch_optional(&mut **tx)
        .await?;
        // Never substitute an older point for a newer, incompatible clock.
        let Some(row) = point.filter(|row| row.pending || row.completed) else {
            return Ok(None);
        };
        let Some(ms) = row.point else {
            return Ok(None);
        };
        Ok(Some(StoredPosition {
            position_ms: unsigned(ms)?,
            pending: row.pending,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_impossible_maps_and_keep_short_clock_checks_proportional() {
        let mut end = OrdinaryEnding {
            file_id: Uuid::now_v7(),
            revision: Uuid::now_v7(),
            duration_ms: 5_000,
            finish_at_ms: 4_200,
            first_roll_ms: Some(4_200),
        };
        assert!(end.valid());
        end.first_roll_ms = Some(end.duration_ms);
        assert!(!end.valid());
        end.first_roll_ms = None;
        end.finish_at_ms = 0;
        assert!(end.valid());
        end.finish_at_ms = 4_200;
        assert!(end.compatible_clock(5_010));
        assert!(!end.compatible_clock(5_750));
        assert!(!end.finished(4_199, 5_000));
        assert!(end.finished(4_200, 5_000));
        assert!(!PostgresWatchStatusRepository::is_resume_eligible(
            &WatchResumePolicy::default(),
            4.,
            5.,
            true,
        ));
        end.finish_at_ms = 5_001;
        assert!(!end.valid());
        end.duration_ms = 0;
        assert!(!end.valid());
    }
}
