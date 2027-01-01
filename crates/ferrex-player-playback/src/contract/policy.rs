use serde::Serialize;

use super::{BackendKind, PlaybackError, PlaybackErrorKind, PlaybackTarget};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendRequest {
    Auto,
    Exact(PlaybackTarget),
    /// A disposable decoder used by linked-library integration tests.
    #[cfg(feature = "test-support")]
    NativeWindowProbe,
}

/// The desktop renderer is selected independently of linkage. A validation
/// build without the renderer must report that fact when a load is attempted.
pub fn default_in_process_mpv_target() -> Option<PlaybackTarget> {
    if cfg!(ferrex_webos) {
        return Some(PlaybackTarget::MPV_INTEGRATED);
    }
    #[cfg(all(target_os = "windows", feature = "mpv", feature = "ui"))]
    if crate::windows_presenter::WindowsPresenterBuildMode::compiled()
        == crate::windows_presenter::WindowsPresenterBuildMode::Spike
    {
        return Some(PlaybackTarget::MPV_INTEGRATED);
    }
    cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ))
    .then_some(PlaybackTarget::MPV_VULKAN_COMPOSITED)
}

impl BackendRequest {
    /// The target for one source. On Linux sound without a picture never
    /// waits for the renderer. The source decides, not the request, so that a
    /// request left over from music cannot open a video without its picture.
    pub(crate) fn resolve_for_source(
        self,
        audio_only: bool,
    ) -> Result<PlaybackTarget, PlaybackError> {
        const AUDIO: PlaybackTarget = PlaybackTarget::MPV_AUDIO_ONLY;
        if cfg!(target_os = "linux")
            && audio_only
            && matches!(self, Self::Auto | Self::Exact(AUDIO))
        {
            return Ok(AUDIO);
        }
        self.resolve()
    }

    /// Ordinary loads and preallocated companion workers share this boundary.
    /// A missing renderer never authorizes a second target or a separate window.
    pub(crate) fn resolve(self) -> Result<PlaybackTarget, PlaybackError> {
        let default = default_in_process_mpv_target();
        match self {
            Self::Auto => default,
            #[cfg(feature = "test-support")]
            Self::NativeWindowProbe => Some(PlaybackTarget::MPV_NATIVE_WINDOW),
            Self::Exact(target) => default.filter(|allowed| *allowed == target),
        }
        .ok_or_else(|| {
            embedded_playback_unavailable(
                "This presentation mode is unavailable on this platform.",
            )
        })
    }
}

pub(crate) fn embedded_playback_unavailable(detail: &str) -> PlaybackError {
    let mut error = PlaybackError::new(
        PlaybackErrorKind::BackendUnavailable,
        format!("Unable to start embedded mpv playback. {detail}"),
    );
    error.backend = Some(BackendKind::Mpv);
    error.recoverable = true;
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_source_without_a_picture_selects_the_audio_target() {
        let audio = PlaybackTarget::MPV_AUDIO_ONLY;
        let auto = BackendRequest::Auto;
        assert_eq!(auto.resolve_for_source(false), auto.resolve());
        assert!(
            BackendRequest::Exact(audio)
                .resolve_for_source(false)
                .is_err()
        );
        // An empty receiver runtime does not know its source yet.
        assert!(BackendRequest::Exact(audio).resolve().is_err());
        #[cfg(target_os = "linux")]
        for request in [auto, BackendRequest::Exact(audio)] {
            assert_eq!(request.resolve_for_source(true), Ok(audio));
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(auto.resolve_for_source(true), auto.resolve());
        #[cfg(feature = "test-support")]
        assert_eq!(
            BackendRequest::NativeWindowProbe.resolve_for_source(true),
            Ok(PlaybackTarget::MPV_NATIVE_WINDOW)
        );
    }

    #[test]
    fn desktop_selection_never_substitutes_a_separate_window() {
        assert!(
            BackendRequest::Exact(PlaybackTarget::MPV_NATIVE_WINDOW)
                .resolve()
                .is_err()
        );
        if let Some(target) = default_in_process_mpv_target() {
            assert_eq!(BackendRequest::Auto.resolve().unwrap(), target);
            assert_eq!(
                BackendRequest::Exact(target).resolve().unwrap(),
                target
            );
            assert!(
                target.is_mpv_vulkan_composited()
                    || target.uses_native_presenter()
            );
        }
    }
}
