@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.LivePlaybackState
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class NativePlaybackObservationTest {
    @Test fun httpAndSocketShareNativeOrderForOppositeStateChangesAtTheSamePosition() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        var wantsPlay = true
        var ready = false
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
        val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
                "getCurrentPosition" -> 12_000L
                "getDuration" -> 100_000L
                "getVolume" -> 0.6f
                "getPlayWhenReady", "isPlaying" -> wantsPlay
                "getPlayerError" -> null
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            }
        } as Player
        val changes = MutableStateFlow(0)
        val host = PlaybackSessionHost({ error("No legacy viewer") }, changes, {
            object : SessionPlayer {
                override val media3 = player
                override val positionMs = 12_000L
                override val durationMs = 100_000L
                override val playing get() = wantsPlay
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { ready = true; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        val socket = mutableListOf<LivePlaybackState>()
        val live = LivePlaybackTarget(host, backgroundScope, { 100 }, { socket += it }, { _, _, _ -> }, nativeObservationEnabled = { true })
        var http: ReceiverNativeSnapshotOwner? = null
        try {
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource {
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", 0, 60))
            })
            assertTrue(host.launchExecution(PlaybackExecution(ServiceIssuedPlaybackContext(rxContext(), 5), route, binding, changes)))
            runCurrent()
            host.receiverActualPositions.sampled(host.nativeGeneration, 12_000, 100_000)
            val scope = rxScope()
            val facts = ReceiverEnrollmentFacts(scope.endpoint, ReceiverPresence(scope.incarnation, scope.endpoint.deviceSessionId,
                scope.endpoint.clientDeviceId, "fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh),
                scope.controlEpoch, 0, null, "2026-10-14T12:00:00Z")
            http = ReceiverNativeSnapshotOwner(host, scope, facts, backgroundScope, nativeObservationEnabled = { true })
            live.connected()
            val oldHttp = http.captureAllocation()!!
            wantsPlay = false
            live.refreshAuthority()
            val pausedSocket = socket.last()
            val pausedHttp = http.captureAllocation()!!
            assertEquals(oldHttp.position, pausedSocket.position)
            assertEquals(RuntimeState.Playing, oldHttp.state)
            assertEquals(RuntimeState.Paused, pausedSocket.state)
            assertTrue(pausedSocket.nativeObservationRevision!! > oldHttp.nativeObservationRevision!!)
            assertEquals(pausedSocket.nativeObservationRevision, pausedHttp.nativeObservationRevision)
            live.refreshAuthority()
            assertEquals(pausedSocket.nativeObservationRevision, socket.last().nativeObservationRevision)
            // Reverse the transport order: a fresh HTTP Playing state outranks an older WS Pause.
            wantsPlay = true
            val resumedHttp = http.captureAllocation()!!
            live.refreshAuthority()
            assertEquals(pausedHttp.position, resumedHttp.position)
            assertTrue(resumedHttp.nativeObservationRevision!! > pausedSocket.nativeObservationRevision!!)
            assertEquals(resumedHttp.nativeObservationRevision, socket.last().nativeObservationRevision)
            assertEquals(oldHttp.fence.localGeneration, resumedHttp.fence.localGeneration)
        } finally { http?.close(); live.disconnected(); host.close(); Dispatchers.resetMain() }
    }
}
