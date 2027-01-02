//! One bounded live widget request. Action replies take the ordinary domain
//! route, but are admitted before production update by their one-use QA permit.
use super::super::native_geometry::{self, Observe, Report, Target};
use super::*;
use ferrex_player_ui::domains::ui::{
    home_rows, library_ui::LibraryUiMessage, views::library_surface::WideAction,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Purpose {
    Home,
    Details,
    Play,
    Return,
}
impl Purpose {
    fn button(self) -> Option<WideAction> {
        match self {
            Self::Details => Some(WideAction::Details),
            Self::Play => Some(WideAction::Play),
            _ => None,
        }
    }
}
struct Ack<T> {
    nonce: u16,
    issued: Instant,
    reply: Option<(Instant, T)>,
    intervened: bool,
}
impl<T> Ack<T> {
    fn new(nonce: u16) -> Self {
        Self {
            nonce,
            issued: Instant::now(),
            reply: None,
            intervened: false,
        }
    }
    fn record(&mut self, nonce: u16, reply: T) -> Result<(), String> {
        if nonce != self.nonce || self.reply.is_some() || self.expired() {
            return Err("wrong/duplicate/late native widget ACK".into());
        }
        self.reply = Some((Instant::now(), reply));
        Ok(())
    }
    fn expired(&self) -> bool {
        self.issued.elapsed() > native_geometry::FRESH
    }
    fn read(&self) -> Result<&T, String> {
        let (received, reply) =
            self.reply.as_ref().ok_or("native widget ACK missing")?;
        if self.expired()
            || received.elapsed() > native_geometry::FRESH
            || self.intervened
        {
            return Err("native action ACK lost immediate ownership".into());
        }
        Ok(reply)
    }
}
pub(super) struct Pending {
    purpose: Purpose,
    phase: Phase,
    target: Target,
    ack: Ack<native_geometry::ResultReport>,
}

impl Probe {
    pub(super) fn native_expired(&self) -> bool {
        self.native_pending
            .as_ref()
            .is_some_and(|pending| pending.ack.expired())
    }
    pub(super) fn native_request(
        &mut self,
        shared: &SharedProbe,
        state: &State,
        purpose: Purpose,
    ) -> Result<Task<DomainMessage>, String> {
        if let Some(pending) = &self.native_pending {
            if pending.ack.expired() {
                return Err("native widget ACK deadline".into());
            }
            return Ok(Task::none());
        }
        if self.native_queries >= native_geometry::MAX_QUERIES {
            return Err("native widget query bound".into());
        }
        let target = Target::capture(
            state,
            self.inputs.home()?.continue_media,
            self.inputs.home()?.library,
        )?;
        let action = match purpose.button() {
            Some(button) => DomainMessage::Ui(
                home_rows::wide_action(state, &target.occurrence, button)
                    .ok_or("native Continue action unavailable")?,
            ),
            None => DomainMessage::NoOp,
        };
        self.native_queries += 1;
        let nonce = self.native_queries;
        let operation =
            Observe::new(target.spec.clone(), Arc::clone(&self.native_epoch));
        self.native_pending = Some(Pending {
            purpose,
            phase: self.phase,
            target,
            ack: Ack::new(nonce),
        });
        let shared = Arc::clone(shared);
        Ok(
            iced::advanced::widget::operate(operation).map(move |report| {
                let mut probe = shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(pending) = probe
                    .native_pending
                    .as_mut()
                    .filter(|p| p.ack.nonce == nonce)
                else {
                    probe.fail("unexpected/duplicate native widget ACK");
                    return DomainMessage::NoOp;
                };
                if let Err(error) = pending.ack.record(nonce, report) {
                    probe.fail(error);
                    return DomainMessage::NoOp;
                }
                // The domain action is returned by this exact native callback,
                // avoiding another timer or Task::done hop between ACK and action.
                action.clone()
            }),
        )
    }
    fn checked_native(
        &self,
        pending: &Pending,
        state: &State,
    ) -> Result<Report, String> {
        if pending.phase != self.phase
            || pending.ack.expired()
            || !gates::in_time(self.started.elapsed(), self.phase_started)
            || !self.authority(state)
            || !pending.target.is_current(
                state,
                self.inputs.home()?.continue_media,
                self.inputs.home()?.library,
            )
        {
            return Err(
                "stale native widget phase/window/member/authority/layout ACK"
                    .into(),
            );
        }
        let report = pending.ack.read()?.clone()?;
        if !report.is_current(&self.native_epoch) {
            return Err("native input/layout/scroll operation changed after observation".into());
        }
        Ok(report)
    }
    /// Only the exact action returned by our acknowledged native request can be
    /// rewritten. Every unrelated ordinary message retains production behavior.
    pub(super) fn native_before(
        &mut self,
        state: &State,
        message: &mut DomainMessage,
    ) {
        if self.native_expired() {
            self.fail("native widget ACK deadline");
        }
        let Some(pending) = self.native_pending.as_mut() else {
            return;
        };
        let Some(button) = pending.purpose.button() else {
            return;
        };
        if pending.ack.reply.is_none() {
            return;
        }
        let exact = matches!(message, DomainMessage::Ui(UiMessage::Library(
            LibraryUiMessage::HomeAction(command)))
            if command.is_wide_action(pending.target.visit, &pending.target.occurrence, button));
        if !exact {
            // A native scroll/resize/input can change widget state before the
            // retained model catches up. Even a same-fingerprint intervening
            // app update invalidates this one-use QA action, not that update.
            pending.ack.intervened = true;
            return;
        }
        let pending = self.native_pending.take().unwrap();
        let result = (|| {
            let report = self.checked_native(&pending, state)?;
            if !report.visible {
                return Err(
                    "exact Continue card is clipped in the live native widget"
                        .into(),
                );
            }
            if !self
                .native_origin
                .as_ref()
                .is_some_and(|old| old.same_offsets(&report))
            {
                return Err(
                    "native Home/Continue offsets changed across action/Back"
                        .into(),
                );
            }
            if !self.origin.as_ref().is_some_and(|old| {
                home::same_origin(old, &pending.target.observation["origin"])
            }) {
                return Err(
                    "native action lost exact retained Home origin".into()
                );
            }
            let binding = pending.target.binding();
            let mut observation = pending.target.observation;
            observation["native_binding"] = binding;
            observation["native_request"] = json!({"nonce":pending.ack.nonce,"request_age_ms":pending.ack.issued.elapsed().as_millis()});
            observation["native_widget"] = report.value();
            match pending.purpose {
                Purpose::Details => self.enter(Phase::Details, observation),
                Purpose::Play => {
                    if Self::owner_or_pending(state) {
                        return Err(
                            "playback owner existed before explicit Home Play"
                                .into(),
                        );
                    }
                    self.generation_before_play = Some(
                        state.domains.player.state.playback_generation.get(),
                    );
                    self.attempt_before_play =
                        Some(state.domains.player.state.playback_attempt);
                    self.enter(Phase::Starting, observation)
                }
                _ => Err("non-action native permit".into()),
            }
        })();
        if let Err(error) = result {
            self.fail(error);
            *message = DomainMessage::NoOp;
        }
    }
    pub(super) fn native_after(
        &mut self,
        shared: &SharedProbe,
        state: &State,
    ) -> Result<Task<DomainMessage>, String> {
        let Some(pending) = self.native_pending.as_ref() else {
            return Ok(Task::none());
        };
        if pending.ack.reply.is_none() || pending.purpose.button().is_some() {
            return Ok(Task::none());
        }
        let pending = self.native_pending.take().unwrap();
        let report = self.checked_native(&pending, state)?;
        if !report.visible {
            self.stable_ticks = 0;
            return Ok(Task::none());
        }
        let binding = pending.target.binding();
        let mut observation = pending.target.observation;
        observation["native_binding"] = binding;
        observation["native_request"] = json!({"nonce":pending.ack.nonce,"request_age_ms":pending.ack.issued.elapsed().as_millis()});
        observation["native_widget"] = report.value();
        match pending.purpose {
            Purpose::Home => {
                let origin = observation["origin"].clone();
                if self
                    .stable_origin
                    .as_ref()
                    .is_some_and(|old| home::same_origin(old, &origin))
                    && self
                        .stable_native
                        .as_ref()
                        .is_some_and(|old| old.same_offsets(&report))
                {
                    self.stable_ticks += 1;
                } else {
                    self.stable_origin = Some(origin.clone());
                    self.stable_ticks = 1;
                }
                self.stable_native = Some(report.clone());
                if self.stable_ticks < 3 {
                    return Ok(Task::none());
                }
                self.origin = Some(origin);
                self.native_origin = Some(report);
                self.enter(Phase::DetailsSend, observation)?;
                self.capture(shared, state, "01-normal-home.png")
            }
            Purpose::Return => {
                if !self
                    .native_origin
                    .as_ref()
                    .is_some_and(|old| old.same_offsets(&report))
                {
                    return Err(
                        "playback Back lost native Home/Continue offsets"
                            .into(),
                    );
                }
                self.quiet = Some(
                    self.stop
                        .as_ref()
                        .ok_or("stop guard missing")?
                        .quiet(self.started.elapsed())
                        .map_err(str::to_owned)?,
                );
                self.enter(Phase::Quiet, observation)?;
                self.capture(shared, state, "04-normal-home-return.png")
            }
            _ => Err("native action ACK bypassed admission".into()),
        }
    }
}
