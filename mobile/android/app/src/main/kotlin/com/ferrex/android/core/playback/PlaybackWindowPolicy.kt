package com.ferrex.android.core.playback

enum class PlaybackSurfaceKind {
    Phone,
    Tv,
}

enum class PlaybackOrientationRequest {
    None,
    LockedPortrait,
    LockedLandscape,
    LockedReversePortrait,
    LockedReverseLandscape,
    UserControlled,
}

data class PlaybackWindowPolicyDecision(
    val immersiveFullscreen: Boolean,
    val transientSystemBarsBySwipe: Boolean,
    val orientationRequest: PlaybackOrientationRequest,
    val showsOrientationLockControl: Boolean,
)

object PlaybackWindowPolicy {
    fun forPlayback(
        surface: PlaybackSurfaceKind,
        phoneOrientationLocked: Boolean,
        phoneLockedOrientation: PhonePlaybackOrientation = PhonePlaybackOrientation.Landscape,
    ): PlaybackWindowPolicyDecision = when (surface) {
        PlaybackSurfaceKind.Phone -> PlaybackWindowPolicyDecision(
            immersiveFullscreen = true,
            transientSystemBarsBySwipe = true,
            orientationRequest = if (phoneOrientationLocked) {
                when (phoneLockedOrientation) {
                    PhonePlaybackOrientation.Portrait -> PlaybackOrientationRequest.LockedPortrait
                    PhonePlaybackOrientation.Landscape -> PlaybackOrientationRequest.LockedLandscape
                    PhonePlaybackOrientation.ReversePortrait -> PlaybackOrientationRequest.LockedReversePortrait
                    PhonePlaybackOrientation.ReverseLandscape -> PlaybackOrientationRequest.LockedReverseLandscape
                }
            } else {
                PlaybackOrientationRequest.UserControlled
            },
            showsOrientationLockControl = true,
        )
        PlaybackSurfaceKind.Tv -> PlaybackWindowPolicyDecision(
            immersiveFullscreen = true,
            transientSystemBarsBySwipe = true,
            orientationRequest = PlaybackOrientationRequest.None,
            showsOrientationLockControl = false,
        )
    }
}
