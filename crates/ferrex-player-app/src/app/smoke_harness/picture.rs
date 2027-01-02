//! Optional continuation of the normal local Vulkan smoke run. Observe a
//! successful video submission, the presented frame counter and the media
//! clock for each view. A widget changing its label is insufficient proof.
use super::*;
use ferrex_player_ui::domains::ui::playback_ui::{
    BackgroundAction, PlaybackMessage,
};
use std::sync::atomic::AtomicU64;

static FRAMES: AtomicU64 = AtomicU64::new(0);

/// Observe submissions only in an explicit private QA run. The sentinel
/// enables the existing counter without counting a frame as rendered.
pub(in crate::app) fn observe_submissions() {
    FRAMES.store(4, Ordering::Release);
}

#[cfg(target_os = "linux")]
pub(in crate::app) fn submitted() -> (u64, &'static str) {
    let value = FRAMES.load(Ordering::Acquire);
    let placement = match value & 3 {
        0 => "full",
        1 => "inset",
        2 => "hidden",
        _ => "unknown",
    };
    ((value >> 2).saturating_sub(1), placement)
}

pub(crate) fn rendered(code: u64) {
    if FRAMES.load(Ordering::Relaxed) > 0 {
        let next = (FRAMES.load(Ordering::Relaxed) >> 2) + 1;
        FRAMES.store((next << 2) | code, Ordering::Release);
    }
}

pub(super) struct Trial {
    step: usize,
    attempt: Option<u64>,
    previous: Option<(f64, u64, u64)>,
}

impl Trial {
    pub(super) fn configured() -> Option<Self> {
        if std::env::var("FERREX_MPV_VULKAN_SMOKE_PICTURE").as_deref()
            != Ok("1")
        {
            return None;
        }
        observe_submissions();
        Some(Self {
            step: 0,
            attempt: None,
            previous: None,
        })
    }

    pub(super) fn poll(
        &mut self,
        state: &State,
    ) -> Result<Option<Task<DomainMessage>>, SmokeFailure> {
        let waiting = Ok(Some(Task::none()));
        let player = &state.domains.player.state;
        let current = player.playback_attempt;
        let frame = FRAMES.load(Ordering::Acquire);
        let Some(surface) = primary_surface_telemetry() else {
            return waiting;
        };
        let Some(snapshot) = player.playback_snapshot() else {
            return waiting;
        };
        if snapshot.last_error.is_some()
            || *self.attempt.get_or_insert(current) != current
        {
            return Err(SmokeFailure::PlaybackBackendFailed);
        }
        if !snapshot.is_playing() {
            return waiting;
        }
        let time = snapshot.position.as_secs_f64();
        let picture = |action| {
            Task::done(DomainMessage::Ui(
                PlaybackMessage::Background(current, action).into(),
            ))
        };
        let Some((baseline, frames, presented)) = self.previous else {
            self.previous = Some((time, frame >> 2, surface.presented_frames));
            log::info!("FERREX_SMOKE event=picture phase=reduce");
            return Ok(Some(Task::done(DomainMessage::Player(
                PlayerMessage::NavigateBack,
            ))));
        };
        let (name, code) =
            [("inset", 1), ("hidden", 2), ("visible", 1), ("restored", 0)]
                [self.step];
        if frame & 3 != code
            || frame >> 2 < frames + 2
            || time < baseline + 0.4
            || surface.presented_frames <= presented
        {
            return waiting;
        }
        log::info!(
            "FERREX_SMOKE event=picture phase={name} attempt={current} position={time:.3} rendered={} presented={}",
            frame >> 2,
            surface.presented_frames
        );
        self.previous = Some((time, frame >> 2, surface.presented_frames));
        self.step += 1;
        Ok(match self.step {
            1 | 2 => Some(picture(BackgroundAction::TogglePicture)),
            3 => Some(picture(BackgroundAction::Restore)),
            _ => {
                FRAMES.store(0, Ordering::Release);
                None
            }
        })
    }
}
