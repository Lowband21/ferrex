//! Opt-in automation of the normal daemon. Data/auth/playback actions use
//! existing production messages, tasks, subscriptions and stream resolution.
use ferrex_player_playback::contract::PlaybackTarget;
use iced::{Task, window};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::{
    capture,
    gates::{self, Engine, Progress, Quiet, StopEvent, StopGuard, StopState},
    home,
    inputs::Inputs,
};
use ferrex_player_auth::{messages::AuthMessage, types::AuthenticationFlow};
use ferrex_player_ui::domains::{
    player::messages::PlayerMessage,
    ui::{
        messages::UiMessage, playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage, types::ViewState, windows::WindowKind,
    },
};
use ferrex_player_ui::{common::messages::DomainMessage, state::State};

use ferrex_player_ui::domains::ui::catalog::service_trial::{Advance, Journey};
mod evidence;
mod flow;
mod native;

pub(crate) const TICK_INTERVAL: Duration = Duration::from_millis(200);
pub(crate) type SharedProbe = Arc<Mutex<Probe>>;
const RECEIPT_BYTES: usize = 512 * 1024;
const MAX_EVENTS: usize = 64;
const MAX_ENGINE_SAMPLES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    PreAuth,
    Home,
    Listening,
    DetailsSend,
    Details,
    BackSend,
    Back,
    Starting,
    Playing,
    Stopping,
    Quiet,
    Complete,
    Failed,
}

pub(crate) struct Probe {
    inputs: Inputs,
    started: Instant,
    phase_started: Duration,
    phase: Phase,
    failure: Option<String>,
    origin: Option<Value>,
    stable_origin: Option<Value>,
    stable_ticks: u8,
    native_epoch: Arc<super::native_epoch::Epoch>,
    native_queries: u16,
    native_pending: Option<native::Pending>,
    native_origin: Option<super::native_geometry::Report>,
    stable_native: Option<super::native_geometry::Report>,
    capture_pending: bool,
    captures: Vec<Value>,
    events: Vec<Value>,
    engine_samples: Vec<Value>,
    initial_engine_cursor: Option<Value>,
    last_sequence: Option<u64>,
    journey: Journey,
    progress: Progress,
    progress_complete: bool,
    generation_before_play: Option<u64>,
    attempt_before_play: Option<u64>,
    playing_attempt: Option<u64>,
    stop: Option<StopGuard>,
    quiet: Option<Quiet>,
    wrote_receipt: bool,
}

impl Probe {
    pub(crate) fn preflight(
        config: &super::super::AppConfig,
    ) -> Result<Option<Inputs>, String> {
        if !super::requested() {
            return Ok(None);
        }
        if std::env::var(super::SWITCH).as_deref() != Ok("1") {
            return Err("QA switch must be exactly 1".into());
        }
        if config.use_test_stubs()
            || config.tenfoot_enabled()
            || config.design_preview.is_some()
            || std::env::var_os(super::super::smoke_harness::SMOKE_MEDIA_ENV)
                .is_some()
        {
            return Err(
                "normal-service QA conflicts with preview/stubs/tenfoot/smoke"
                    .into(),
            );
        }
        #[cfg(feature = "demo")]
        if config.demo_mode {
            return Err("normal-service QA conflicts with demo".into());
        }
        let inputs = Inputs::load()?;
        if config.server_url() != inputs.origin {
            return Err("normal server origin mismatch".into());
        }
        Ok(Some(inputs))
    }

    /// Called only while the caller holds the ordinary profile owner guard.
    pub(crate) fn prepare(
        inputs: Option<Inputs>,
    ) -> Result<Option<SharedProbe>, String> {
        let Some(inputs) = inputs else {
            return Ok(None);
        };
        let started = Instant::now();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "QA profile runtime")?;
        runtime.block_on(inputs.prepare_profile())?;
        if inputs.home.is_none() {
            super::super::smoke_harness::picture::observe_submissions();
        }
        Ok(Some(Arc::new(Mutex::new(Self {
            inputs,
            started,
            phase_started: Duration::ZERO,
            phase: Phase::PreAuth,
            journey: Journey::default(),
            failure: None,
            origin: None,
            stable_origin: None,
            stable_ticks: 0,
            native_epoch: Arc::new(super::native_epoch::Epoch::default()),
            native_queries: 0,
            native_pending: None,
            native_origin: None,
            stable_native: None,
            capture_pending: false,
            captures: vec![],
            events: vec![],
            engine_samples: vec![],
            initial_engine_cursor: None,
            last_sequence: None,
            progress: Progress::default(),
            progress_complete: false,
            generation_before_play: None,
            attempt_before_play: None,
            playing_attempt: None,
            stop: None,
            quiet: None,
            wrote_receipt: false,
        }))))
    }

    pub(crate) fn view<'a>(
        shared: &Option<SharedProbe>,
        state: &State,
        id: window::Id,
        element: iced::Element<'a, DomainMessage>,
    ) -> iced::Element<'a, DomainMessage> {
        if state.windows.get(WindowKind::Main) != Some(id) {
            return element;
        }
        let Some(shared) = shared else {
            return element;
        };
        let epoch = Arc::clone(
            &shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .native_epoch,
        );
        super::native_epoch::wrap(element, epoch)
    }

    pub(crate) fn verify_run(
        shared: &Option<SharedProbe>,
    ) -> Result<(), String> {
        let Some(shared) = shared else {
            return Ok(());
        };
        let mut probe = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if probe.phase != Phase::Complete
            || !probe.wrote_receipt
            || probe.started.elapsed() >= gates::TOTAL
        {
            probe.fail("normal daemon exited before bounded QA completion");
            probe.write_receipt()?;
            return Err(probe
                .failure
                .clone()
                .unwrap_or_else(|| "incomplete QA".into()));
        }
        Ok(())
    }

    fn fail(&mut self, reason: impl Into<String>) {
        if self.failure.is_none() {
            self.failure = Some(reason.into());
        }
        self.phase = Phase::Failed;
    }

    fn enter(
        &mut self,
        phase: Phase,
        observation: Value,
    ) -> Result<(), String> {
        if self.events.len() >= MAX_EVENTS {
            return Err("QA event bound exceeded".into());
        }
        self.events.push(json!({"phase":format!("{phase:?}"),"elapsed_ms":self.started.elapsed().as_millis(),
            "observation":observation}));
        self.phase = phase;
        self.phase_started = self.started.elapsed();
        Ok(())
    }

    fn authority(&self, state: &State) -> bool {
        state.is_authenticated
            && state.content_access.as_ref().is_some_and(|grant| {
                json!(grant.account_id) == self.inputs.manifest["account_id"]
                    && json!(grant.server_id)
                        == self.inputs.manifest["server_id"]
            })
    }

    fn owner_or_pending(state: &State) -> bool {
        let player = &state.domains.player.state;
        player.video_opt.is_some()
            || player.current_media.is_some()
            || player.current_media_id.is_some()
            || player.current_source.is_some()
            || player.current_url.is_some()
            || player.pending_source_attempt.is_some()
            || player.pending_channel_ticket.is_some()
            || player.is_loading_video
            || player.is_resolving_stream_url
            || player.pending_resume_position.is_some()
    }

    fn stop_state(&self, state: &State) -> StopState {
        let player = &state.domains.player.state;
        StopState {
            generation: player.playback_generation.get(),
            attempt: player.playback_attempt,
            finished: player.last_finished_attempt,
            live_or_pending: player.video_opt.is_some()
                || player.current_source.is_some()
                || player.current_url.is_some()
                || player.pending_source_attempt.is_some()
                || player.pending_channel_ticket.is_some()
                || player.is_loading_video
                || player.is_resolving_stream_url,
            selected_target: self.inputs.home.is_some_and(|case| {
                player.current_media_id == Some(case.continue_media)
            }),
            resume_bits: player.pending_resume_position.map(f32::to_bits),
            idle: !Self::owner_or_pending(state),
        }
    }

    /// Classify only the normal terminal messages. Credentials and arbitrary
    /// incoming payloads are never copied or logged. Stale scoped work remains
    /// Other because production will reject it without executing the message.
    pub(crate) fn before_update(
        shared: &Option<SharedProbe>,
        state: &State,
        message: &mut DomainMessage,
    ) -> StopEvent {
        let mut event = StopEvent::Other;
        let Some(shared) = shared else {
            return event;
        };
        let mut probe = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        probe.native_before(state, message);
        let mut message: &DomainMessage = message;
        while let DomainMessage::ContentScoped {
            authority,
            message: inner,
        } = message
        {
            if !authority.is_current(state) {
                return event;
            }
            message = inner;
        }
        if matches!(probe.phase, Phase::Stopping | Phase::Quiet) {
            event = match message {
                DomainMessage::Player(PlayerMessage::Stop) => StopEvent::Stop,
                DomainMessage::Player(PlayerMessage::ResetAttempt(attempt)) => {
                    StopEvent::Reset(*attempt)
                }
                DomainMessage::Ui(UiMessage::Playback(
                    PlaybackMessage::NavigateAfterPlayback { attempt, home },
                )) => StopEvent::Return {
                    attempt: *attempt,
                    home: *home,
                },
                _ => StopEvent::Other,
            };
            let result = probe
                .stop
                .as_ref()
                .ok_or("stop guard missing")
                .and_then(|guard| guard.validate(probe.stop_state(state)));
            if let Err(error) = result {
                probe.fail(error);
            }
        }
        event
    }

    /// Observe after every production update from Stop dispatch through quiet,
    /// including transient restarts between timer ticks and delayed resets.
    pub(crate) fn observe(
        shared: &Option<SharedProbe>,
        state: &State,
        event: StopEvent,
    ) -> Task<DomainMessage> {
        let Some(shared) = shared else {
            return Task::none();
        };
        let mut probe = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(probe.phase, Phase::Stopping | Phase::Quiet) {
            let observed = probe.stop_state(state);
            let result = probe
                .stop
                .as_mut()
                .ok_or("stop guard missing")
                .and_then(|guard| guard.after(event, observed));
            if let Err(error) = result {
                probe.fail(error);
            } else if event != StopEvent::Other {
                if probe.events.len() >= MAX_EVENTS {
                    probe.fail("QA event bound exceeded");
                } else {
                    let elapsed = probe.started.elapsed().as_millis();
                    probe.events.push(json!({"phase":"StopLifecycle",
                        "elapsed_ms":elapsed,"message":format!("{event:?}"),
                        "generation":observed.generation,"attempt":observed.attempt,
                        "finished_attempt":observed.finished,
                        "live_or_pending":observed.live_or_pending,"idle":observed.idle}));
                }
            }
            if !probe.authority(state) {
                probe.fail("authority changed during stop/return");
            }
        }
        if matches!(probe.phase, Phase::Starting | Phase::Playing)
            && probe.initial_engine_cursor.is_none()
        {
            let player = &state.domains.player.state;
            if let Some(snapshot) = player.playback_snapshot()
                && snapshot.is_playing()
                && let Some(first) = snapshot.first_playing_position.as_ref()
                && first.sequence.get() > 0
                && probe
                    .generation_before_play
                    .is_some_and(|old| snapshot.generation.get() > old)
                && probe.inputs.home.is_some_and(|case| {
                    player.current_media_id == Some(case.continue_media)
                })
            {
                let position = first.position.as_secs_f64();
                if !gates::observed_resume(position) {
                    probe.fail(
                        "earliest accepted Playing position missed 3s resume",
                    );
                } else {
                    probe.initial_engine_cursor = Some(
                        json!({"generation":snapshot.generation.get(),
                        "position_sequence":first.sequence.get(),"position_seconds":position,
                        "elapsed_ms":probe.started.elapsed().as_millis()}),
                    );
                }
            }
        }
        if probe.phase == Phase::Quiet {
            if let Err(error) = probe.check_quiet(state) {
                probe.fail(error);
            }
        }
        match probe.native_after(shared, state) {
            Ok(task) => task,
            Err(error) => {
                probe.fail(error);
                Task::none()
            }
        }
    }

    fn check_quiet(&self, state: &State) -> Result<bool, String> {
        if !self.authority(state) {
            return Err("authority changed during quiet dwell".into());
        }
        let home = home::observe(
            state,
            self.inputs.home()?.continue_media,
            self.inputs.home()?.library,
        )?;
        let player = &state.domains.player.state;
        self.quiet
            .ok_or("quiet guard missing")?
            .sample(
                self.started.elapsed(),
                player.playback_generation.get(),
                player.playback_attempt,
                Self::owner_or_pending(state),
                home["is_home"] == true
                    && self.origin.as_ref().is_some_and(|origin| {
                        home::same_origin(origin, &home["origin"])
                    }),
            )
            .map_err(str::to_owned)
    }

    fn engine(&self, state: &State) -> Result<Option<Engine>, String> {
        let player = &state.domains.player.state;
        if player.stream_url_resolution_failed {
            return Err("normal stream resolution failed".into());
        }
        let Some(snapshot) = player.playback_snapshot() else {
            return Ok(None);
        };
        if self.initial_engine_cursor.is_none() {
            return Ok(None);
        }
        if snapshot.last_error.is_some()
            || snapshot.end_reason.is_some()
            || !snapshot.fallback_chain.is_empty()
            || snapshot.last_fallback.is_some()
        {
            return Err("normal engine failed/ended/fell back".into());
        }
        if snapshot.generation != player.playback_generation
            || self
                .initial_engine_cursor
                .as_ref()
                .and_then(|cursor| cursor["generation"].as_u64())
                != Some(snapshot.generation.get())
            || snapshot
                .first_playing_position
                .as_ref()
                .is_none_or(|first| {
                    self.initial_engine_cursor
                        .as_ref()
                        .and_then(|cursor| cursor["position_sequence"].as_u64())
                        != Some(first.sequence.get())
                })
            || player.current_media_id
                != Some(self.inputs.home()?.continue_media)
            || self
                .generation_before_play
                .is_none_or(|before| snapshot.generation.get() <= before)
            || self
                .attempt_before_play
                .is_none_or(|before| player.playback_attempt <= before)
            || self
                .playing_attempt
                .is_some_and(|attempt| player.playback_attempt != attempt)
        {
            return Err("wrong real playback identity/generation".into());
        }
        if snapshot.target != PlaybackTarget::MPV_VULKAN_COMPOSITED {
            return Err(
                "normal Auto did not select the composited engine".into()
            );
        }
        let Some(surface) = super::super::gpu_host::primary_surface_telemetry()
        else {
            return Ok(None);
        };
        let Some(duration) = snapshot.duration else {
            return Ok(None);
        };
        Ok(Some(Engine {
            generation: snapshot.generation.get(),
            position_sequence: snapshot
                .last_position_sequence
                .map_or(0, |s| s.get()),
            position: snapshot.position.as_secs_f64(),
            duration: duration.as_secs_f64(),
            playing: snapshot.is_playing(),
            normal_target: true,
            failed_or_ended: false,
            surface_generation: surface.generation,
            presented: surface.presented_frames,
        }))
    }

    fn sample(&mut self, engine: Engine) -> Result<bool, String> {
        if self.last_sequence != Some(engine.position_sequence) {
            if self.engine_samples.len() >= MAX_ENGINE_SAMPLES {
                return Err("engine sample bound exceeded".into());
            }
            self.engine_samples.push(json!({"elapsed_ms":self.started.elapsed().as_millis(),
                "generation":engine.generation,"position_sequence":engine.position_sequence,
                "position_seconds":engine.position,"duration_seconds":engine.duration,
                "surface_generation":engine.surface_generation,"present_submissions":engine.presented}));
            self.last_sequence = Some(engine.position_sequence);
        }
        self.progress
            .sample(engine, self.started.elapsed())
            .map_err(str::to_owned)
    }

    pub(crate) fn tick(
        shared: &Option<SharedProbe>,
        state: &State,
    ) -> Task<DomainMessage> {
        let Some(shared) = shared else {
            return Task::none();
        };
        let mut probe = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if (!gates::in_time(probe.started.elapsed(), probe.phase_started)
            || probe.native_expired())
            && probe.phase != Phase::Failed
        {
            probe.fail("absolute/phase QA deadline expired");
        }
        match probe.advance(shared, state) {
            Ok(task) => task,
            Err(error) => {
                probe.fail(error);
                let _ = probe.write_receipt();
                iced::Task::done(
                    ferrex_player_ui::common::messages::DomainMessage::AppQuit(
                        ferrex_player_ui::common::quit::Message::Request,
                    ),
                )
            }
        }
    }
}

#[test]
fn profile_lock_follows_native_input_validation() {
    use super::super::{AppConfig, StartupProfile};
    use std::{fs, os::unix::fs::PermissionsExt};
    use uuid::Uuid;
    const CHILD: &str = "FERREX_PROFILE_TRIAL_CHILD";
    if let Some(home) = std::env::var_os(CHILD) {
        let config = AppConfig::from_environment();
        let dir = std::path::Path::new(&home).join("config/ferrex-player");
        let profile = StartupProfile::claim(&config).unwrap();
        assert!(dir.join("player-instance.lock").exists());
        assert!(!dir.join("device.json").exists());
        assert!(Probe::prepare(profile.inputs).unwrap().is_some());
        assert!(dir.join("device.json").exists());
        assert!(
            matches!(Probe::preflight(&config),Err(ref e) if e=="preserve previous QA profile")
        );
        return;
    }
    // Avoid changing the test runner's real profile or the environment of other tests.
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let manifest = root.join("manifest.json");
    let credentials = root.join("credentials.json");
    let origin = "http://127.0.0.1:50219";
    let source = "f".repeat(40);
    fs::write(&manifest,json!({
        "scenario":"library-playback-v1","fixture":"generated-music-anime",
        "schema_version":2, "origin":origin,"source_revision":source,
        "run_id":Uuid::new_v4(),"account_id":Uuid::new_v4(),"server_id":Uuid::new_v4()
    }).to_string()).unwrap();
    fs::write(
        &credentials,
        json!({"username":"anna","password":"test","device_id":Uuid::new_v4()})
            .to_string(),
    )
    .unwrap();
    fs::set_permissions(&credentials, fs::Permissions::from_mode(0o600))
        .unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "profile_lock_follows_native_input_validation",
            "--test-threads=1",
        ])
        .env(CHILD, &root)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("FERREX_SERVER_URL", origin)
        .env("FERREX_NATIVE_SERVICE_MANIFEST", manifest)
        .env("FERREX_NATIVE_SERVICE_CREDENTIALS", credentials)
        .env("FERREX_NATIVE_SOURCE_REVISION", source)
        .env(super::SWITCH, "1")
        .env("FERREX_DESIGN_CAPTURE_DIR", root.join("captures"))
        .env_remove("FERREX_PLAYER_DEMO_MODE")
        .env_remove("FERREX_DEMO_MODE")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(root.join("config/ferrex-player/device.json").is_file());
}
