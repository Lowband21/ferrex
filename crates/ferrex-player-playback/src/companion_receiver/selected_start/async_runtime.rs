//! Reserve the local generation on Iced; initialize the empty decoder in a
//! background task and install only against that same unconsumed local intent.
use super::*;
use crate::{
    contract::{
        BackendRequest, PlaybackCommand, PlaybackTarget, SessionGeneration,
        default_in_process_mpv_target,
    },
    mpv_adapter::MpvPlaybackAdapter,
    session::PlaybackSession,
};
#[derive(Debug)]
pub struct EmptyNativeRuntimeBuild {
    generation: SessionGeneration,
    attempt: u64,
    epoch: u64,
    backend: BackendRequest,
    target: PlaybackTarget,
    volume: f64,
    muted: bool,
    deadline: Instant,
    #[cfg(feature = "mpv-vulkan-composited")]
    compositor: Option<
        std::sync::Arc<crate::vulkan_compositor::MpvVulkanCompositorBroker>,
    >,
}
#[derive(Debug)]
pub struct PreparedEmptyNativeRuntime {
    request: EmptyNativeRuntimeBuild,
    adapter: MpvPlaybackAdapter,
}
impl EmptyNativeRuntimeBuild {
    pub fn build(
        self,
    ) -> Result<PreparedEmptyNativeRuntime, ReceiverRejection> {
        if Instant::now() >= self.deadline {
            return Err(ReceiverRejection::Expired);
        }
        let mut adapter = MpvPlaybackAdapter::open_empty_for_target(
            self.generation,
            self.target,
            #[cfg(feature = "mpv-vulkan-composited")]
            self.compositor.clone(),
        )
        .map_err(|_| ReceiverRejection::Unavailable)?;
        adapter
            .apply_command(PlaybackCommand::SetVolume(self.volume))
            .map_err(|_| ReceiverRejection::Unavailable)?;
        adapter
            .apply_command(PlaybackCommand::SetMuted(self.muted))
            .map_err(|_| ReceiverRejection::Unavailable)?;
        adapter.finish_empty_configuration(self.deadline)?;
        Ok(PreparedEmptyNativeRuntime {
            request: self,
            adapter,
        })
    }
}
impl PlayerDomainState {
    pub fn reserve_empty_companion_runtime(
        &mut self,
    ) -> Result<EmptyNativeRuntimeBuild, ReceiverRejection> {
        if self.video_opt.is_some()
            || !self.has_empty_selected_source()
            || self.companion_idle_retirement.is_some()
            || self.companion_epoch == 0
        {
            return Err(ReceiverRejection::Unavailable);
        }
        let target = match self.backend_request {
            BackendRequest::Auto => default_in_process_mpv_target(),
            BackendRequest::Exact(target) if target.is_in_process_mpv() => {
                Some(target)
            }
            _ => None,
        }
        .ok_or(ReceiverRejection::Unsupported)?;
        let generation = self
            .playback_generation
            .next()
            .ok_or(ReceiverRejection::Unavailable)?;
        self.begin_playback_attempt()
            .ok_or(ReceiverRejection::Unavailable)?;
        self.playback_generation = generation;
        Ok(EmptyNativeRuntimeBuild {
            generation,
            attempt: self.playback_attempt,
            epoch: self.companion_epoch,
            backend: self.backend_request,
            target,
            volume: self.volume,
            muted: self.is_muted,
            deadline: Instant::now() + Duration::from_secs(5),
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor: self.mpv_vulkan_compositor.clone(),
        })
    }
    pub fn install_empty_companion_runtime(
        &mut self,
        prepared: PreparedEmptyNativeRuntime,
    ) -> Result<AllocatedNativeRuntime, ReceiverRejection> {
        let r = &prepared.request;
        if Instant::now() >= r.deadline
            || self.video_opt.is_some()
            || !self.has_empty_selected_source()
            || self.playback_generation != r.generation
            || self.playback_attempt != r.attempt
            || self.companion_epoch != r.epoch
        {
            return Err(ReceiverRejection::BindingChanged);
        }
        let plan =
            PlaybackSession::preflight_mpv_presentation(r.target, r.generation);
        let session =
            PlaybackSession::from_mpv(prepared.adapter, r.backend, plan);
        if !session.is_empty_companion_runtime() {
            return Err(ReceiverRejection::Unavailable);
        }
        let allocation = AllocatedNativeRuntime {
            owner: session.native_owner_identity(),
            attempt: r.attempt,
            epoch: r.epoch,
            revision: session
                .companion_revision()
                .ok_or(ReceiverRejection::Unavailable)?,
        };
        self.video_opt = Some(session);
        self.observe_companion_worker_join();
        Ok(allocation)
    }
}
