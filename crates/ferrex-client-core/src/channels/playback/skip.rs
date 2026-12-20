//! Move past a failed delivery without retrying the unplayable file.
//! A guide read can prepare only a skip. It cannot launch an engine,
//! manufacture progress, or take over another device's selection.
use super::*;

/// Bound to a single failed occurrence. Only an acknowledgement of the
/// user's explicit command can supply a playable directive.
pub struct ChannelGuideSkip {
    client: ChannelClient,
    session: ChannelSessionView,
    generation: u64,
    choices: Vec<(ChannelTune, Command)>,
}

impl std::fmt::Debug for ChannelGuideSkip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelGuideSkip").finish_non_exhaustive()
    }
}

impl ChannelGuideSkip {
    pub(in crate::channels) fn capture(
        client: &ChannelClient,
        doc: &ChannelSessionDocument,
        session: &ChannelSessionView,
    ) -> Option<Self> {
        if session.phase != ChannelPhase::NeedsAttention {
            return None;
        }
        let mut choices = Vec::new();
        let generation = match doc {
            ChannelSessionDocument::Finite(s) => {
                let ticket =
                    s.ticket.as_ref().filter(|t| t.lease_epoch.is_none())?;
                choices.push((
                    ChannelTune::SkipTitle,
                    Command::Fixed(ChannelCommand::Advance {
                        ticket: ticket.clone(),
                        observation: None,
                        reason: ChannelAdvanceReason::UserSkip,
                    }),
                ));
                ticket.server_generation
            }
            ChannelSessionDocument::Personal(s) => {
                let ticket = s
                    .ticket
                    .as_ref()
                    .filter(|t| t.ticket.lease_epoch.is_none())?;
                if client.support().item_navigation {
                    choices.push((
                        ChannelTune::SkipTitle,
                        Command::Personal(PersonalChannelCommand::NextItem {
                            ticket: ticket.clone(),
                            observation: None,
                        }),
                    ));
                }
                // A replay temporarily suspends the scheduler. It has no turn
                // to set aside until playback returns to the current position.
                if !s.replaying_item() {
                    choices.push((
                        ChannelTune::SkipTurn,
                        Command::Personal(PersonalChannelCommand::SkipTurn {
                            ticket: ticket.clone(),
                            observation: None,
                        }),
                    ));
                }
                ticket.ticket.server_generation
            }
        };
        (!choices.is_empty()).then(|| Self {
            client: client.clone(),
            session: session.clone(),
            generation,
            choices,
        })
    }

    fn current(&self, mode: &ChannelModeView) -> bool {
        mode.on_this_device
            && mode.active.as_ref() == Some(&self.session.channel_id)
            && mode.generation == self.generation
            && mode.sessions.contains(&self.session)
    }

    /// A title can be skipped without setting aside the rest of its turn.
    pub fn actions(&self, mode: &ChannelModeView) -> Vec<ChannelTune> {
        if !self.current(mode) {
            return Vec::new();
        }
        self.choices.iter().map(|(choice, _)| *choice).collect()
    }

    /// Capture the current mode and definition revisions on explicit confirmation.
    pub fn prepare(
        &self,
        grant: &FeatureGrant,
        operation: &str,
        device: &str,
        card: &ChannelCard,
        mode: &ChannelModeView,
        action: ChannelTune,
    ) -> Result<ChannelPlaybackCommand, Error> {
        if grant != &self.client.grant
            || !self.current(mode)
            || self.session.channel_id != card.id
            || self.session.kind != card.kind
        {
            return Err(Error::Stale);
        }
        let target = self.client.playback_target(device, card, mode)?;
        let (_, command) = self
            .choices
            .iter()
            .find(|(choice, _)| *choice == action)
            .ok_or(Error::Stale)?;
        target.prepare(operation, Intent::Tune(action), command.clone())
    }
}
