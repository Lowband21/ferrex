use std::collections::HashSet;

use serde::Serialize;

use super::{
    FallbackReason, FallbackReasonCode, PlaybackError, PlaybackErrorKind,
    PlaybackTarget,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendRequest {
    Auto,
    Exact(PlaybackTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlaybackRequirements {
    /// Reject presentation paths that cannot preserve native HDR signaling.
    pub native_hdr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendCandidate {
    pub target: PlaybackTarget,
    pub available: bool,
    pub native_hdr: bool,
    pub unavailable_reason: Option<FallbackReasonCode>,
}

impl BackendCandidate {
    pub const fn available(target: PlaybackTarget, native_hdr: bool) -> Self {
        Self {
            target,
            available: true,
            native_hdr,
            unavailable_reason: None,
        }
    }

    pub const fn unavailable(
        target: PlaybackTarget,
        reason: FallbackReasonCode,
    ) -> Self {
        Self {
            target,
            available: false,
            native_hdr: false,
            unavailable_reason: Some(reason),
        }
    }
}

/// Ordered rollout and fallback policy. Availability is supplied separately so
/// policy remains deterministic and straightforward to test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackPolicy {
    pub auto_order: Vec<PlaybackTarget>,
    pub fallback_order: Vec<PlaybackTarget>,
    pub allow_explicit_fallback: bool,
}

impl FallbackPolicy {
    /// Prefer the built in-process mpv target. macOS requires an embedded
    /// renderer and reports failures without a fallback chain.
    pub fn migration_default() -> Self {
        // A missing host, a failed import and a renderer error all belong to
        // the current playback attempt. Never retry that attempt in another VO.
        if cfg!(target_os = "macos") {
            return Self {
                auto_order: vec![PlaybackTarget::MPV_VULKAN_COMPOSITED],
                ..Self::strict()
            };
        }
        let mut auto_order = Vec::new();
        if let Some(target) = default_in_process_mpv_target() {
            auto_order.push(target);
        }
        auto_order.extend([
            PlaybackTarget::GSTREAMER_INTEGRATED,
            PlaybackTarget::GSTREAMER_EMBEDDED,
        ]);

        Self {
            auto_order,
            fallback_order: vec![
                PlaybackTarget::MPV_NATIVE_WINDOW,
                PlaybackTarget::GSTREAMER_INTEGRATED,
                PlaybackTarget::GSTREAMER_EMBEDDED,
                PlaybackTarget::EXTERNAL_MPV,
            ],
            allow_explicit_fallback: true,
        }
    }

    /// Require the exact target requested by the caller.
    pub fn strict() -> Self {
        Self {
            auto_order: Vec::new(),
            fallback_order: Vec::new(),
            allow_explicit_fallback: false,
        }
    }
}

/// The in-process mpv presentation target enabled by this build.
///
/// macOS always requires the embedded renderer, including in a build
/// missing its dependencies. Other platforms keep their migration policy.
pub const fn default_in_process_mpv_target() -> Option<PlaybackTarget> {
    if cfg!(target_os = "macos") {
        Some(PlaybackTarget::MPV_VULKAN_COMPOSITED)
    } else if !cfg!(feature = "mpv") {
        None
    } else if cfg!(all(feature = "mpv-vulkan-composited", target_os = "linux"))
    {
        Some(PlaybackTarget::MPV_VULKAN_COMPOSITED)
    } else if cfg!(target_os = "windows") {
        Some(PlaybackTarget::MPV_INTEGRATED)
    } else {
        Some(PlaybackTarget::MPV_NATIVE_WINDOW)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionDecision {
    pub selected: PlaybackTarget,
    pub fallback: Option<FallbackReason>,
}

/// Select a backend without probing global process state or mutating defaults.
///
/// For HDR-required content, candidates lacking native HDR signaling are
/// rejected rather than silently selecting an SDR frame-upload path.
pub fn select_backend(
    request: BackendRequest,
    requirements: PlaybackRequirements,
    policy: &FallbackPolicy,
    candidates: &[BackendCandidate],
) -> Result<SelectionDecision, PlaybackError> {
    let mut ordered = match request {
        BackendRequest::Auto => policy.auto_order.clone(),
        BackendRequest::Exact(target) => vec![target],
    };

    if matches!(request, BackendRequest::Auto) || policy.allow_explicit_fallback
    {
        ordered.extend(policy.fallback_order.iter().copied());
    }

    // A Ferrex-owned Vulkan request, including the composited Auto default, may
    // degrade to another Ferrex-owned presentation path, but it must never
    // silently create an mpv native window or launch a separate mpv window.
    let composited_request = match request {
        BackendRequest::Exact(target) => target.is_mpv_vulkan_composited(),
        BackendRequest::Auto => policy
            .auto_order
            .first()
            .is_some_and(|target| target.is_mpv_vulkan_composited()),
    };
    if composited_request {
        ordered.retain(|target| {
            *target != PlaybackTarget::MPV_NATIVE_WINDOW
                && *target != PlaybackTarget::EXTERNAL_MPV
        });
    }

    let mut seen = HashSet::new();
    ordered.retain(|target| seen.insert(*target));

    let requested_target = ordered.first().copied();
    if cfg!(target_os = "macos") {
        ordered.retain(|target| {
            target.is_mpv_vulkan_composited()
                && Some(*target) == requested_target
        });
    }
    let mut first_rejection = None;

    for target in ordered {
        let rejection = match candidates
            .iter()
            .find(|candidate| candidate.target == target)
        {
            None => Some((
                FallbackReasonCode::RequestedUnavailable,
                "target was not reported by runtime capability discovery",
            )),
            Some(candidate) if !candidate.available => Some((
                candidate
                    .unavailable_reason
                    .unwrap_or(FallbackReasonCode::RequestedUnavailable),
                "target is unavailable in this runtime",
            )),
            Some(candidate)
                if requirements.native_hdr && !candidate.native_hdr =>
            {
                Some((
                    FallbackReasonCode::MissingCapability,
                    "target cannot preserve required native HDR signaling",
                ))
            }
            Some(_) => None,
        };

        if let Some(rejection) = rejection {
            first_rejection.get_or_insert(rejection);
            continue;
        }

        let fallback = requested_target
            .filter(|requested| *requested != target)
            .map(|requested| {
                let (code, detail) = first_rejection.unwrap_or((
                    FallbackReasonCode::Policy,
                    "selected by fallback policy",
                ));
                FallbackReason {
                    code,
                    from: Some(requested),
                    to: target,
                    detail: detail.to_string(),
                }
            });

        return Ok(SelectionDecision {
            selected: target,
            fallback,
        });
    }

    let mut error = PlaybackError::new(
        PlaybackErrorKind::BackendUnavailable,
        if requirements.native_hdr {
            "no available playback target satisfies native HDR requirements"
        } else {
            "no playback target is available"
        },
    );
    error.recoverable = true;
    error.backend = requested_target.map(|target| target.backend);
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_auto_prefers_the_built_target_and_retains_gstreamer() {
        let mut candidates = vec![
            BackendCandidate::available(
                PlaybackTarget::GSTREAMER_EMBEDDED,
                false,
            ),
            BackendCandidate::available(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                true,
            ),
        ];
        if let Some(target) = default_in_process_mpv_target() {
            candidates.push(BackendCandidate::available(target, true));
        }

        let decision = select_backend(
            BackendRequest::Auto,
            PlaybackRequirements::default(),
            &FallbackPolicy::migration_default(),
            &candidates,
        )
        .unwrap();

        if let Some(target) = default_in_process_mpv_target() {
            assert_eq!(decision.selected, target);
            assert!(decision.fallback.is_none());
        } else {
            assert_eq!(decision.selected, PlaybackTarget::GSTREAMER_EMBEDDED);
            assert_eq!(
                decision.fallback.unwrap().from,
                Some(PlaybackTarget::GSTREAMER_INTEGRATED)
            );
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn composited_auto_falls_back_to_gstreamer_not_an_mpv_window() {
        let candidates = [
            BackendCandidate::unavailable(
                PlaybackTarget::MPV_VULKAN_COMPOSITED,
                FallbackReasonCode::InitializationFailed,
            ),
            BackendCandidate::available(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                true,
            ),
            BackendCandidate::available(PlaybackTarget::EXTERNAL_MPV, true),
            BackendCandidate::available(
                PlaybackTarget::GSTREAMER_EMBEDDED,
                false,
            ),
        ];

        let policy = FallbackPolicy {
            auto_order: vec![
                PlaybackTarget::MPV_VULKAN_COMPOSITED,
                PlaybackTarget::GSTREAMER_INTEGRATED,
                PlaybackTarget::GSTREAMER_EMBEDDED,
            ],
            ..FallbackPolicy::migration_default()
        };
        let decision = select_backend(
            BackendRequest::Auto,
            PlaybackRequirements::default(),
            &policy,
            &candidates,
        )
        .unwrap();

        assert_eq!(decision.selected, PlaybackTarget::GSTREAMER_EMBEDDED);
        let fallback = decision.fallback.unwrap();
        assert_eq!(fallback.code, FallbackReasonCode::InitializationFailed);
        assert_eq!(fallback.from, Some(PlaybackTarget::MPV_VULKAN_COMPOSITED));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn integrated_mpv_failure_falls_back_to_native_window() {
        let candidates = [
            BackendCandidate::unavailable(
                PlaybackTarget::MPV_INTEGRATED,
                FallbackReasonCode::PresenterFailed,
            ),
            BackendCandidate::available(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                true,
            ),
        ];

        let decision = select_backend(
            BackendRequest::Exact(PlaybackTarget::MPV_INTEGRATED),
            PlaybackRequirements::default(),
            &FallbackPolicy::migration_default(),
            &candidates,
        )
        .unwrap();

        assert_eq!(decision.selected, PlaybackTarget::MPV_NATIVE_WINDOW);
        assert_eq!(
            decision.fallback.unwrap().code,
            FallbackReasonCode::PresenterFailed
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn composited_mpv_failure_never_creates_an_mpv_owned_window() {
        let candidates = [
            BackendCandidate::unavailable(
                PlaybackTarget::MPV_VULKAN_COMPOSITED,
                FallbackReasonCode::MissingCapability,
            ),
            BackendCandidate::available(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                true,
            ),
            BackendCandidate::available(PlaybackTarget::EXTERNAL_MPV, true),
            BackendCandidate::available(
                PlaybackTarget::GSTREAMER_EMBEDDED,
                false,
            ),
        ];

        let decision = select_backend(
            BackendRequest::Exact(PlaybackTarget::MPV_VULKAN_COMPOSITED),
            PlaybackRequirements::default(),
            &FallbackPolicy::migration_default(),
            &candidates,
        )
        .unwrap();

        assert_eq!(decision.selected, PlaybackTarget::GSTREAMER_EMBEDDED);
        let fallback = decision.fallback.unwrap();
        assert_eq!(fallback.code, FallbackReasonCode::MissingCapability);
        assert_eq!(fallback.from, Some(PlaybackTarget::MPV_VULKAN_COMPOSITED));
        assert_eq!(fallback.to, PlaybackTarget::GSTREAMER_EMBEDDED);
    }

    #[test]
    fn composited_mpv_failure_errors_when_only_mpv_windows_are_available() {
        let candidates = [
            BackendCandidate::unavailable(
                PlaybackTarget::MPV_VULKAN_COMPOSITED,
                FallbackReasonCode::MissingCapability,
            ),
            BackendCandidate::available(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                true,
            ),
            BackendCandidate::available(PlaybackTarget::EXTERNAL_MPV, true),
        ];

        let error = select_backend(
            BackendRequest::Exact(PlaybackTarget::MPV_VULKAN_COMPOSITED),
            PlaybackRequirements::default(),
            &FallbackPolicy::migration_default(),
            &candidates,
        )
        .unwrap_err();

        assert_eq!(error.kind, PlaybackErrorKind::BackendUnavailable);
        assert_eq!(error.backend, Some(super::super::BackendKind::Mpv));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn hdr_requirement_never_selects_sdr_frame_upload_fallback() {
        let candidates = [
            BackendCandidate::available(
                PlaybackTarget::GSTREAMER_EMBEDDED,
                false,
            ),
            BackendCandidate::available(
                PlaybackTarget::MPV_NATIVE_WINDOW,
                true,
            ),
        ];

        let decision = select_backend(
            BackendRequest::Exact(PlaybackTarget::GSTREAMER_EMBEDDED),
            PlaybackRequirements { native_hdr: true },
            &FallbackPolicy::migration_default(),
            &candidates,
        )
        .unwrap();

        assert_eq!(decision.selected, PlaybackTarget::MPV_NATIVE_WINDOW);
        assert_eq!(
            decision.fallback.unwrap().code,
            FallbackReasonCode::MissingCapability
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_refuses_window_targets_even_when_advertised_and_explicit() {
        let policy = FallbackPolicy::migration_default();
        let forbidden = [
            PlaybackTarget::MPV_INTEGRATED,
            PlaybackTarget::MPV_NATIVE_WINDOW,
            PlaybackTarget::EXTERNAL_MPV,
            PlaybackTarget::GSTREAMER_EMBEDDED,
            PlaybackTarget::GSTREAMER_INTEGRATED,
        ];
        let candidates =
            forbidden.map(|target| BackendCandidate::available(target, true));
        for request in std::iter::once(BackendRequest::Auto)
            .chain(forbidden.map(BackendRequest::Exact))
        {
            assert_eq!(
                select_backend(
                    request,
                    PlaybackRequirements::default(),
                    &policy,
                    &candidates
                )
                .unwrap_err()
                .kind,
                PlaybackErrorKind::BackendUnavailable
            );
        }
    }

    #[test]
    fn strict_request_reports_unavailable_instead_of_falling_back() {
        let candidates = [BackendCandidate::unavailable(
            PlaybackTarget::MPV_INTEGRATED,
            FallbackReasonCode::UnsupportedPlatform,
        )];

        let error = select_backend(
            BackendRequest::Exact(PlaybackTarget::MPV_INTEGRATED),
            PlaybackRequirements::default(),
            &FallbackPolicy::strict(),
            &candidates,
        )
        .unwrap_err();

        assert_eq!(error.kind, PlaybackErrorKind::BackendUnavailable);
        assert_eq!(error.backend, Some(super::super::BackendKind::Mpv));
    }
}
