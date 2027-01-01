use super::*;
use ProgrammeCommand as Command;

impl PostgresChannelRepository {
    /// Exit, logout and cross-kind takeover may release a channel after
    /// source access has been revoked. Never disclose its entries here.
    pub(in super::super) async fn release_programme_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<bool> {
        let Some(mut record) = load(tx, owner, id).await? else {
            return Ok(false);
        };
        if record.session.status == ChannelSessionStatus::Playing {
            record.session.status = ChannelSessionStatus::Paused;
        }
        record.session.ticket = None;
        record.session.revision =
            record.session.revision.checked_add(1).ok_or_else(|| {
                conflict("channel_session_revision_exhausted")
            })?;
        record.save(tx, owner).await?;
        Ok(true)
    }

    pub(super) async fn control_programme(
        &self,
        viewer: &Viewer,
        tx: &mut Transaction<'_, Postgres>,
        selection: presence::Selection,
        id: Uuid,
        mut request: ProgrammeControl,
        stop_at_boundary: bool,
    ) -> Result<ProgrammeReply> {
        let owner = viewer.owner;
        let mut mode = selection.mode.clone();
        let exit =
            matches!(request.command, Command::Exit { observation: None });
        if request.device_id.is_nil()
            || mode.revision != request.expected_mode_revision
        {
            return Err(conflict("channel_mode_revision_changed"));
        }
        // A mode previously used by a video-only client is still the
        // same single selection. Cross-kind changes need an explicit
        // release or a confirmed takeover, just like personal channels.
        if let Command::AcquireIdle { channel_id } = request.command {
            selection
                .require_idle(request.expected_mode_revision)
                .map_err(conflict)?;
            request.command = Command::TakeOver { channel_id };
        }
        if matches!(
            request.command,
            Command::Advance {
                reason: ChannelAdvanceReason::Unavailable,
                ..
            } | Command::Switch { .. }
        ) {
            return Err(invalid("use_explicit_channel_navigation"));
        }
        if let Some(previous) =
            mode.active_channel_id.filter(|current| *current != id)
        {
            if !matches!(request.command, Command::TakeOver{channel_id} if channel_id==id)
            {
                return Err(conflict("channel_switch_required"));
            }
            // The mode lock protects the cursor in the same transaction.
            if !self.release_programme_on(tx, owner, previous).await? {
                if Self::personal_kind_on(tx, owner, previous).await? {
                    self.release_personal_on(tx, owner, previous).await?;
                } else {
                    let mut finite =
                        self.connected_finite_on(tx, owner, previous).await?;
                    finite.session.ticket = None;
                    if finite.session.status == ChannelSessionStatus::Playing {
                        finite.session.status = ChannelSessionStatus::Paused;
                    }
                    finite.session.revision =
                        finite.session.revision.checked_add(1).ok_or_else(
                            || conflict("channel_session_revision_exhausted"),
                        )?;
                    self.store(owner, &finite, tx).await?;
                }
            }
        }
        let mut record = if exit && mode.active_channel_id == Some(id) {
            load(tx, owner, id).await?.ok_or_else(not_found)?
        } else {
            viewer.read(tx, id).await?
        };
        if request.expected_definition_revision
            != Some(record.definition.revision)
            || request.expected_session_revision
                != Some(record.session.revision)
        {
            return Err(conflict("channel_revision_changed"));
        }
        if record.session.status == ChannelSessionStatus::Exhausted
            && matches!(
                request.command,
                Command::Start { .. } | Command::TakeOver { .. }
            )
            && record.session.lineup.definition_revision
                != record.definition.revision
        {
            let revision = record.session.revision;
            record.install();
            record.session.revision = revision;
            viewer.permitted(tx, &record).await?;
        }
        if matches!(request.command, Command::ApplyUpcoming { .. }) {
            // Only an explicitly reviewed publish can replace a programme.
            return Err(invalid("review_programme_first"));
        }
        let previous = record
            .session
            .lineup
            .entries
            .get(record.session.cursor)
            .map(|e| e.occurrence_id);
        let transition = apply_programme(
            &mut mode,
            std::slice::from_mut(&mut record.session),
            &request,
            if stop_at_boundary {
                CompletionDisposition::RetainContinuation
            } else {
                CompletionDisposition::AdvanceNormally
            },
        )
        .map_err(contract_error)?;
        interruption::retire(&mut record.session, previous)?;
        let mut answer = transition.response;
        if answer.session.is_some() {
            answer.session = Some(record.session.clone());
        }
        if let Some(ticket) = &answer.directive {
            // A target must still be present and reachable by the account
            // at the point of delivery. Catalog and ordinary opens perform
            // their own fresh source/version check before the decoder runs.
            if !interruption::playable(tx, ticket.media_id).await? {
                record.session.status = ChannelSessionStatus::NeedsAttention;
                answer.session = Some(record.session.clone());
                answer.directive = None;
            }
        }
        let presence = if let Some(ticket) = &answer.directive {
            Some(presence::Renderer::opening(ticket))
        } else if let Some(ticket) = &record.session.ticket
            && matches!(
                record.session.status,
                ChannelSessionStatus::Playing | ChannelSessionStatus::Paused
            )
        {
            Some(presence::Renderer::observed(ticket, &mode))
        } else {
            None
        };
        record.save(tx, owner).await?;
        presence::save(tx, owner, &mode, presence).await?;
        // The channel observation owns only its cursor. Audio and video
        // playback each already have an authorized per-account history
        // path. Replaying these commands must never deliver a second play.
        if exit {
            answer.session = None;
        } else if let Some(session) = &mut answer.session {
            viewer.project(tx, session).await?;
        }
        Ok(ProgrammeReply::Controlled(Box::new(answer)))
    }
}
