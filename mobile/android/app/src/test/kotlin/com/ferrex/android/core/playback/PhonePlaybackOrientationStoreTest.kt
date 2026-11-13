package com.ferrex.android.core.playback

import android.app.Application
import android.content.Context
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PhonePlaybackOrientationStoreTest {
    @Test fun newVisitsReadBothLockAndOrientationAndUnlockedVisitsKeepFollowingPhone() {
        val context = RuntimeEnvironment.getApplication()
        context.getSharedPreferences("phone-playback-orientation-v1", Context.MODE_PRIVATE).edit().clear().commit()
        val first = PhonePlaybackOrientationStore(context)
        assertEquals(PhonePlaybackOrientationPreference(), first.read())
        first.write(first.read().withLock(true, PhonePlaybackOrientation.Portrait))
        val nextVisit = PhonePlaybackOrientationStore(context)
        assertEquals(PhonePlaybackOrientationPreference(true, PhonePlaybackOrientation.Portrait), nextVisit.read())
        nextVisit.write(nextVisit.read().withLock(false, PhonePlaybackOrientation.Landscape))
        val unlockedVisit = PhonePlaybackOrientationStore(context).read()
        assertFalse(unlockedVisit.locked)
        assertEquals(PlaybackOrientationRequest.UserControlled, PlaybackWindowPolicy.forPlayback(
            PlaybackSurfaceKind.Phone, unlockedVisit.locked, unlockedVisit.orientation).orientationRequest)
    }
}
