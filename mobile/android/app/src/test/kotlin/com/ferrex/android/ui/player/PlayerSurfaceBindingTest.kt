@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.app.Activity
import android.graphics.SurfaceTexture
import android.os.Looper
import android.view.Surface
import android.view.SurfaceView
import android.view.SurfaceHolder
import androidx.media3.common.*
import androidx.media3.ui.PlayerView
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowSurface
import org.robolectric.shadows.ShadowSurfaceView
import java.lang.reflect.Proxy

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], shadows = [PlayerSurfaceBindingTest.ReadySurface::class, PlayerSurfaceBindingTest.PresentSurfaceView::class])
class PlayerSurfaceBindingTest {
    @Implements(Surface::class)
    class ReadySurface : ShadowSurface() { @Implementation override fun isValid() = true }
    @Implements(SurfaceView::class)
    class PresentSurfaceView : ShadowSurfaceView() {
        private val output = Surface(SurfaceTexture(0))
        private val fixtureHolder = object : FakeSurfaceHolder() { override fun getSurface(): Surface = output }
        @Implementation override fun getHolder(): SurfaceHolder = fixtureHolder
    }
    private class Native {
        val effects = mutableListOf<String>()
        var playing = false
        var position = 73600L
        var detached: (() -> Unit)? = null
        val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args -> when (method.name) {
            "getApplicationLooper" -> Looper.getMainLooper()
            "getAvailableCommands" -> Player.Commands.Builder().add(Player.COMMAND_SET_VIDEO_SURFACE).build()
            "isCommandAvailable" -> args!![0] == Player.COMMAND_SET_VIDEO_SURFACE
            "getPlaybackState" -> Player.STATE_READY
            "getPlayWhenReady", "isPlaying" -> playing
            "getCurrentPosition", "getContentPosition", "getBufferedPosition" -> position
            "getCurrentTimeline" -> Timeline.EMPTY
            "getCurrentTracks" -> Tracks.EMPTY
            "getVideoSize" -> VideoSize(640, 360)
            "getCurrentMediaItemIndex" -> 0
            "getMediaMetadata" -> MediaMetadata.EMPTY
            "setVideoSurfaceView" -> { effects += "attach"; null }
            "clearVideoSurfaceView" -> { effects += "detach"; detached?.invoke(); null }
            "play", "pause", "seekTo", "setPlayWhenReady", "setVolume", "prepare" -> { effects += method.name; null }
            "hashCode" -> System.identityHashCode(self)
            "equals" -> self === args?.get(0)
            else -> null
        } } as Player
    }
    private fun exercise(block: (PlayerView) -> Unit) {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().visible().get()
        val view = PlayerView(activity).apply { useController = false }
        activity.setContentView(view)
        view.layout(0, 0, 640, 360)
        assertTrue(view.isAttachedToWindow)
        try { block(view) } finally { view.player = null; activity.finish() }
    }
    @Test fun pausedReadyBindingNeverClearsOutputOrChangesPlaybackAfterSurfaceAttachment() = exercise { view ->
        val native = Native(); view.bindPlaybackPlayer(native.player) { true }; native.effects.clear()
        view.viewTreeObserver.dispatchOnPreDraw()
        assertTrue(native.effects.isEmpty())
        assertEquals(73600L, native.position); assertFalse(native.playing)
        native.effects.clear(); view.viewTreeObserver.dispatchOnPreDraw(); assertTrue(native.effects.isEmpty())
    }
    @Test fun replacedViewOrNewerInputCannotRunTheQueuedPausedSurfaceRefresh() = exercise { view ->
        val old = Native(); val fresh = Native()
        view.bindPlaybackPlayer(old.player) { true }
        view.bindPlaybackPlayer(fresh.player) { true }
        old.effects.clear(); fresh.effects.clear()
        view.viewTreeObserver.dispatchOnPreDraw()
        assertTrue(old.effects.isEmpty()); assertTrue(fresh.effects.isEmpty())
    }
    @Test fun synchronousDetachCallbackCannotStrandTheCurrentOutput() = exercise { view ->
        val native = Native(); var current = true
        native.detached = { current = false }
        view.bindPlaybackPlayer(native.player) { current }; native.effects.clear()
        view.viewTreeObserver.dispatchOnPreDraw()
        assertTrue(current); assertTrue(native.effects.isEmpty()); assertSame(native.player, view.player)
    }
    @Test fun playingOrSeekingBeforePredrawKeepsTheNewerInputUntouched() = exercise { view ->
        val native = Native(); var current = true
        view.bindPlaybackPlayer(native.player) { current }; native.effects.clear()
        current = false; native.position = 80000; native.playing = true
        view.viewTreeObserver.dispatchOnPreDraw()
        assertTrue(native.effects.isEmpty()); assertEquals(80000L, native.position); assertTrue(native.playing)
    }
}
