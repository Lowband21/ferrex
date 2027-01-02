@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.os.Looper
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class PlaybackFeedbackEventTest {
    @Test fun nativeRecoveryPauseAndEndClearRecoverableTextBeforeTheNextPollButKeepFatalRecovery() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        var wanted = true; var nativePlaying = false; var state = Player.STATE_BUFFERING
        var loadFailure: PlaybackFailure? = null
        lateinit var events: SessionPlayer.Events
        val available = Player.Commands.Builder().add(Player.COMMAND_GET_VOLUME).build()
        val native = java.lang.reflect.Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getApplicationLooper" -> Looper.getMainLooper()
                "getAvailableCommands" -> available
                "isCommandAvailable" -> available.contains(args!![0] as Int)
                "getPlayWhenReady" -> wanted
                "isPlaying" -> nativePlaying
                "getPlaybackState" -> state
                "getCurrentPosition" -> 700L
                "getDuration" -> 1000L
                "getVolume" -> 1f
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false; java.lang.Integer.TYPE -> 0; java.lang.Long.TYPE -> 0L
                    java.lang.Float.TYPE -> 0f; else -> null
                }
            }
        } as Player
        val host = PlaybackSessionHost({ null }, MutableStateFlow(0), {
            object : SessionPlayer {
                override val media3 = native
                override val positionMs = 700L
                override val durationMs = 1000L
                override val playing get() = nativePlaying
                override fun signals(nowMs: Long) = PlaybackFeedbackSignals(nowMs, rendered = true, wanted = wanted,
                    playing = nativePlaying, buffering = state == Player.STATE_BUFFERING, loading = true, ended = state == Player.STATE_ENDED,
                    bufferReadinessPercent = 42, loadFailure = loadFailure)
                override fun prepare(playback: PreparedPlayback) {}
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope, clock = { testScheduler.currentTime })
        val route = PlaybackRouteContract("file", "media", BrowseMediaType.Movie, 0.0, false, "source")
        val bound = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://fixture.test/stream", 0, 60)) })
        try {
            assertTrue(host.launchReceived(BoundPlaybackTarget(route, bound), 0.0, false) is PlaybackAdmission.Ready); runCurrent()
            for (recovery in listOf("playing", "paused", "ended", "other-ready-stage")) {
                wanted = true; nativePlaying = false; state = Player.STATE_BUFFERING
                loadFailure = if (recovery == "paused") PlaybackFailureMapper.network("Retrying") else null
                advanceTimeBy(3_500); runCurrent()
                assertTrue(host.feedback.value.kind in setOf(PlaybackFeedbackKind.Buffering, PlaybackFeedbackKind.ConnectionProblem))
                assertTrue(host.feedback.value.text.contains("42%"))
                assertFalse(host.runs.value)
                val time = testScheduler.currentTime
                when (recovery) { "playing" -> { nativePlaying = true; state = Player.STATE_READY }; "paused" -> wanted = false; "ended" -> state = Player.STATE_ENDED; "other-ready-stage" -> state = Player.STATE_READY }
                events.changed()
                assertEquals(time, testScheduler.currentTime)
                assertEquals(PlaybackFeedbackKind.None, host.feedback.value.kind)
                advanceTimeBy(250); runCurrent()
                assertEquals(recovery == "playing", host.runs.value)
            }
            wanted = true; nativePlaying = false; state = Player.STATE_READY
            events.error(PlaybackFailureMapper.network("Fatal failure").copy(autoRetryable = false)); runCurrent()
            advanceTimeBy(250); runCurrent()
            assertTrue(host.feedback.value.panel)
            wanted = false; events.changed()
            assertEquals(PlaybackFeedbackKind.Failure, host.feedback.value.kind)
            assertTrue(host.feedback.value.panel)
        } finally { host.close(); Dispatchers.resetMain() }
    }
}
