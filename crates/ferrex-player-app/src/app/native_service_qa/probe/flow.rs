//! Bounded ordinary application actions and phase predicates.
use super::*;

impl Probe {
    fn listen(
        &mut self,
        shared: &SharedProbe,
        state: &State,
    ) -> Result<Task<DomainMessage>, String> {
        if self.capture_pending || !self.authority(state) {
            return Ok(Task::none());
        }
        let stage = self.journey.stage();
        let Some(action) = self.journey.advance(state) else {
            return Ok(Task::none());
        };
        let player = &state.domains.player.state;
        let engine = if let Some(snapshot) =
            player.playback_snapshot().filter(|s| s.is_playing())
        {
            if snapshot.generation != player.playback_generation
                || snapshot.last_error.is_some()
                || snapshot.end_reason.is_some()
                // SDR can lack HDR capabilities. The selected engine and
                // actual picture must still match the item being presented.
                || snapshot.fallback_chain.iter().any(|reason|
                    reason.code != ferrex_player_playback::contract::FallbackReasonCode::MissingCapability)
                || snapshot.target != if snapshot.video.is_some() { PlaybackTarget::MPV_VULKAN_COMPOSITED } else { PlaybackTarget::MPV_AUDIO_ONLY }
            {
                return Err("unexpected engine on library visit".into());
            }
            let surface =
                super::super::super::gpu_host::primary_surface_telemetry()
                    .ok_or("missing surface")?;
            let (rendered, placement) =
                super::super::super::smoke_harness::picture::submitted();
            json!({"attempt":player.playback_attempt,"rendered":rendered,"placement":placement,"generation":snapshot.generation.get(),
                "video":snapshot.video.is_some(),"capability_fallbacks":snapshot.fallback_chain.len(),"position_ms":snapshot.position.as_millis(),
                "first_ms":snapshot.first_playing_position.as_ref().map(|first| first.position.as_millis()),
                "surface_generation":surface.generation,"presented":surface.presented_frames})
        } else {
            Value::Null
        };
        self.enter(Phase::Listening,json!({"stage":format!("{stage:?}"), "next":format!("{:?}", self.journey.stage()),"engine":engine}))?;
        match action {
            Advance::Capture(name) => self.capture(shared, state, name),
            Advance::Send(message) => Ok(Task::done(*message)),
            Advance::Complete => {
                if self.captures.len() != 4 || Self::owner_or_pending(state) {
                    return Err("library journey ended without captures or an idle player".into());
                }
                self.enter(Phase::Complete, json!({"player_idle":true}))?;
                Ok(Task::none())
            }
        }
    }

    pub(super) fn advance(
        &mut self,
        shared: &SharedProbe,
        state: &State,
    ) -> Result<Task<DomainMessage>, String> {
        if matches!(self.phase, Phase::Failed | Phase::Complete) {
            self.write_receipt()?;
            return Ok(iced::Task::done(
                ferrex_player_ui::common::messages::DomainMessage::AppQuit(
                    ferrex_player_ui::common::quit::Message::Request,
                ),
            ));
        }
        if self.phase != Phase::PreAuth
            && state.is_authenticated
            && !self.authority(state)
        {
            return Err("wrong authenticated account/server".into());
        }
        if !state.window_size.width.is_finite()
            || !state.window_size.height.is_finite()
            || state.window_size.width > 1920.0
            || state.window_size.height > 1200.0
        {
            return Err("QA logical window bound exceeded".into());
        }
        match self.phase {
            Phase::PreAuth => {
                if state.windows.get(WindowKind::Main).is_none()
                    || !matches!(
                        state.domains.auth.state.auth_flow,
                        AuthenticationFlow::PreAuthLogin { .. }
                    )
                {
                    return Ok(Task::none());
                }
                let credentials = self
                    .inputs
                    .credentials
                    .take()
                    .ok_or("credentials already submitted")?;
                let phase = if self.inputs.home.is_some() {
                    Phase::Home
                } else {
                    Phase::Listening
                };
                self.enter(phase, json!({"normal_preauth":true}))?;
                Ok(Task::done(DomainMessage::Auth(
                    AuthMessage::PreAuthUpdateUsername(credentials.username),
                ))
                .chain(Task::done(DomainMessage::Auth(
                    AuthMessage::UpdateCredential(credentials.password),
                )))
                .chain(Task::done(DomainMessage::Auth(
                    AuthMessage::PreAuthSubmit,
                ))))
            }
            Phase::Listening => self.listen(shared, state),
            Phase::Home => {
                if !self.authority(state) {
                    return Ok(Task::none());
                }
                if home::canonical(
                    state,
                    self.inputs.home()?.cold_media,
                    self.inputs.home()?.library,
                ) {
                    return Err("cold collection identity hydrated before its Details action".into());
                }
                let observation = home::observe(
                    state,
                    self.inputs.home()?.continue_media,
                    self.inputs.home()?.library,
                )?;
                if observation["ready"] != true {
                    return Ok(Task::none());
                }
                if observation["member"]["playback_media"]
                    != json!(self.inputs.home()?.continue_media)
                    || observation["member"]["expected_library"]
                        != json!(self.inputs.home()?.library)
                    || observation["member"]["resume_seconds"]
                        .as_f64()
                        .is_none_or(|p| (p - 3.0).abs() > 0.05)
                {
                    return Err(
                        "real Continue identity/resume contract mismatch"
                            .into(),
                    );
                }
                self.native_request(shared, state, native::Purpose::Home)
            }
            Phase::DetailsSend => {
                if self.capture_pending {
                    return Ok(Task::none());
                }
                self.native_request(shared, state, native::Purpose::Details)
            }
            Phase::Details => {
                let exact = match state.domains.ui.state.view {
                    ViewState::MovieDetail { movie_id, .. } => {
                        Some(ferrex_core::player_prelude::MediaID::Movie(
                            movie_id,
                        )) == Some(self.inputs.home()?.continue_media)
                    }
                    _ => false,
                };
                if !exact
                    || !home::canonical(
                        state,
                        self.inputs.home()?.continue_media,
                        self.inputs.home()?.library,
                    )
                {
                    return Ok(Task::none());
                }
                if home::canonical(
                    state,
                    self.inputs.home()?.cold_media,
                    self.inputs.home()?.library,
                ) {
                    return Err(
                        "Home Details hydrated unrelated cold identity".into(),
                    );
                }
                self.enter(Phase::BackSend,json!({"exact_details":self.inputs.home()?.continue_media,"canonical":true}))?;
                self.capture(shared, state, "02-normal-home-details.png")
            }
            Phase::BackSend => {
                if self.capture_pending {
                    return Ok(Task::none());
                }
                self.enter(Phase::Back, json!({"normal_back":true}))?;
                Ok(Task::done(DomainMessage::Ui(
                    UiShellMessage::NavigateBack.into(),
                )))
            }
            Phase::Back => {
                let observation = home::observe(
                    state,
                    self.inputs.home()?.continue_media,
                    self.inputs.home()?.library,
                )?;
                if observation["ready"] != true {
                    return Ok(Task::none());
                }
                if !self.origin.as_ref().is_some_and(|o| {
                    home::same_origin(o, &observation["origin"])
                }) {
                    return Err("Details Back lost exact Home origin".into());
                }
                self.native_request(shared, state, native::Purpose::Play)
            }
            Phase::Starting => {
                let Some(engine) = self.engine(state)? else {
                    return Ok(Task::none());
                };
                if !engine.playing || engine.position_sequence == 0 {
                    return Ok(Task::none());
                }
                self.playing_attempt =
                    Some(state.domains.player.state.playback_attempt);
                self.sample(engine)?;
                self.enter(Phase::Playing,json!({"real_generation":engine.generation,"resume_observed":engine.position}))?;
                self.capture(shared, state, "03-normal-player-ui.png")
            }
            Phase::Playing => {
                let engine = self
                    .engine(state)?
                    .ok_or("real engine/surface disappeared")?;
                self.progress_complete |= self.sample(engine)?;
                if !self.progress_complete || self.capture_pending {
                    return Ok(Task::none());
                }
                let player = &state.domains.player.state;
                let guard = StopGuard::new(
                    engine.generation,
                    player.playback_attempt,
                    player.pending_resume_position.map(f32::to_bits),
                )
                .map_err(str::to_owned)?;
                guard
                    .validate(self.stop_state(state))
                    .map_err(str::to_owned)?;
                self.stop = Some(guard);
                self.enter(
                    Phase::Stopping,
                    json!({"five_seconds_engine_progress":true}),
                )?;
                Ok(Task::done(DomainMessage::Player(PlayerMessage::Stop)))
            }
            Phase::Stopping => {
                let guard = self.stop.as_ref().ok_or("stop guard missing")?;
                guard
                    .validate(self.stop_state(state))
                    .map_err(str::to_owned)?;
                let Ok(_) = guard.quiet(self.started.elapsed()) else {
                    return Ok(Task::none());
                };
                if Self::owner_or_pending(state) {
                    return Ok(Task::none());
                }
                let observation = home::observe(
                    state,
                    self.inputs.home()?.continue_media,
                    self.inputs.home()?.library,
                )?;
                if observation["ready"] != true {
                    return Ok(Task::none());
                }
                if !self.origin.as_ref().is_some_and(|o| {
                    home::same_origin(o, &observation["origin"])
                }) {
                    return Err("playback Stop lost exact Home origin".into());
                }
                self.native_request(shared, state, native::Purpose::Return)
            }
            Phase::Quiet => {
                if !self.check_quiet(state)? || self.capture_pending {
                    return Ok(Task::none());
                }
                if self.captures.len() != 4 {
                    return Err("missing real window UI capture ACK".into());
                }
                self.enter(Phase::Complete,json!({"quiet_seconds":gates::QUIET.as_secs(),"no_restart":true}))?;
                self.write_receipt()?;
                Ok(iced::Task::done(
                    ferrex_player_ui::common::messages::DomainMessage::AppQuit(
                        ferrex_player_ui::common::quit::Message::Request,
                    ),
                ))
            }
            Phase::Complete | Phase::Failed => unreachable!(),
        }
    }
}
