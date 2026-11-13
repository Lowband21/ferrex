package com.ferrex.android.core.playback

import org.junit.Assert.*
import org.junit.Test

class PhonePlaybackOrientationPreferenceTest {
    private fun request(value: PhonePlaybackOrientationPreference, surface: PlaybackSurfaceKind = PlaybackSurfaceKind.Phone) =
        PlaybackWindowPolicy.forPlayback(surface, value.locked, value.orientation).orientationRequest

    @Test fun firstPlaybackRequestsLandscapeEvenWhenTheShellIsPortrait() {
        assertEquals(PlaybackOrientationRequest.LockedLandscape, request(PhonePlaybackOrientationPreference()))
    }

    @Test fun unlockingFollowsPhoneAndRelockingCapturesPortraitForTheNextVisit() {
        val initial = PhonePlaybackOrientationPreference()
        val unlocked = initial.withLock(false, PhonePlaybackOrientation.Portrait)
        assertEquals(PlaybackOrientationRequest.UserControlled, request(unlocked))
        val lockedPortrait = unlocked.withLock(true, PhonePlaybackOrientation.Portrait)
        assertEquals(PlaybackOrientationRequest.LockedPortrait, request(lockedPortrait))
        assertEquals(PlaybackOrientationRequest.LockedPortrait, request(lockedPortrait.copy()))
        assertEquals(PlaybackOrientationRequest.None, request(lockedPortrait, PlaybackSurfaceKind.Tv))
        assertEquals(PlaybackOrientationRequest.None, request(unlocked, PlaybackSurfaceKind.Tv))
    }

    @Test fun displayRotationDistinguishesReverseShapesAndNaturalLandscape() {
        assertEquals(PhonePlaybackOrientation.Portrait, PhonePlaybackOrientation.fromDisplay(true, 0))
        assertEquals(PhonePlaybackOrientation.Landscape, PhonePlaybackOrientation.fromDisplay(false, 1))
        assertEquals(PhonePlaybackOrientation.ReversePortrait, PhonePlaybackOrientation.fromDisplay(true, 2))
        assertEquals(PhonePlaybackOrientation.ReverseLandscape, PhonePlaybackOrientation.fromDisplay(false, 3))
        assertEquals(PhonePlaybackOrientation.Landscape, PhonePlaybackOrientation.fromDisplay(false, 0))
        assertEquals(PhonePlaybackOrientation.ReversePortrait, PhonePlaybackOrientation.fromDisplay(true, 1))
        assertEquals(PhonePlaybackOrientation.ReverseLandscape, PhonePlaybackOrientation.fromDisplay(false, 2))
        assertEquals(PhonePlaybackOrientation.Portrait, PhonePlaybackOrientation.fromDisplay(true, 3))
        assertEquals(PlaybackOrientationRequest.LockedReverseLandscape, request(
            PhonePlaybackOrientationPreference().withLock(true, PhonePlaybackOrientation.ReverseLandscape)))
    }
}
