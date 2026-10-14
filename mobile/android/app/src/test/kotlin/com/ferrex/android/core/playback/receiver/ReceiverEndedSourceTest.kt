@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ReceiverEndedSourceTest {
    @Test fun originalNormalEofAndQueueJoinedEndedSnapshotUseTheSameActualPositionWithoutReopeningControls() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        val entered = CountDownLatch(1); val released = CountDownLatch(1)
        val changes = MutableStateFlow(0)
        var state = Player.STATE_IDLE; var loads = 0
        var normalEof: Pair<Long, Long>? = null
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
        val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
            "getApplicationLooper" -> queue.applicationLooper
            "getPlaybackLooper" -> queue.playbackLooper
            "createMessage" -> queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlaybackState" -> state
            "getCurrentPosition" -> 48000L
            "getDuration" -> 100000L
            "getVolume" -> 0.6f
            "getPlayWhenReady", "isPlaying" -> false
            "getPlayerError" -> null
            "hashCode" -> System.identityHashCode(self)
            "equals" -> self === args?.get(0)
            else -> null
        } } as ExoPlayer
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes, {
            object : SessionPlayer {
                override val media3 = native
                override val positionMs = 48000L
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++; state = Player.STATE_READY; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        var projection: ReceiverNativeSnapshotOwner? = null
        try {
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val context = ServiceIssuedPlaybackContext(rxContext(), 5)
            val binding = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
            }, { true }, {}, {}, { _, _ -> error("No Stop during final sample") }, preparationSource = PlaybackPreparationSource {
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", 0, 60))
            }, ended = { position, duration -> normalEof = position to duration })
            assertTrue(host.launchExecution(PlaybackExecution(context, route, binding, changes))); runCurrent()
            val facts = ReceiverEnrollmentFacts(rxEndpoint(), ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            val snapshots = ReceiverNativeSnapshotOwner(host, rxScope(), facts, backgroundScope).also { projection = it }
            val port = Media3ReceiverNativePort(host, snapshots); runCurrent()
            val original = snapshots.snapshot()!!.expected()
            assertNull(port.captureEndedSource(original)) // A paused/ready source is not an EOF witness.
            state = Player.STATE_ENDED; events.changed(); events.ended(); runCurrent()
            assertEquals(48000L to 100000L, normalEof)
            assertNull(host.beginNativeObservation(host.launchId, context))
            queue.createMessage { _, _ -> entered.countDown(); released.await() }.setLooper(queue.playbackLooper).send()
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            val captured = backgroundScope.async { port.captureEndedSource(original) }; runCurrent()
            assertFalse(captured.isCompleted)
            val generation = host.nativeGeneration
            host.retry(host.launchId); runCurrent()
            assertEquals(1, loads); assertEquals(generation, host.nativeGeneration)
            released.countDown()
            val actual = withContext(Dispatchers.Default) { withTimeout(5000) { captured.await() } }!!
            assertEquals(RuntimeState.Ended, actual.state)
            assertEquals(original.fence, actual.fence)
            assertEquals(original.context, actual.context)
            assertTrue(actual.sequence > original.snapshotSequence)
            assertEquals(normalEof!!.first, actual.position!!.positionMs)
            assertEquals(normalEof!!.second, actual.position!!.durationMs)
            assertNull(host.beginNativeObservation(host.launchId, context))
            port.joinDispatchBarrier()
        } finally { released.countDown(); projection?.close(); host.finish(authorized = false); host.close(); queue.release(); Dispatchers.resetMain() }
    }
}
