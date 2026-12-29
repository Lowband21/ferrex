//! Build observations with the exact acknowledged occurrence. An unavailable
//! sample remains absent, particularly after a failed load or a seek.
use super::*;

impl ChannelPlayback {
    /// Resolve only a fresh load. A checkpoint never relaunches the same title.
    pub fn view(&self) -> ChannelPlaybackView {
        self.view.clone()
    }

    /// Correlate an installed native player with its authenticated server
    /// directive without exposing the ticket, occurrence or viewing binding.
    pub fn renderer_id(&self) -> Option<String> {
        self.ticket.as_ref().map(|ticket| {
            response_checks::ticket(ticket).directive_id.to_string()
        })
    }

    /// Bind the next operation to this exact grant, observation and ticket.
    pub fn control(
        &self,
        operation: &str,
        action: ChannelControl,
        sample: Option<ChannelSample>,
    ) -> Result<ChannelPlaybackCommand, Error> {
        let paused = self.view.session.phase == ChannelPhase::Paused;
        let capabilities = self.target.client.support();
        if ((paused
            || matches!(
                action,
                ChannelControl::Resume | ChannelControl::LoadFailed
            ))
            && sample.is_some())
            || (matches!(
                action,
                ChannelControl::Ended
                    | ChannelControl::Pause
                    | ChannelControl::Checkpoint
            ) && sample.is_none())
            || (!matches!(
                self.view.session.phase,
                ChannelPhase::Playing | ChannelPhase::Paused
            ) && action != ChannelControl::Exit)
        {
            return Err(Error::Invalid);
        }
        if let Some(s) = sample
            && (s.duration_ms == Some(0)
                || s.duration_ms
                    .or(self.view.session.duration_ms)
                    .is_some_and(|d| s.position_ms > d)
                || self.last.is_some_and(|last| {
                    last.engine != s.engine || last.sequence >= s.sequence
                }))
        {
            return Err(Error::Stale);
        }
        let supported = match action {
            ChannelControl::Resume => paused && capabilities.retained_resume,
            ChannelControl::Pause => !paused && capabilities.retained_resume,
            ChannelControl::Next => self.view.can_next,
            ChannelControl::Previous => self.view.can_previous,
            ChannelControl::SkipTurn => self.view.can_skip_turn,
            // A decoder can lose its stream after an acknowledged checkpoint.
            // Failure has no observation and retains the current delivery.
            ChannelControl::LoadFailed => !paused,
            ChannelControl::Exit => self.view.can_exit,
            _ => true,
        };
        if !supported {
            return Err(Error::Unsupported);
        }
        let command = match (&self.ticket, action) {
            (None, ChannelControl::Exit) if sample.is_none() => match self
                .target
                .kind
            {
                ChannelKind::Finite => {
                    Command::Fixed(ChannelCommand::Exit { observation: None })
                }
                ChannelKind::Personal => {
                    Command::Personal(PersonalChannelCommand::Exit {
                        observation: None,
                    })
                }
            },
            (Some(ChannelPlaybackDirective::Finite(ticket)), _) => {
                Command::Fixed(fixed(ticket.clone(), action, sample)?)
            }
            (Some(ChannelPlaybackDirective::Personal(ticket)), _) => {
                Command::Personal(personal(ticket.clone(), action, sample)?)
            }
            _ => return Err(Error::Stale),
        };
        let mut prepared =
            self.target
                .prepare(operation, Intent::Control(action), command)?;
        prepared.previous = self.ticket.clone();
        prepared.sample = sample.or(self.last);
        Ok(prepared)
    }
}

fn fixed(
    ticket: ChannelPlaybackTicket,
    action: ChannelControl,
    sample: Option<ChannelSample>,
) -> Result<ChannelCommand, Error> {
    let observation = sample.map(|s| ChannelPlaybackObservation {
        ticket: ticket.clone(),
        local_engine_generation: s.engine,
        event_sequence: s.sequence,
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
    });
    Ok(match action {
        ChannelControl::Checkpoint => ChannelCommand::Checkpoint {
            observation: observation.ok_or(Error::Invalid)?,
        },
        ChannelControl::Pause => ChannelCommand::Pause {
            observation: observation.ok_or(Error::Invalid)?,
        },
        ChannelControl::Resume => ChannelCommand::ResumeRetained { ticket },
        ChannelControl::Ended => ChannelCommand::Advance {
            ticket,
            observation,
            reason: ChannelAdvanceReason::Eof,
        },
        ChannelControl::Next => ChannelCommand::NextItem {
            ticket,
            observation,
        },
        ChannelControl::Previous => ChannelCommand::PreviousItem {
            ticket,
            observation,
        },
        ChannelControl::Exit => ChannelCommand::Exit { observation },
        ChannelControl::LoadFailed => ChannelCommand::LoadFailed { ticket },
        ChannelControl::SkipTurn => ChannelCommand::Advance {
            ticket,
            observation,
            reason: ChannelAdvanceReason::UserSkip,
        },
    })
}

fn personal(
    ticket: PersonalChannelPlaybackTicket,
    action: ChannelControl,
    sample: Option<ChannelSample>,
) -> Result<PersonalChannelCommand, Error> {
    let observation = sample.map(|s| PersonalChannelPlaybackObservation {
        ticket: ticket.clone(),
        local_engine_generation: s.engine,
        event_sequence: s.sequence,
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
    });
    Ok(match action {
        ChannelControl::Checkpoint => PersonalChannelCommand::Checkpoint {
            observation: observation.ok_or(Error::Invalid)?,
        },
        ChannelControl::Pause => PersonalChannelCommand::Pause {
            observation: observation.ok_or(Error::Invalid)?,
        },
        ChannelControl::Resume => {
            PersonalChannelCommand::ResumeRetained { ticket }
        }
        ChannelControl::Ended => PersonalChannelCommand::CompleteItem {
            ticket,
            observation: observation.ok_or(Error::Invalid)?,
            reason: PersonalCompletionReason::Eof,
        },
        ChannelControl::Next => PersonalChannelCommand::NextItem {
            ticket,
            observation,
        },
        ChannelControl::Previous => PersonalChannelCommand::PreviousItem {
            ticket,
            observation,
        },
        ChannelControl::SkipTurn => PersonalChannelCommand::SkipTurn {
            ticket,
            observation,
        },
        ChannelControl::Exit => PersonalChannelCommand::Exit { observation },
        ChannelControl::LoadFailed => {
            PersonalChannelCommand::LoadFailed { ticket }
        }
    })
}
