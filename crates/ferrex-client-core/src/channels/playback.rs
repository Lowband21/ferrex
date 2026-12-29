//! Play is an explicit, versioned transition. A passive document has no
//! path to an engine. Only a correlated acknowledgement can carry a load.
use super::*;
mod control;
mod lineup;
pub use lineup::ChannelPlaybackLineup;
mod response_checks;
mod skip;
pub use skip::ChannelGuideSkip;

/// The action shown in the guide, bound to a particular mode and session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelTune {
    /// First play, or restart of an exhausted finite lineup.
    Start,
    /// Resume the saved occurrence, respecting the server's near-end policy.
    Resume,
    /// Preserve a cold selection on this device and change channel.
    Switch,
    /// Attempt to resume a saved foreign selection after an idle admission.
    AcquireIdle,
    /// User confirmed moving the active account to this device.
    TakeOver,
    /// Skip one failed item after confirming in the guide.
    SkipTitle,
    /// Set aside the remainder of a failed turn for later.
    SkipTurn,
    /// Release a cold selection without claiming an observation.
    Exit,
}

/// Only measured engine progress can be submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelSample {
    /// Generation of the engine launch.
    pub engine: u64,
    /// Increasing callback sequence within this generation.
    pub sequence: u64,
    /// Confirmed position.
    pub position_ms: u64,
    /// Confirmed duration when known.
    pub duration_ms: Option<u64>,
}

/// Controls for one acknowledged playing occurrence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelControl {
    /// Keep this occurrence selected.
    Checkpoint,
    /// Pause while retaining the engine.
    Pause,
    /// Resume the same paused engine.
    Resume,
    /// Natural end of the actual stream.
    Ended,
    /// User navigation, never natural completion.
    Next,
    /// Navigate to a previously delivered occurrence.
    Previous,
    /// Skip the rest of the turn or the last lineup entry.
    SkipTurn,
    /// No native playback could be established.
    LoadFailed,
    /// Close playback and release the account's active channel.
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Intent {
    Tune(ChannelTune),
    Apply,
    Control(ChannelControl),
}

impl Intent {
    fn loads(self) -> bool {
        matches!(
            self,
            Self::Tune(
                ChannelTune::Start
                    | ChannelTune::Resume
                    | ChannelTune::Switch
                    | ChannelTune::AcquireIdle
                    | ChannelTune::TakeOver
                    | ChannelTune::SkipTitle
                    | ChannelTune::SkipTurn
            ) | Self::Control(
                ChannelControl::Next
                    | ChannelControl::Previous
                    | ChannelControl::SkipTurn
                    | ChannelControl::Ended
                    | ChannelControl::Resume
            )
        )
    }
}

#[derive(Debug, Clone)]
struct Target {
    client: ChannelClient,
    channel: Uuid,
    device: Uuid,
    kind: ChannelKind,
    mode: u64,
    generation: u64,
    session: u64,
    definition: u64,
}

#[derive(Clone)]
enum Command {
    Fixed(ChannelCommand),
    Personal(PersonalChannelCommand),
}

/// Immutable operation with exact body and acknowledgement checks. Retrying
/// reuses this handle. No transient engine event can change its bytes.
#[derive(Clone)]
pub struct ChannelPlaybackCommand {
    target: Target,
    operation: Uuid,
    request: FeatureRequest,
    intent: Intent,
    previous: Option<ChannelPlaybackDirective>,
    sample: Option<ChannelSample>,
}

/// A sanitized response. Only a new directive can populate `load`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlaybackView {
    /// The server's updated playback state.
    pub session: ChannelSessionView,
    /// New media to resolve on this grant, if the server just ordered a load.
    pub load: Option<ContentId>,
    /// Start of the new directive. Never synthesize an observation from it.
    pub start_ms: u64,
    /// Forward navigation is explicitly available.
    pub can_next: bool,
    /// Backward navigation is explicitly available.
    pub can_previous: bool,
    /// End a whole turn without reporting a completion.
    pub can_skip_turn: bool,
    /// An owned selection can be released without another observation.
    pub can_exit: bool,
}

/// Receipt state. The execution ticket remains private to this module.
#[derive(Clone)]
pub struct ChannelPlayback {
    target: Target,
    view: ChannelPlaybackView,
    lineup: Option<ChannelPlaybackLineup>,
    ticket: Option<ChannelPlaybackDirective>,
    last: Option<ChannelSample>,
}

impl std::fmt::Debug for ChannelPlaybackCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelPlaybackCommand")
            .field("intent", &self.intent)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ChannelPlayback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelPlayback")
            .field("phase", &self.view.session.phase)
            .finish_non_exhaustive()
    }
}

impl Target {
    fn prepare(
        &self,
        operation: &str,
        intent: Intent,
        command: Command,
    ) -> Result<ChannelPlaybackCommand, Error> {
        let command_id = id(operation)?;
        let post = FeatureRequest::new(
            FeatureMethod::Post,
            format!("{MODE}/commands"),
            MAX_BYTES,
        );
        let body = match command {
            Command::Fixed(command) if self.kind == ChannelKind::Finite => post
                .with_body(&ChannelCommandRequest {
                    command_id,
                    device_id: self.device,
                    expected_mode_revision: self.mode,
                    expected_session_revision: Some(self.session),
                    expected_definition_revision: Some(self.definition),
                    command,
                })?,
            Command::Personal(command)
                if self.kind == ChannelKind::Personal =>
            {
                post.with_body(&PersonalChannelCommandRequest {
                    command_id,
                    device_id: self.device,
                    expected_mode_revision: self.mode,
                    expected_session_revision: Some(self.session),
                    expected_definition_revision: Some(self.definition),
                    command,
                })?
            }
            _ => return Err(Error::Invalid),
        };
        Ok(ChannelPlaybackCommand {
            target: self.clone(),
            operation: command_id,
            request: self.client.negotiate(body),
            intent,
            previous: None,
            sample: None,
        })
    }
}

impl ChannelClient {
    fn playback_target(
        &self,
        device: &str,
        card: &ChannelCard,
        mode: &ChannelModeView,
    ) -> Result<Target, Error> {
        if card.archived || card.unavailable {
            return Err(Error::Stale);
        }
        let row = mode
            .sessions
            .iter()
            .find(|r| r.channel_id == card.id && r.kind == card.kind)
            .ok_or(Error::Stale)?;
        let channel = self.base(&ChannelBase {
            id: card.id.clone(),
            kind: card.kind,
            revision: card.revision,
        })?;
        Ok(Target {
            client: self.clone(),
            channel,
            device: id(device)?,
            kind: card.kind,
            mode: mode.revision,
            generation: mode.generation,
            session: row.revision,
            definition: card.revision,
        })
    }

    /// Account ownership, start and switch require distinct user actions.
    /// This path is for a cold player only. An engine already in progress
    /// must be released through its own playback handle.
    pub fn tune(
        &self,
        operation: &str,
        device: &str,
        card: &ChannelCard,
        mode: &ChannelModeView,
        action: ChannelTune,
    ) -> Result<ChannelPlaybackCommand, Error> {
        let mut target = self.playback_target(device, card, mode)?;
        let channel_id = target.channel;
        let active = mode.active.as_deref();
        let same = active == Some(&card.id);
        let other = active.is_some() && !mode.on_this_device;
        let command = match action {
            ChannelTune::Exit if same && !other => (
                ChannelCommand::Exit { observation: None },
                PersonalChannelCommand::Exit { observation: None },
            ),
            ChannelTune::Start if active.is_none() || (same && !other) => (
                ChannelCommand::Start { channel_id },
                PersonalChannelCommand::Start { channel_id },
            ),
            ChannelTune::Resume if active.is_none() || (same && !other) => (
                ChannelCommand::Resume { channel_id },
                PersonalChannelCommand::Resume { channel_id },
            ),
            ChannelTune::AcquireIdle if self.support().takeover && other => (
                ChannelCommand::AcquireIdle { channel_id },
                PersonalChannelCommand::AcquireIdle { channel_id },
            ),
            ChannelTune::TakeOver
                if self.support().takeover
                    && active.is_some()
                    && (other || !same) =>
            {
                (
                    ChannelCommand::TakeOver { channel_id },
                    PersonalChannelCommand::TakeOver { channel_id },
                )
            }
            ChannelTune::Switch if mode.on_this_device && !same => {
                let old = mode
                    .sessions
                    .iter()
                    .find(|r| {
                        Some(r.channel_id.as_str()) == active
                            && r.kind == card.kind
                    })
                    .ok_or(Error::Stale)?;
                target.session = old.revision;
                (
                    ChannelCommand::Switch {
                        channel_id,
                        observation: None,
                    },
                    PersonalChannelCommand::Switch {
                        channel_id,
                        observation: None,
                    },
                )
            }
            _ => return Err(Error::Stale),
        };
        target.prepare(
            operation,
            Intent::Tune(action),
            match card.kind {
                ChannelKind::Finite => Command::Fixed(command.0),
                ChannelKind::Personal => Command::Personal(command.1),
            },
        )
    }

    /// Require the very session whose order was reviewed. Entries can move
    /// by occurrence, never title or media identity.
    pub fn edit_upcoming(
        &self,
        operation: &str,
        device: &str,
        card: &ChannelCard,
        mode: &ChannelModeView,
        programme: &ChannelSessionProgramme,
        order: &[String],
    ) -> Result<ChannelPlaybackCommand, Error> {
        let target = self.playback_target(device, card, mode)?;
        if card.kind != ChannelKind::Finite
            || programme.session.channel_id != card.id
            || !mode.sessions.contains(&programme.session)
            || programme.session.phase == ChannelPhase::Exhausted
            || (mode.active.is_some() && !mode.on_this_device)
            || order.len() > CHANNEL_MAX_ENTRIES
        {
            return Err(Error::Stale);
        }
        if programme.can_move_first && order.is_empty() {
            return Err(Error::Invalid);
        }
        let mut available = programme
            .current
            .iter()
            .filter(|_| programme.can_move_first)
            .chain(programme.remaining.iter());
        let mut unique = HashSet::new();
        let occurrence_ids = order
            .iter()
            .map(|key| {
                if !unique.insert(key)
                    || !available.clone().any(|row| &row.key == key)
                {
                    return Err(Error::Invalid);
                }
                id(key)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if available.any(|row| row.locked && !unique.contains(&row.key)) {
            return Err(Error::Invalid);
        }
        target.prepare(
            operation,
            Intent::Apply,
            Command::Fixed(ChannelCommand::ApplyUpcoming {
                channel_id: target.channel,
                occurrence_ids,
            }),
        )
    }
}

impl ChannelPlaybackCommand {
    /// Same operation and exact bytes, under the same grant.
    pub fn request(
        &self,
        grant: &FeatureGrant,
    ) -> Result<FeatureRequest, Error> {
        if &self.target.client.grant != grant {
            return Err(Error::Stale);
        }
        Ok(self.request.clone())
    }
}
