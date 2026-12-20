//! Video backend wiring and stream URL handling.
//!
//! This module coordinates the unified video backend, stream URL redaction,
//! loading flags, and playback state transitions around media file playback.

use crate::{
    PlayerMessage,
    contract::{
        BackendKind, BackendRequest, FallbackReason, FallbackReasonCode,
        PlaybackCommand, PlaybackContentFit, PlaybackError, PlaybackSource,
        PlaybackTarget, SessionGeneration, default_in_process_mpv_target,
    },
    session::PlaybackSession,
    state::PlayerDomainState,
    subwave_adapter::SubwavePlaybackAdapter,
    update::{PlaybackUiShell, PlaybackUpdatePort},
};
#[cfg(feature = "mpv")]
use crate::{contract::PlaybackErrorKind, mpv_adapter::MpvPlaybackAdapter};

use iced::Task;
#[cfg(feature = "mpv-vulkan-composited")]
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "mpv-vulkan-composited")]
use crate::vulkan_compositor::MpvVulkanCompositorBroker;

// Helper functions
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn close_video(state: &mut PlayerDomainState) {
    if let Some(mut video) = state.video_opt.take() {
        log::info!("Closing video");
        let _ = video.apply_command(PlaybackCommand::Stop);
        drop(video);
    }
    state.last_valid_position = 0.0;
    state.last_valid_duration = 0.0;
    state.dragging = false;
    state.last_seek_position = None;
    state.seeking = false;
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn load_video<P>(
    state: &mut PlayerDomainState,
    ui: &mut dyn PlaybackUiShell,
) -> Task<P::AppMessage>
where
    P: PlaybackUpdatePort + 'static,
{
    load_video_impl::<P>(state, ui, None)
}

/// Reload playback after a backend failure and attach its one-shot fallback
/// evidence to the replacement session only.
pub(crate) fn load_video_with_fallback<P>(
    state: &mut PlayerDomainState,
    ui: &mut dyn PlaybackUiShell,
    fallback: FallbackReason,
) -> Task<P::AppMessage>
where
    P: PlaybackUpdatePort + 'static,
{
    load_video_impl::<P>(state, ui, Some(fallback))
}

fn load_video_impl<P>(
    state: &mut PlayerDomainState,
    ui: &mut dyn PlaybackUiShell,
    replacement_fallback: Option<FallbackReason>,
) -> Task<P::AppMessage>
where
    P: PlaybackUpdatePort + 'static,
{
    // Check if video is already loaded or loading
    if state.video_opt.is_some() {
        log::warn!("Video already loaded, skipping duplicate load");
        return Task::none();
    }

    // Check if we're already in the process of loading
    if state.is_loading_video {
        log::warn!("Video is already being loaded, skipping duplicate load");
        return Task::none();
    }

    // Video loading is now handled directly, while transcoding cases are handled by streaming domain

    // Mark that we're loading
    state.is_loading_video = true;

    // Preserve any resume/duration hints before closing the current provider
    let pending_resume_hint = state.pending_resume_position;
    let duration_hint_before_close = state.last_valid_duration;

    // Close existing video if any (should not happen due to guard above)
    close_video(state);

    // Restore playback hints immediately so UI elements reflect intended progress
    if let Some(resume) = pending_resume_hint {
        state.last_valid_position = resume as f64;
        state.pending_resume_position = Some(resume);
    } else {
        state.last_valid_position = 0.0;
        state.pending_resume_position = None;
    }

    if duration_hint_before_close > 0.0 {
        state.last_valid_duration = duration_hint_before_close;
    }

    let source = match state.current_source.clone().or_else(|| {
        state
            .current_url
            .clone()
            .map(crate::contract::PlaybackSource::new)
    }) {
        Some(source) => source,
        None => {
            ui.set_video_error("No playback source provided".to_string());
            state.is_loading_video = false;
            return Task::none();
        }
    };
    let url = source.uri().clone();

    log::info!("=== VIDEO LOADING DEBUG ===");
    log::info!("Loading playback source: {source:?}");

    // Seed duration from server metadata. Backend/presenter selection must not
    // use a filename as HDR evidence; native output capability is confirmed by
    // the selected backend's observed snapshot/diagnostics.
    if let Some(current_media) = &state.current_media {
        if let Some(metadata) = &current_media.media_file_metadata
            && let Some(duration) = metadata.duration
        {
            state.last_valid_duration = duration;
        }
    }

    // Validate URL is valid UTF-8 before using
    let url_string = url.as_str();
    if !url_string.is_ascii() {
        let non_ascii_bytes =
            url_string.bytes().filter(|byte| !byte.is_ascii()).count();
        log::warn!(
            "Playback source URI contains {non_ascii_bytes} non-ASCII byte(s)"
        );
    }

    log::info!(
        "Creating backend-neutral playback provider (source: {source:?})"
    );

    ui.set_player_view();

    let res_pos: f64 = state.pending_resume_position.unwrap_or(0.0).into();

    let Some(generation) = state.playback_generation.next() else {
        log::error!("Playback session generation exhausted");
        ui.set_video_error("Playback session generation exhausted".to_string());
        state.is_loading_video = false;
        return Task::done(P::playback_message(
            PlayerMessage::VideoLoadCompleted {
                attempt: state.playback_attempt,
                generation: state.playback_generation,
                success: false,
            },
        ));
    };
    state.playback_generation = generation;

    let source = source
        .with_title(state.display_title().unwrap_or("Ferrex playback"))
        .with_start_paused(state.start_paused);
    let start = Duration::try_from_secs_f64(res_pos).unwrap_or_default();

    // Create the selected adapter synchronously and update state immediately.
    // Auto prefers the built in-process mpv target. macOS propagates
    // initialization errors to this playback attempt without retrying.
    #[cfg(feature = "mpv-vulkan-composited")]
    let opened = open_playback_session_with_compositor(
        &source,
        start,
        generation,
        state.backend_request,
        state.mpv_vulkan_compositor.as_ref(),
        replacement_fallback,
    );
    #[cfg(not(feature = "mpv-vulkan-composited"))]
    let opened = open_playback_session_impl(
        &source,
        start,
        generation,
        state.backend_request,
        replacement_fallback,
    );

    match opened {
        Ok(mut video) => {
            if matches!(
                state.backend_request,
                BackendRequest::Exact(target) if target.backend == BackendKind::Mpv
            ) && video.snapshot().target.backend != BackendKind::Mpv
            {
                state.backend_request = BackendRequest::Auto;
            }

            let _ =
                video.apply_command(PlaybackCommand::SetVolume(state.volume));
            let _ =
                video.apply_command(PlaybackCommand::SetMuted(state.is_muted));
            let _ = video
                .apply_command(PlaybackCommand::SetSpeed(state.playback_speed));
            let _ = video.apply_command(PlaybackCommand::SetContentFit(
                playback_content_fit(state.content_fit),
            ));
            if state.is_fullscreen {
                let _ =
                    video.apply_command(PlaybackCommand::SetFullscreen(true));
            }
            video.synchronize_snapshot();

            if let Some(duration) = video.snapshot().duration {
                let duration = duration.as_secs_f64();
                if duration > 0.0 {
                    state.last_valid_duration = duration;
                }
            }

            state.terminal_generation_handled = None;
            state.video_opt = Some(video);
            state.is_loading_video = false;
            ui.set_player_view();

            Task::done(P::playback_message(PlayerMessage::VideoLoadCompleted {
                attempt: state.playback_attempt,
                generation: state.playback_generation,
                success: true,
            }))
        }
        Err(e) => {
            log::error!("Failed to create video: {}", e);
            let message = if cfg!(target_os = "macos") {
                e.message
            } else {
                e.to_string()
            };
            ui.set_video_error(message);
            state.is_loading_video = false;
            Task::done(P::playback_message(PlayerMessage::VideoLoadCompleted {
                attempt: state.playback_attempt,
                generation: state.playback_generation,
                success: false,
            }))
        }
    }
}

/// Open a backend-neutral playback session for an already resolved source.
///
/// Callers must keep authentication in [`PlaybackSource`] headers or cookies.
/// Exact backend requests still follow Ferrex's deterministic fallback policy,
/// which is reflected by the returned session snapshot and diagnostics.
pub fn open_playback_session(
    source: &PlaybackSource,
    start: Duration,
    generation: SessionGeneration,
    request: BackendRequest,
) -> Result<PlaybackSession, PlaybackError> {
    open_playback_session_impl(
        source,
        start,
        generation,
        request,
        #[cfg(feature = "mpv-vulkan-composited")]
        None,
        None,
    )
}

#[cfg(feature = "mpv-vulkan-composited")]
fn open_playback_session_with_compositor(
    source: &PlaybackSource,
    start: Duration,
    generation: SessionGeneration,
    request: BackendRequest,
    compositor: Option<&Arc<MpvVulkanCompositorBroker>>,
    replacement_fallback: Option<FallbackReason>,
) -> Result<PlaybackSession, PlaybackError> {
    open_playback_session_impl(
        source,
        start,
        generation,
        request,
        compositor,
        replacement_fallback,
    )
}

fn embedded_playback_unavailable(detail: &str) -> PlaybackError {
    let mut error = PlaybackError::new(
        crate::contract::PlaybackErrorKind::BackendUnavailable,
        format!("Unable to start embedded playback. {detail}"),
    );
    error.backend = Some(BackendKind::Mpv);
    error.recoverable = true;
    error
}

fn open_playback_session_impl(
    source: &PlaybackSource,
    start: Duration,
    generation: SessionGeneration,
    request: BackendRequest,
    #[cfg(feature = "mpv-vulkan-composited")] compositor: Option<
        &Arc<MpvVulkanCompositorBroker>,
    >,
    replacement_fallback: Option<FallbackReason>,
) -> Result<PlaybackSession, PlaybackError> {
    let requested_mpv_target = match request {
        BackendRequest::Auto => default_in_process_mpv_target(),
        BackendRequest::Exact(target) if target.is_in_process_mpv() => {
            Some(target)
        }
        BackendRequest::Exact(_) => None,
    };
    if cfg!(target_os = "macos")
        && requested_mpv_target != Some(PlaybackTarget::MPV_VULKAN_COMPOSITED)
    {
        return Err(embedded_playback_unavailable(
            "This playback mode is unavailable on macOS.",
        ));
    }
    let mut fallback = None;

    if let Some(requested_target) = requested_mpv_target
        && let Some((code, detail)) = mpv_vulkan_composited_host_unavailability(
            requested_target,
            #[cfg(feature = "mpv-vulkan-composited")]
            compositor,
        )
    {
        fallback = Some((code, detail.to_string()));
    }

    #[cfg(feature = "mpv")]
    if let Some(requested_target) = requested_mpv_target
        && fallback.is_none()
    {
        if let Some(detail) = packaged_mpv_platform_unavailability() {
            fallback = Some((
                FallbackReasonCode::UnsupportedPlatform,
                detail.to_string(),
            ));
        } else {
            let presentation = PlaybackSession::preflight_mpv_presentation(
                requested_target,
                generation,
            );
            let effective_target = presentation.target();
            #[cfg(feature = "mpv-vulkan-composited")]
            let opened = MpvPlaybackAdapter::open_for_target_with_compositor(
                source,
                start,
                generation,
                effective_target,
                compositor.cloned(),
            );
            #[cfg(not(feature = "mpv-vulkan-composited"))]
            let opened = MpvPlaybackAdapter::open_for_target(
                source,
                start,
                generation,
                effective_target,
            );
            match opened {
                Ok(adapter) => {
                    let report = adapter.compatibility_report();
                    log::info!(
                        "Using in-process mpv backend target={} (client API {}, bindings {})",
                        playback_target_label(effective_target),
                        report.runtime,
                        report.bindings
                    );
                    if effective_target != requested_target {
                        let detail = "integrated presenter preflight selected native-window compatibility mode";
                        log::warn!(
                            "playback_fallback code=missing_capability from={} to={} detail={detail}",
                            playback_target_label(requested_target),
                            playback_target_label(effective_target),
                        );
                    }
                    return Ok(PlaybackSession::from_mpv(
                        adapter,
                        request,
                        presentation,
                    ));
                }
                Err(error) if cfg!(target_os = "macos") => return Err(error),
                Err(error) => {
                    let code = mpv_initialization_fallback_code(&error);
                    fallback = Some((code, error.to_string()));
                }
            }
        }
    }

    #[cfg(not(feature = "mpv"))]
    if requested_mpv_target.is_some() && fallback.is_none() {
        let detail = "in-process mpv support is disabled in this build";
        fallback = Some((FallbackReasonCode::BackendDisabled, detail.into()));
    }

    // Every successful mpv open has returned above. Keep this guard at the
    // provider boundary so a new rejection cannot silently choose Subwave.
    if cfg!(target_os = "macos") {
        let detail = fallback
            .as_ref()
            .map_or("The embedded renderer is unavailable.", |(_, detail)| {
                detail.as_str()
            });
        return Err(embedded_playback_unavailable(detail));
    }
    if let (Some(target), Some((code, detail))) =
        (requested_mpv_target, fallback.as_ref())
    {
        log::warn!(
            "playback_fallback code={} from={} to=gstreamer-auto detail={detail}",
            fallback_reason_code_label(*code),
            playback_target_label(target),
        );
    }
    let mut adapter = SubwavePlaybackAdapter::open(source, start, generation)?;
    if let Some((code, detail)) = fallback {
        adapter.record_fallback(FallbackReason {
            code,
            from: requested_mpv_target,
            to: adapter.snapshot().target,
            detail,
        });
    }
    if let Some(fallback) = replacement_fallback {
        let target = adapter.snapshot().target;
        adapter
            .record_fallback(retarget_replacement_fallback(fallback, target));
    }
    Ok(PlaybackSession::from_subwave(adapter, request))
}

fn retarget_replacement_fallback(
    mut fallback: FallbackReason,
    replacement_target: PlaybackTarget,
) -> FallbackReason {
    fallback.to = replacement_target;
    fallback
}

/// Reject the composited target until Ferrex has installed a live GPU host.
///
/// This gate deliberately runs before `MpvPlaybackAdapter::open_for_target` so
/// the ordinary native VO can never start while the snapshot still claims a
/// Ferrex-owned composited target.
fn mpv_vulkan_composited_host_unavailability(
    target: PlaybackTarget,
    #[cfg(feature = "mpv-vulkan-composited")] compositor: Option<
        &Arc<MpvVulkanCompositorBroker>,
    >,
) -> Option<(FallbackReasonCode, &'static str)> {
    if !target.is_mpv_vulkan_composited() {
        return None;
    }

    #[cfg(feature = "mpv-vulkan-composited")]
    {
        if compositor.is_some_and(|broker| broker.is_ready()) {
            return None;
        }
        return Some((
            FallbackReasonCode::MissingCapability,
            "the Ferrex Vulkan compositing host is not ready",
        ));
    }

    #[cfg(not(feature = "mpv-vulkan-composited"))]
    Some((
        FallbackReasonCode::BackendDisabled,
        "mpv Vulkan composition is disabled in this build",
    ))
}

#[cfg(all(feature = "mpv", target_os = "linux"))]
fn packaged_mpv_platform_unavailability() -> Option<&'static str> {
    mpv_linux_platform_unavailability(
        option_env!("FERREX_MPV_X11"),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var_os("WAYLAND_SOCKET").is_some(),
        std::env::var_os("DISPLAY").is_some(),
    )
}

#[cfg(all(feature = "mpv", not(target_os = "linux")))]
fn packaged_mpv_platform_unavailability() -> Option<&'static str> {
    None
}

#[cfg(all(feature = "mpv", target_os = "linux"))]
fn mpv_linux_platform_unavailability(
    x11_profile: Option<&str>,
    has_wayland_display: bool,
    has_wayland_socket: bool,
    has_x11_display: bool,
) -> Option<&'static str> {
    if x11_profile == Some("disabled")
        && !has_wayland_display
        && !has_wayland_socket
        && has_x11_display
    {
        Some(
            "the packaged LGPL libmpv profile excludes mpv 0.41's GPL-only X11 video output",
        )
    } else {
        None
    }
}

fn fallback_reason_code_label(code: FallbackReasonCode) -> &'static str {
    match code {
        FallbackReasonCode::RequestedUnavailable => "requested_unavailable",
        FallbackReasonCode::MissingCapability => "missing_capability",
        FallbackReasonCode::BackendDisabled => "backend_disabled",
        FallbackReasonCode::RuntimeIncompatible => "runtime_incompatible",
        FallbackReasonCode::InitializationFailed => "initialization_failed",
        FallbackReasonCode::BackendFailed => "backend_failed",
        FallbackReasonCode::PresenterFailed => "presenter_failed",
        FallbackReasonCode::UnsupportedPlatform => "unsupported_platform",
        FallbackReasonCode::Policy => "policy",
    }
}

fn playback_target_label(
    target: crate::contract::PlaybackTarget,
) -> &'static str {
    match target {
        crate::contract::PlaybackTarget::GSTREAMER_INTEGRATED => {
            "gstreamer-integrated"
        }
        crate::contract::PlaybackTarget::GSTREAMER_EMBEDDED => {
            "gstreamer-embedded"
        }
        crate::contract::PlaybackTarget::MPV_INTEGRATED => "mpv-integrated",
        crate::contract::PlaybackTarget::MPV_VULKAN_COMPOSITED => {
            "mpv-vulkan-composited"
        }
        crate::contract::PlaybackTarget::MPV_NATIVE_WINDOW => {
            "mpv-native-window"
        }
        crate::contract::PlaybackTarget::EXTERNAL_MPV => "external-mpv",
        _ => "custom-target",
    }
}

#[cfg(feature = "mpv")]
fn mpv_initialization_fallback_code(
    error: &PlaybackError,
) -> FallbackReasonCode {
    match error.kind {
        PlaybackErrorKind::BackendUnavailable
            if error.message.contains("incompatible libmpv") =>
        {
            FallbackReasonCode::RuntimeIncompatible
        }
        PlaybackErrorKind::BackendUnavailable => {
            FallbackReasonCode::UnsupportedPlatform
        }
        PlaybackErrorKind::BackendInitialization => {
            FallbackReasonCode::InitializationFailed
        }
        _ => FallbackReasonCode::InitializationFailed,
    }
}

pub(crate) fn playback_content_fit(
    fit: iced::ContentFit,
) -> PlaybackContentFit {
    match fit {
        iced::ContentFit::Contain => PlaybackContentFit::Contain,
        iced::ContentFit::Cover => PlaybackContentFit::Cover,
        iced::ContentFit::Fill => PlaybackContentFit::Fill,
        iced::ContentFit::None => PlaybackContentFit::None,
        iced::ContentFit::ScaleDown => PlaybackContentFit::ScaleDown,
    }
}

/// Treat server/decoder metadata as content evidence without using parsed
/// filenames or assuming that the selected output can signal HDR.
pub(crate) fn media_file_metadata_indicates_hdr(
    metadata: &ferrex_player_api::api_types::MediaFileMetadata,
) -> bool {
    let transfer_is_hdr = metadata.color_transfer.as_deref().is_some_and(|v| {
        let value = v.to_ascii_lowercase();
        value.contains("smpte2084")
            || value.contains("arib-std-b67")
            || value.contains("smpte2086")
            || value.contains("pq")
            || value.contains("hlg")
    });
    let primaries_are_wide = metadata
        .color_primaries
        .as_deref()
        .is_some_and(|v| v.to_ascii_lowercase().contains("bt2020"));

    metadata.bit_depth.is_some_and(|depth| depth > 8)
        || transfer_is_hdr
        || primaries_are_wide
}

#[cfg(all(
    test,
    feature = "mpv",
    any(target_os = "linux", target_os = "macos")
))]
mod tests {
    #[cfg(target_os = "linux")]
    use super::mpv_linux_platform_unavailability;
    use super::{
        fallback_reason_code_label, media_file_metadata_indicates_hdr,
        mpv_vulkan_composited_host_unavailability,
        retarget_replacement_fallback,
    };
    use crate::contract::{FallbackReason, FallbackReasonCode, PlaybackTarget};
    #[cfg(feature = "mpv-vulkan-composited")]
    use crate::vulkan_compositor::{
        MpvVulkanCompositorBroker, ReadyTestDevice,
    };
    use ferrex_player_api::api_types::MediaFileMetadata;
    #[cfg(feature = "mpv-vulkan-composited")]
    use std::sync::Arc;

    fn metadata() -> MediaFileMetadata {
        MediaFileMetadata {
            duration: None,
            width: None,
            height: None,
            video_codec: None,
            audio_codec: None,
            bitrate: None,
            framerate: None,
            file_size: 0,
            color_primaries: None,
            color_transfer: None,
            color_space: None,
            bit_depth: None,
            parsed_info: None,
        }
    }

    #[test]
    fn hdr_content_evidence_uses_metadata_not_parsed_filename() {
        let mut sdr = metadata();
        sdr.bit_depth = Some(8);
        assert!(!media_file_metadata_indicates_hdr(&sdr));

        let mut pq = metadata();
        pq.bit_depth = Some(8);
        pq.color_transfer = Some("SMPTE2084".into());
        assert!(media_file_metadata_indicates_hdr(&pq));

        let mut hlg = metadata();
        hlg.color_transfer = Some("arib-std-b67".into());
        assert!(media_file_metadata_indicates_hdr(&hlg));

        let mut wide = metadata();
        wide.color_primaries = Some("BT2020".into());
        assert!(media_file_metadata_indicates_hdr(&wide));

        let mut ten_bit = metadata();
        ten_bit.bit_depth = Some(10);
        assert!(media_file_metadata_indicates_hdr(&ten_bit));
    }

    #[test]
    fn runtime_fallback_label_and_replacement_target_are_stable() {
        let fallback = retarget_replacement_fallback(
            FallbackReason {
                code: FallbackReasonCode::BackendFailed,
                from: Some(PlaybackTarget::MPV_VULKAN_COMPOSITED),
                to: PlaybackTarget::GSTREAMER_INTEGRATED,
                detail: "render worker stopped".to_string(),
            },
            PlaybackTarget::GSTREAMER_EMBEDDED,
        );

        assert_eq!(fallback_reason_code_label(fallback.code), "backend_failed");
        assert_eq!(fallback.to, PlaybackTarget::GSTREAMER_EMBEDDED);
        assert_eq!(fallback.from, Some(PlaybackTarget::MPV_VULKAN_COMPOSITED));
    }

    #[test]
    fn composited_target_fails_closed_before_the_native_adapter() {
        let (code, detail) = mpv_vulkan_composited_host_unavailability(
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            #[cfg(feature = "mpv-vulkan-composited")]
            None,
        )
        .expect("composited target must stay gated until the GPU host exists");

        assert_eq!(
            code,
            if cfg!(feature = "mpv-vulkan-composited") {
                FallbackReasonCode::MissingCapability
            } else {
                FallbackReasonCode::BackendDisabled
            }
        );
        assert!(!detail.trim().is_empty());
        assert_eq!(
            mpv_vulkan_composited_host_unavailability(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                #[cfg(feature = "mpv-vulkan-composited")]
                None,
            ),
            None
        );
    }

    #[cfg(feature = "mpv-vulkan-composited")]
    #[test]
    fn composited_target_opens_only_while_an_explicit_gpu_device_is_ready() {
        let broker = Arc::new(MpvVulkanCompositorBroker::new());
        let device = broker
            .register_device(Arc::new(ReadyTestDevice))
            .expect("register test GPU device");

        assert_eq!(
            mpv_vulkan_composited_host_unavailability(
                PlaybackTarget::MPV_VULKAN_COMPOSITED,
                Some(&broker),
            ),
            None
        );

        drop(device);
        assert!(
            mpv_vulkan_composited_host_unavailability(
                PlaybackTarget::MPV_VULKAN_COMPOSITED,
                Some(&broker),
            )
            .is_some()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn absent_compositor_and_legacy_targets_return_errors_without_opening_a_provider()
     {
        use crate::contract::{
            BackendRequest, PlaybackErrorKind, PlaybackSource,
            SessionGeneration,
        };
        let source =
            PlaybackSource::new("file:///unavailable.mkv".parse().unwrap());
        for request in [
            BackendRequest::Auto,
            BackendRequest::Exact(PlaybackTarget::MPV_VULKAN_COMPOSITED),
            BackendRequest::Exact(PlaybackTarget::MPV_INTEGRATED),
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
            BackendRequest::Exact(PlaybackTarget::EXTERNAL_MPV),
            BackendRequest::Exact(PlaybackTarget::GSTREAMER_EMBEDDED),
        ] {
            let result = super::open_playback_session(
                &source,
                std::time::Duration::ZERO,
                SessionGeneration::new(7),
                request,
            );
            let Err(error) = result else {
                panic!("started an unexpected provider for {request:?}")
            };
            assert_eq!(error.kind, PlaybackErrorKind::BackendUnavailable);
            assert!(error.recoverable);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn lgpl_package_rejects_x11_only_session_before_starting_mpv() {
        assert!(
            mpv_linux_platform_unavailability(
                Some("disabled"),
                false,
                false,
                true,
            )
            .is_some()
        );

        for supported in [
            (Some("enabled"), false, false, true),
            (None, false, false, true),
            (Some("disabled"), true, false, true),
            (Some("disabled"), false, true, true),
            (Some("disabled"), false, false, false),
        ] {
            assert_eq!(
                mpv_linux_platform_unavailability(
                    supported.0,
                    supported.1,
                    supported.2,
                    supported.3,
                ),
                None
            );
        }
    }
}
