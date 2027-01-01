//! A local decoder can be absent from the shared roster (a downloaded
//! file or a tuner). The remote screen can still be selected, but taking
//! this output must go through the usual save-and-switch confirmation.
use super::*;

#[derive(Clone, Copy)]
pub(crate) enum Arrival {
    Group(DeviceRoute),
    Move(DeviceKey, DeviceSession),
}

impl Arrival {
    fn target(&self) -> DeviceKey {
        match self {
            Self::Group(route) => route.to,
            Self::Move(to, _) => *to,
        }
    }

    /// A selection is only a pointer. Check the exact source, cut, room,
    /// target screen and admission authority again after the dialog.
    pub(crate) fn current(&self, state: &State) -> bool {
        let Some(you) = state.remote.you.filter(|key| *key == self.target())
        else {
            return false;
        };
        if !state.is_authenticated
            || !state.remote.linked
            || party::active(state)
            || party::admitting(state)
            || busy(state)
            || confirming(state)
            || state.remote.controller.staged.is_some()
        {
            return false;
        }
        let Some(here) = targeting::seat(state, you) else {
            return false;
        };
        if here.group().is_some() || here.state.session.is_some() {
            return false;
        }
        let Some(from) = selected_device(state).filter(|s| s.key != you) else {
            return false;
        };
        let controls = device_controls(you, Some(from), here, false);
        match self {
            Self::Group(route) => {
                route.from == from.key
                    && route.replacing.is_none()
                    && route.action != DeviceOperation::Remove
                    && controls.allows(route)
            }
            Self::Move(_, expected) => {
                controls.transfer == Some(expected.id)
                    && from.state.session.as_ref().map(DeviceSession::from)
                        == Some(*expected)
            }
        }
    }

    pub(crate) fn finish(self, state: &mut State) -> Task<DomainMessage> {
        if !self.current(state) || !state.domains.player.state.idle() {
            state.remote.controller.notice = Some(
                "The selected playback changed. Choose a device again.".into(),
            );
            state.remote.controller.open = true;
            return Task::none();
        }
        match self {
            Self::Group(route) => request_route(state, route, true),
            Self::Move(to, expected) => {
                update(state, Message::MoveTo { to, expected })
            }
        }
    }

    pub(super) fn ask(self, state: &mut State) -> Option<Task<DomainMessage>> {
        if Some(self.target()) != state.remote.you
            || !state.domains.player.state.has_internal_session()
        {
            return None;
        }
        if let Self::Group(route) = self
            && (route.action == DeviceOperation::Remove
                || route.replacing.is_some())
        {
            return None;
        }
        if let Self::Move(to, _) = self
            && targeting::seat(state, to)
                .is_some_and(|d| d.state.session.is_some())
        {
            return None;
        }
        let name = selected_device(state)
            .and_then(|d| targeting::source_id(state, d.key))
            .and_then(|id| {
                targeting::choices(state).iter().find(|c| c.id == id)
            })
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "the selected device".into());
        if self.current(state)
            && crate::domains::ui::playback_ui::orders::admit_here(
                state, self, name,
            )
        {
            return Some(update(state, Message::CloseController));
        }
        state.remote.controller.notice = Some(
            "Local playback is changing. Check this screen and try again."
                .into(),
        );
        Some(Task::none())
    }

    pub(crate) fn moving(self) -> bool {
        !matches!(
            self,
            Self::Group(DeviceRoute {
                action: DeviceOperation::Add,
                ..
            })
        )
    }
}
