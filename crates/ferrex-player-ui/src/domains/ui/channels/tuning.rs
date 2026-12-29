//! One explicit entry to playback for Home, the lineup and the turn board.
//! Keep the original caller and its captured version while Sync Play checks
//! for a live channel. Only an explicit local response runs a channel command.
//! Checkpoints, retained controls and retries never run through admission.
use super::{authoring::personal, *};
use crate::{
    common::messages::ContentTaskAuthority,
    domains::ui::playback_ui::origin::HomeChannelCaller,
};
use ferrex_core::api::types::sharing::ChannelProgress;

pub(super) enum Start {
    Lineup(ChannelCommand),
    ReviewedOrder(lineup::SavedOrder),
    Personal { resume: bool },
    MovePersonal,
    HomeLineup(Box<HomeStart<(ChannelDefinition, ChannelSession)>>),
    HomePersonal(Box<HomeStart<PersonalChannelSessionV2>>),
}

pub(super) struct HomeStart<T> {
    mode: NegotiatedChannelModeResponse,
    device: Uuid,
    caller: HomeChannelCaller,
    programme: T,
}

pub(crate) fn from_home(
    state: &mut State,
    mode: NegotiatedChannelModeResponse,
    definition: ChannelDocument,
    session: ChannelSessionDocument,
    device: Uuid,
    caller: HomeChannelCaller,
) -> Task<DomainMessage> {
    let id = caller.key().channel_id;
    if !personal_playback::home_action_available(state)
        || id.is_nil()
        || device.is_nil()
        || caller.for_admission(state, caller.key()).is_none()
    {
        return Task::none();
    }
    let start = match (definition, session) {
        (ChannelDocument::Finite(def), ChannelSessionDocument::Finite(s))
            if def.id == id && !def.archived && s.channel_id == id =>
        {
            Start::HomeLineup(Box::new(HomeStart {
                mode,
                device,
                caller,
                programme: (def, s),
            }))
        }
        (
            ChannelDocument::Personal(def),
            ChannelSessionDocument::Personal(s),
        ) if def.id == id && !def.archived && s.channel_id == id => {
            Start::HomePersonal(Box::new(HomeStart {
                mode,
                device,
                caller,
                programme: s,
            }))
        }
        _ => return Task::none(),
    };
    start.tune(state, id, false)
}

pub(crate) struct Pending {
    pub(crate) token: Uuid,
    confirmed_mode: Option<ChannelMode>,
    authority: ContentTaskAuthority,
    epoch: Uuid,
    attempt: u64,
    channel: Uuid,
    start: Start,
}

impl Pending {
    pub(crate) fn current(&self, state: &State, id: Uuid) -> bool {
        self.authority.is_current(state)
            && self.channel == id
            && self.confirmed_mode.as_ref().is_none_or(|confirmed| {
                personal_playback::authoritative_mode(
                    &state.domains.ui.state.channels,
                ) == confirmed
            })
            && self.epoch == state.domains.ui.state.channels.epoch
            && self.attempt == state.domains.player.state.playback_attempt
            && match &self.start {
                Start::HomeLineup(home) => home.caller.is_current(state),
                Start::HomePersonal(home) => home.caller.is_current(state),
                Start::ReviewedOrder(order) => {
                    state.domains.ui.state.channels.saved_order()
                        == Some(*order)
                }
                Start::Lineup(_) => {
                    state.domains.ui.state.channels.selected == Some(id)
                }
                Start::Personal { .. } | Start::MovePersonal => {
                    state.domains.ui.state.channels.personal.presentation.route
                        == personal::model::Route::Board(id)
                }
            }
    }

    pub(crate) fn local_refusal(
        &self,
        state: &State,
        idle: bool,
    ) -> Option<&'static str> {
        let channels = &state.domains.ui.state.channels;
        if channels.personal.guide.shared(self.channel) {
            return Some(
                "This channel needs Sync Play. Refresh the channel and check the server connection.",
            );
        }
        if idle
            || matches!(
                self.start,
                Start::Lineup(ChannelCommand::TakeOver { .. })
                    | Start::MovePersonal
            )
        {
            return None;
        }
        if channels.personal.takeover_offered(self.channel)
            || channels
                .takeover_offer
                .is_some_and(|(id, _)| id == self.channel)
        {
            return Some(
                "Another screen is using channel playback. Try Play again or choose Move playback here.",
            );
        }
        None
    }

    pub(crate) fn play(
        self,
        state: &mut State,
        idle: bool,
    ) -> Task<DomainMessage> {
        self.start.local(state, self.channel, idle)
    }
}

impl Start {
    pub(super) fn tune(
        self,
        state: &mut State,
        id: Uuid,
        alone: bool,
    ) -> Task<DomainMessage> {
        use crate::remote::party;
        if party::invitation(state) {
            return self.local(state, id, false);
        }
        let progress =
            state.domains.ui.state.channels.personal.guide.progress(id);
        if alone
            && progress != Some(ChannelProgress::Individual)
            && !matches!(self, Self::ReviewedOrder(_))
        {
            return Task::none();
        }
        let Some(authority) = ContentTaskAuthority::capture(state) else {
            return party::channel_unavailable(state);
        };
        let confirmed_mode = matches!(
            self,
            Self::MovePersonal | Self::Lineup(ChannelCommand::TakeOver { .. })
        )
        .then(|| {
            personal_playback::authoritative_mode(
                &state.domains.ui.state.channels,
            )
            .clone()
        });
        let pending = Box::new(Pending {
            token: Uuid::new_v4(),
            confirmed_mode,
            authority,
            epoch: state.domains.ui.state.channels.epoch,
            attempt: state.domains.player.state.playback_attempt,
            channel: id,
            start: self,
        });
        party::watch_channel(state, id, alone, pending)
    }

    fn local(
        self,
        state: &mut State,
        id: Uuid,
        idle: bool,
    ) -> Task<DomainMessage> {
        let channels = &state.domains.ui.state.channels;
        match self {
            Self::Lineup(_)
                if idle && foreign(&channels.mode.mode, channels.device_id) =>
            {
                send_command(
                    state,
                    ChannelCommand::AcquireIdle { channel_id: id },
                )
            }
            Self::Lineup(ChannelCommand::Switch { .. })
                if !crate::remote::party::invitation(state) =>
            {
                if personal_playback::selected_for_switch(state).is_some() {
                    personal_playback::start_finite(
                        state,
                        ChannelCommand::Start { channel_id: id },
                    )
                } else {
                    playback_bridge::switch(state, id)
                }
            }
            Self::Lineup(command) => send_command(state, command),
            Self::ReviewedOrder(_) => {
                send_command(state, ChannelCommand::Start { channel_id: id })
            }
            Self::MovePersonal if !idle => personal_root::update_local(
                state,
                personal::Message::TakeOver(id),
            ),
            Self::MovePersonal => personal_root::update_local(
                state,
                personal::Message::PlayIfIdle(id, true),
            ),
            Self::Personal { resume } => personal_root::update_local(
                state,
                if idle {
                    personal::Message::PlayIfIdle(id, resume)
                } else if resume {
                    personal::Message::Resume(id)
                } else {
                    personal::Message::Play(id)
                },
            ),
            Self::HomeLineup(home) => {
                let (definition, session) = home.programme;
                super::local_home(
                    state,
                    home.mode,
                    definition,
                    session,
                    home.device,
                    home.caller,
                    idle,
                )
            }
            Self::HomePersonal(home) => personal_playback::local_home(
                state,
                home.mode,
                home.programme,
                home.device,
                home.caller,
                idle,
            ),
        }
    }
}

pub(super) fn foreign(mode: &ChannelMode, device: Uuid) -> bool {
    mode.active_channel_id.is_some()
        && mode.device_id.is_some_and(|id| id != device)
}

pub(in crate::domains::ui) fn description(
    progress: ChannelProgress,
) -> &'static str {
    match progress {
        ChannelProgress::Shared => {
            "One saved place. Play joins anyone already watching. Everyone can control playback."
        }
        ChannelProgress::Individual => {
            "Play joins the first viewer, who controls playback. Guests keep their own place and can play separately."
        }
    }
}
