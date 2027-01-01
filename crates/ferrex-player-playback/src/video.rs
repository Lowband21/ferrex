//! Video backend wiring and stream URL handling.
//!
//! This module coordinates the unified video backend, stream URL redaction,
//! loading flags, and playback state transitions around media file playback.

use crate::{
    PlayerMessage,
    contract::{
        BackendRequest, FallbackReasonCode, PlaybackCommand,
        PlaybackContentFit, PlaybackError, PlaybackSource, PlaybackTarget,
        SessionGeneration, embedded_playback_unavailable,
    },
    mpv_adapter::MpvPlaybackAdapter,
    session::PlaybackSession,
    state::PlayerDomainState,
    update::{PlaybackUiShell, PlaybackUpdatePort},
};

use iced_core::ContentFit;
use iced_runtime::Task;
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
    state.stop_native_playback();
    state.last_valid_position = 0.0;
    state.last_valid_duration = 0.0;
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

    // Mark that we're loading
    state.is_loading_video = true;

    // Preserve any resume/duration hints before closing the current provider
    let starts_at = state.current_source.as_ref();
    let starts_at = starts_at.and_then(PlaybackSource::starts_at);
    let pending_resume_hint = starts_at
        .map(|at| at.as_secs_f32())
        .or(state.pending_resume_position);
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

    log::info!("Opening embedded mpv session");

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

    // A failed open belongs to this generation. Do not consume the source
    // again or start a second renderer.
    let opened = open_playback_session_impl(
        &source,
        start,
        generation,
        state.backend_request,
        #[cfg(feature = "mpv-vulkan-composited")]
        state.mpv_vulkan_compositor.as_ref(),
    );

    match opened {
        Ok(mut video) => {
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
            ui.set_video_error(e.message);
            state.is_loading_video = false;
            Task::done(P::playback_message(PlayerMessage::VideoLoadCompleted {
                attempt: state.playback_attempt,
                generation: state.playback_generation,
                success: false,
            }))
        }
    }
}

/// Whether the compiled player has the presentation host required to open
/// a new video. File compatibility is still decided by the decoder itself.
pub fn embedded_playback_ready(
    state: &PlayerDomainState,
    request: BackendRequest,
) -> bool {
    source_playback_availability(state, request, false).is_ok()
}

/// Why a new item could not start now, with a message for the viewer in
/// [`PlaybackError::message`]. Nothing is opened or reserved to find out.
///
/// `audio_only` is that of the [`PlaybackSource`]. On Linux such a source needs
/// libmpv alone, so a renderer that is missing, busy or stopping does not
/// matter. Whether there is a sound output, and whether it can decode the file,
/// is only known once it opens. That arrives as an error of the session.
pub fn source_playback_availability(
    _state: &PlayerDomainState,
    request: BackendRequest,
    audio_only: bool,
) -> Result<(), PlaybackError> {
    let target = request.resolve_for_source(audio_only)?;
    target_availability(
        target,
        #[cfg(feature = "mpv-vulkan-composited")]
        _state.mpv_vulkan_compositor.as_ref(),
    )?;
    crate::mpv_adapter::library_availability()
}

/// [`source_playback_availability`] without the cause.
pub fn source_playback_ready(
    state: &PlayerDomainState,
    request: BackendRequest,
    audio_only: bool,
) -> bool {
    source_playback_availability(state, request, audio_only).is_ok()
}

fn target_availability(
    target: PlaybackTarget,
    #[cfg(feature = "mpv-vulkan-composited")] compositor: Option<
        &Arc<MpvVulkanCompositorBroker>,
    >,
) -> Result<(), PlaybackError> {
    let detail = mpv_vulkan_composited_host_unavailability(
        target,
        #[cfg(feature = "mpv-vulkan-composited")]
        compositor,
    )
    .map(|(_, detail)| detail)
    .or_else(|| packaged_mpv_platform_unavailability(target));
    detail.map_or(Ok(()), |detail| Err(embedded_playback_unavailable(detail)))
}

/// Open the embedded player for an already resolved source.
///
/// Callers must keep authentication in [`PlaybackSource`] headers or cookies.
/// A composited load requires the app's host and cannot start from this
/// host-free entry point.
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
    )
}

pub(crate) fn open_playback_session_impl(
    source: &PlaybackSource,
    start: Duration,
    generation: SessionGeneration,
    request: BackendRequest,
    #[cfg(feature = "mpv-vulkan-composited")] compositor: Option<
        &Arc<MpvVulkanCompositorBroker>,
    >,
) -> Result<PlaybackSession, PlaybackError> {
    let target = request.resolve_for_source(source.audio_only())?;
    target_availability(
        target,
        #[cfg(feature = "mpv-vulkan-composited")]
        compositor,
    )?;

    let presentation =
        PlaybackSession::preflight_mpv_presentation(target, generation)?;
    #[cfg(feature = "mpv-vulkan-composited")]
    let adapter = MpvPlaybackAdapter::open_for_target_with_compositor(
        source,
        start,
        generation,
        target,
        compositor.cloned(),
    )?;
    #[cfg(not(feature = "mpv-vulkan-composited"))]
    let adapter =
        MpvPlaybackAdapter::open_for_target(source, start, generation, target)?;
    let report = adapter.compatibility_report();
    log::info!(
        "Using in-process mpv backend target={} (client API {}, bindings {})",
        playback_target_label(target),
        report.runtime,
        report.bindings,
    );
    Ok(PlaybackSession::from_mpv(adapter, request, presentation))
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
            if cfg!(target_os = "windows") {
                "The embedded Vulkan renderer for Windows is still in development."
            } else if cfg!(target_os = "linux") {
                "Linux playback requires an AMD GPU running Mesa’s RADV Vulkan driver."
            } else {
                "The Vulkan renderer is not ready. Check the graphics driver and restart Ferrex."
            },
        ));
    }

    #[cfg(not(feature = "mpv-vulkan-composited"))]
    Some((
        FallbackReasonCode::BackendDisabled,
        "This build lacks the embedded Vulkan renderer. Install the desktop player package.",
    ))
}

#[cfg(ferrex_webos)]
fn packaged_mpv_platform_unavailability(
    _target: PlaybackTarget,
) -> Option<&'static str> {
    // LG accepts sound and video from the same registered application.
    (!crate::webos_presenter::endpoint_available())
        .then_some("No SDL video plane has been exported.")
}

#[cfg(all(target_os = "linux", not(ferrex_webos)))]
fn packaged_mpv_platform_unavailability(
    target: PlaybackTarget,
) -> Option<&'static str> {
    mpv_linux_platform_unavailability(
        target,
        option_env!("FERREX_MPV_X11"),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var_os("WAYLAND_SOCKET").is_some(),
        std::env::var_os("DISPLAY").is_some(),
    )
}

#[cfg(not(target_os = "linux"))]
fn packaged_mpv_platform_unavailability(
    _target: PlaybackTarget,
) -> Option<&'static str> {
    None
}

#[cfg(all(target_os = "linux", any(test, not(ferrex_webos))))]
fn mpv_linux_platform_unavailability(
    target: PlaybackTarget,
    x11_profile: Option<&str>,
    has_wayland_display: bool,
    has_wayland_socket: bool,
    has_x11_display: bool,
) -> Option<&'static str> {
    // Composited playback presents through Iced's window on either display
    // server. Only mpv's own output depends on the packaged X11 driver.
    if !target.is_mpv_vulkan_composited()
        && !target.is_audio_only()
        && x11_profile == Some("disabled")
        && !has_wayland_display
        && !has_wayland_socket
        && has_x11_display
    {
        Some("This mpv output requires a Wayland session.")
    } else {
        None
    }
}

fn playback_target_label(target: PlaybackTarget) -> &'static str {
    match target {
        PlaybackTarget::MPV_INTEGRATED => "mpv-integrated",
        PlaybackTarget::MPV_VULKAN_COMPOSITED => "mpv-vulkan-composited",
        PlaybackTarget::MPV_NATIVE_WINDOW => "mpv-native-window",
        PlaybackTarget::MPV_AUDIO_ONLY => "mpv-audio-only",
    }
}

pub(crate) fn playback_content_fit(fit: ContentFit) -> PlaybackContentFit {
    match fit {
        ContentFit::Contain => PlaybackContentFit::Contain,
        ContentFit::Cover => PlaybackContentFit::Cover,
        ContentFit::Fill => PlaybackContentFit::Fill,
        ContentFit::None => PlaybackContentFit::None,
        ContentFit::ScaleDown => PlaybackContentFit::ScaleDown,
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

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::mpv_linux_platform_unavailability;
    use super::{
        media_file_metadata_indicates_hdr,
        mpv_vulkan_composited_host_unavailability,
    };
    use crate::contract::{FallbackReasonCode, PlaybackTarget};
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

    #[test]
    fn preflight_checks_the_platform_requirements_for_each_kind_of_source() {
        use crate::{contract::BackendRequest, state::PlayerDomainState};
        let state = PlayerDomainState::default();
        let ready = |audio_only| {
            super::source_playback_availability(
                &state,
                BackendRequest::Auto,
                audio_only,
            )
        };
        #[cfg(not(target_os = "windows"))]
        assert!(ready(false).is_err(), "a video needs the renderer");
        assert_eq!(
            super::embedded_playback_ready(&state, BackendRequest::Auto),
            ready(false).is_ok()
        );
        #[cfg(all(target_os = "linux", feature = "mpv", not(ferrex_webos)))]
        assert_eq!(ready(true), Ok(()));
        #[cfg(ferrex_webos)]
        for audio_only in [true, false] {
            assert!(
                ready(audio_only)
                    .unwrap_err()
                    .message
                    .contains("SDL video plane")
            );
        }
        #[cfg(all(target_os = "linux", not(feature = "mpv")))]
        assert!(ready(true).unwrap_err().message.contains("libmpv"));
    }

    #[cfg(all(target_os = "linux", feature = "mpv-vulkan-composited"))]
    #[test]
    fn a_busy_renderer_holds_up_video_but_not_sound() {
        use crate::{contract::BackendRequest, state::PlayerDomainState};
        let broker = Arc::new(MpvVulkanCompositorBroker::new());
        let _device =
            broker.register_device(Arc::new(ReadyTestDevice)).unwrap();
        let state = PlayerDomainState {
            mpv_vulkan_compositor: Some(broker.clone()),
            ..Default::default()
        };
        let ready = |audio_only| {
            super::source_playback_ready(
                &state,
                BackendRequest::Auto,
                audio_only,
            )
        };
        assert!(ready(false) && ready(true));
        broker.hold_for_test(true);
        assert!(!ready(false) && ready(true));
        broker.hold_for_test(false);
        assert!(ready(false) && ready(true));
    }

    #[test]
    fn absent_compositor_and_separate_window_requests_fail_before_open() {
        use crate::contract::{
            BackendRequest, PlaybackErrorKind, PlaybackSource,
            SessionGeneration,
        };
        let source =
            PlaybackSource::new("file:///unavailable.mkv".parse().unwrap());
        if crate::contract::default_in_process_mpv_target()
            == Some(PlaybackTarget::MPV_INTEGRATED)
        {
            return;
        }
        for request in [
            BackendRequest::Auto,
            BackendRequest::Exact(PlaybackTarget::MPV_VULKAN_COMPOSITED),
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW),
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
    fn only_mpv_owned_output_needs_the_packaged_x11_driver() {
        for target in [
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackTarget::MPV_AUDIO_ONLY,
        ] {
            assert_eq!(
                mpv_linux_platform_unavailability(
                    target,
                    Some("disabled"),
                    false,
                    false,
                    true,
                ),
                None
            );
        }
        assert!(
            mpv_linux_platform_unavailability(
                PlaybackTarget::MPV_NATIVE_WINDOW,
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
                    PlaybackTarget::MPV_NATIVE_WINDOW,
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
