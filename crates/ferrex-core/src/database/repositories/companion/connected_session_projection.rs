//! Atomic controller/runtime projection and confirmed timeline observations.
use super::*;
use crate::domain::content_access::AuthorizedCorpus;
use std::{sync::OnceLock, time::Instant};

static CLOCK: OnceLock<(Uuid, Instant)> = OnceLock::new();

fn clock() -> (Uuid, u64) {
    let (id, origin) = CLOCK.get_or_init(|| (Uuid::now_v7(), Instant::now()));
    (
        *id,
        u64::try_from(origin.elapsed().as_micros()).unwrap_or(u64::MAX),
    )
}

impl PostgresCompanionRepository {
    pub async fn connected_session_projection(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        grant_id: Uuid,
    ) -> Result<SessionPlaybackProjection> {
        let (clock_id, received_at_us) = clock();
        let mut tx = self.connected_command_tx(actor).await?;
        let grant = self.connected_grant_on(&mut tx, actor, grant_id).await?;
        let receiver =
            Self::receiver(&mut tx, actor.owner_id, grant.target_incarnation)
                .await?;
        let mut projection = self
            .session_projection_on(&mut tx, actor, corpus, &receiver)
            .await?;
        Self::finish(tx, actor).await?;
        projection.server_clock = PlaybackClockSample {
            clock_id,
            received_at_us,
            sent_at_us: clock().1,
        };
        Ok(projection)
    }

    pub async fn own_connected_session_projection(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        incarnation: Uuid,
    ) -> Result<SessionPlaybackProjection> {
        let (clock_id, received_at_us) = clock();
        let mut tx = self.connected_command_tx(actor).await?;
        let receiver =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let mut projection = self
            .session_projection_on(&mut tx, actor, corpus, &receiver)
            .await?;
        Self::finish(tx, actor).await?;
        projection.server_clock = PlaybackClockSample {
            clock_id,
            received_at_us,
            sent_at_us: clock().1,
        };
        Ok(projection)
    }

    /// Authenticated account-scoped relay reads the same projection as HTTP.
    /// Callers supply only their bounded currently connected receiver set; no
    /// historical receipt payload is a source for live status.
    pub async fn connected_live_playback_states(
        &self,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        incarnations: &[Uuid],
    ) -> Result<Vec<(Uuid, crate::api::types::companion::live::PlaybackState)>>
    {
        if incarnations.len() > crate::domain::companion::MAX_RECEIVERS as usize
            || corpus.account_id() != actor.owner_id
        {
            return Err(CompanionError::Invalid("invalid_receiver_set"));
        }
        let mut tx = self.connected_command_tx(actor).await?;
        let mut states = vec![];
        for incarnation in incarnations {
            let receiver =
                match Self::receiver(&mut tx, actor.owner_id, *incarnation)
                    .await
                {
                    Ok(receiver) => receiver,
                    // A disconnected socket can briefly outlive a retired row.
                    // Do not suppress the other receivers for that stale peer.
                    Err(CompanionError::NotFound) => continue,
                    Err(error) => return Err(error),
                };
            if Self::presence(&mut tx, actor.owner_id, &receiver)
                .await?
                .state
                != PresenceState::Fresh
            {
                continue;
            }
            let projection = match self
                .session_projection_on(&mut tx, actor, corpus, &receiver)
                .await
            {
                Ok(projection) => projection,
                // A local-epoch transition or revoked/unavailable context must
                // not be restamped as fresh status. Existing authority reads
                // and native publication resolve that boundary.
                Err(CompanionError::Conflict(_) | CompanionError::NotFound) => {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let observation = projection.observation;
            states.push((
                *incarnation,
                crate::api::types::companion::live::PlaybackState {
                    native_observation_revision: observation
                        .native_observation_revision,
                    sequence: observation.sequence,
                    generation: observation.fence.local_generation,
                    control_epoch: observation.fence.control_epoch,
                    context: observation.context,
                    state: observation.state,
                    position: observation.position,
                    volume: observation.volume,
                    audio_tracks: observation.audio_tracks,
                    subtitle_tracks: observation.subtitle_tracks,
                    selected_audio: observation.selected_audio,
                    selected_subtitle: observation.selected_subtitle,
                    capabilities: observation.capabilities,
                    session: projection.session.map(|session| {
                        PlaybackSessionFence {
                            id: session.id,
                            ownership_revision: session.ownership_revision,
                        }
                    }),
                },
            ));
        }
        Self::finish(tx, actor).await?;
        Ok(states)
    }

    async fn session_projection_on(
        &self,
        tx: &mut Tx<'_>,
        actor: CompanionActor,
        corpus: &AuthorizedCorpus,
        receiver: &ReceiverRow,
    ) -> Result<SessionPlaybackProjection> {
        if corpus.account_id() != actor.owner_id {
            return Err(CompanionError::NotFound);
        }
        let observation =
            Self::snapshot_on(tx, actor.owner_id, receiver.incarnation).await?;
        self.connected_context(
            tx,
            actor.owner_id,
            receiver,
            observation.context.as_ref(),
        )
        .await?;
        let session = Self::active_playback_session_on(
            tx,
            actor.owner_id,
            receiver.incarnation,
        )
        .await?;
        for context in [
            observation.context.as_ref(),
            session.as_ref().map(|s| &s.context),
        ]
        .into_iter()
        .flatten()
        {
            let allowed: bool = sqlx::query_scalar(
                "SELECT content_account_can_read_media($1,$2)",
            )
            .bind(actor.owner_id)
            .bind(context.media_id().as_uuid())
            .fetch_one(&mut **tx)
            .await?;
            if !allowed {
                return Err(CompanionError::NotFound);
            }
        }
        let executor_instance_id = sqlx::query_scalar("SELECT executor_instance_id FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2")
            .bind(actor.owner_id).bind(receiver.incarnation).fetch_optional(&mut **tx).await?;
        let (clock_id, now) = clock();
        let timeline = if let Some(session) = &session {
            let raw: Option<Value> = sqlx::query_scalar("SELECT timeline FROM companion_session_timelines WHERE owner_id=$1 AND session_id=$2 AND incarnation=$3 AND clock_id=$4")
                .bind(actor.owner_id).bind(session.id).bind(receiver.incarnation).bind(clock_id).fetch_optional(&mut **tx).await?;
            raw.map(serde_json::from_value::<Option<PlaybackTimeline>>)
                .transpose()?
                .flatten()
        } else {
            None
        };
        // Consequential operation observations may replace the snapshot before
        // publishing a new timeline. Never pair their facts with an old anchor.
        let timeline = timeline.filter(|timeline| {
            matches!(
                observation.state,
                RuntimeState::Paused | RuntimeState::Ended
            ) && timeline.rate_ppm == 0
                && observation.position.as_ref().is_some_and(|position| {
                    position.position_ms.checked_mul(1_000)
                        == Some(timeline.position_us)
                })
        });
        let blocker =
            Self::active_execution_blocker_on(tx, actor.owner_id, receiver)
                .await?;
        Ok(SessionPlaybackProjection {
            version: PLAYBACK_SESSION_VERSION,
            output: PlaybackOutputBinding {
                client_device_id: receiver.client_device_id,
                incarnation: receiver.incarnation,
                executor_instance_id,
                fence: observation.fence.clone(),
                ownership_revision: session
                    .as_ref()
                    .map(|s| s.ownership_revision),
            },
            session,
            observation,
            timeline,
            blocker,
            server_clock: PlaybackClockSample {
                clock_id,
                received_at_us: now,
                sent_at_us: now,
            },
        })
    }

    pub(in super::super) async fn record_session_timeline(
        tx: &mut Tx<'_>,
        owner: Uuid,
        session: &PlaybackSession,
        state: RuntimeState,
        position: Option<&ConfirmedPosition>,
    ) -> Result<()> {
        let old: Option<i64> = sqlx::query_scalar("SELECT revision FROM companion_session_timelines WHERE owner_id=$1 AND session_id=$2")
            .bind(owner).bind(session.id).fetch_optional(&mut **tx).await?;
        let revision = old
            .map_or(Some(1), |old| old.checked_add(1))
            .ok_or(CompanionError::Capacity)?;
        let (clock_id, anchor_time_us) = clock();
        // Existing native observations do not report actual playback speed.
        // Preserve the observation revision while withholding extrapolation for
        // running/seeking/loading output, rather than inventing a 1x rate.
        let timeline =
            if matches!(state, RuntimeState::Paused | RuntimeState::Ended) {
                position
                    .map(|position| {
                        let position_us = position
                            .position_ms
                            .checked_mul(1_000)
                            .ok_or(CompanionError::Invalid(
                                "timeline_position_overflow",
                            ))?;
                        Ok::<_, CompanionError>(PlaybackTimeline {
                            revision: revision as u64,
                            clock_id,
                            anchor_time_us,
                            position_us,
                            rate_ppm: 0,
                            uncertainty_us: None,
                        })
                    })
                    .transpose()?
            } else {
                None
            };
        sqlx::query("INSERT INTO companion_session_timelines(owner_id,session_id,incarnation,clock_id,revision,timeline) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(owner_id,session_id) DO UPDATE SET incarnation=EXCLUDED.incarnation,clock_id=EXCLUDED.clock_id,revision=EXCLUDED.revision,timeline=EXCLUDED.timeline,updated_at=clock_timestamp()")
            .bind(owner).bind(session.id).bind(session.owner_incarnation).bind(clock_id).bind(revision).bind(serde_json::to_value(timeline)?)
            .execute(&mut **tx).await?;
        Ok(())
    }
}
