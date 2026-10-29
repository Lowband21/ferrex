package com.ferrex.android.core.playback

import android.app.Activity
import android.app.Application
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, sdk = [28])
class PlaybackActivityVisibilityTest {
    @Test fun actualActivityCallbacksKeepReceiverVisibleAcrossOverlappingWindowsAndRecreation() {
        val states = mutableListOf<Boolean>()
        val presence = PlaybackActivityVisibility(states::add)
        val app = RuntimeEnvironment.getApplication()
        app.registerActivityLifecycleCallbacks(presence)
        val first = Robolectric.buildActivity(Activity::class.java)
        val replacement = Robolectric.buildActivity(Activity::class.java)
        try {
            first.create().start().resume()
            assertTrue(presence.visible)
            replacement.create().start().resume()
            first.pause().stop().destroy()
            assertTrue("Stopping an older window cannot mark the replacement TV/phone window background", presence.visible)
            assertEquals(listOf(true), states)
            replacement.pause().stop().destroy()
            assertFalse(presence.visible)
            assertEquals(listOf(true, false), states)
        } finally { app.unregisterActivityLifecycleCallbacks(presence); presence.close() }
    }

    @Test fun aLatePlaybackGraphCanReadCurrentVisibilityWithoutWaitingForAnotherActivityStart() {
        val presence = PlaybackActivityVisibility { }
        val app = RuntimeEnvironment.getApplication()
        app.registerActivityLifecycleCallbacks(presence)
        val activity = Robolectric.buildActivity(Activity::class.java).create().start().resume()
        try {
            // Foundation initializes remote.visible from this snapshot when the retained graph is created.
            assertTrue(presence.visible)
            activity.pause().stop()
            assertFalse(presence.visible)
            activity.restart().start().resume()
            assertTrue(presence.visible)
            activity.pause().stop().destroy()
        } finally { app.unregisterActivityLifecycleCallbacks(presence); presence.close() }
    }

    @Test fun disposingTheGraphRevokesVisibilityAndLateCallbacksCannotReviveIt() {
        val states = mutableListOf<Boolean>()
        val presence = PlaybackActivityVisibility(states::add)
        val activity = Robolectric.buildActivity(Activity::class.java).get()
        presence.onActivityStarted(activity)
        presence.close()
        presence.onActivityStopped(activity)
        presence.onActivityDestroyed(activity)
        presence.onActivityStarted(activity)
        assertFalse(presence.visible)
        assertEquals(listOf(true, false), states)
    }
}
