@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class ChannelPlaybackExecutionAdapterTest {
    private val dispatcher = StandardTestDispatcher()
    private val changes = MutableStateFlow(0)
    private var current = true
    private var ordinaryBindings = 0
    private var position = 12000L
    private var preparations = 0
    private val offsets = mutableListOf<Long?>()
    private val commands = mutableListOf<Pair<ChannelPlaybackContext, ChannelRuntimeCommand>>()
    private val route = PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source")
    private val personal = ChannelPlaybackContext.Personal(channelBinding(), 3, 2, personalTicket())
    private val finite = ChannelPlaybackContext.Finite(channelBinding(), 3, 2, finiteTicket())
    private lateinit var events: SessionPlayer.Events
    private lateinit var host: PlaybackSessionHost
    @Before fun setup() {
        Dispatchers.setMain(dispatcher)
        host = PlaybackSessionHost({ ordinaryBindings++; null }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { preparations++ }
                override fun listen(events: SessionPlayer.Events) { this@ChannelPlaybackExecutionAdapterTest.events = events }
                override fun release() {}
            }
        })
    }
    @After fun cleanup() { host.close(); Dispatchers.resetMain() }
    private fun runtimeTest(block: suspend TestScope.() -> Unit) = runTest(dispatcher) { try { block() } finally { host.close() } }
    private fun adapter(scope: CoroutineScope, wrongRoute: Boolean = false) = ChannelPlaybackExecutionAdapter(host, object : ChannelPlaybackRuntimePort {
        override val changes = this@ChannelPlaybackExecutionAdapterTest.changes
        override fun isCurrent(context: ChannelPlaybackContext) = current
        override fun resolveRoute(context: ChannelPlaybackContext) = if (wrongRoute) route.copy(logicalMediaId = CH_SOURCE) else route
        override suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?): ApiResult<PreparedPlayback> {
            offsets += positionMs
            return ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", positionMs ?: 700, 60))
        }
        override suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
            commands += context to command
            return ApiResult.Success(Unit)
        }
    }, scope)

    @Test fun personalCheckpointAndEofRetainIndependentViewingAndNeverBecomeFiniteOrOrdinary() = runtimeTest {
        val adapter = adapter(this)
        assertTrue(adapter.launch(personal)); runCurrent()
        val id = host.launchId
        assertEquals(personal, (host.context as ChannelExecutionContext).channel)
        advanceTimeBy(10000); runCurrent()
        val checkpoint = (commands.single().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.Checkpoint
        assertEquals(personal.ticket, checkpoint.observation.ticket)
        assertEquals(ProgressPolicy.Independent, checkpoint.observation.ticket.viewing_binding.progress_policy)
        assertEquals(id, checkpoint.observation.local_engine_generation)
        assertEquals(12000, checkpoint.observation.position_ms)
        position = 100000L
        events.ended(); events.ended(); runCurrent()
        host.finish(); runCurrent()
        assertEquals(3, commands.size)
        assertTrue((commands.last().second as ChannelRuntimeCommand.Personal).command is PersonalCommand.Exit)
        val completed = (commands[1].second as ChannelRuntimeCommand.Personal).command as PersonalCommand.CompleteItem
        assertEquals(PersonalCompletionReason.Eof, completed.reason)
        assertEquals(personal.ticket, completed.ticket)
        assertTrue(completed.observation.event_sequence > checkpoint.observation.event_sequence)
        assertEquals(100000, completed.observation.position_ms)
        assertEquals(0, ordinaryBindings)
        assertEquals(1, preparations)
    }

    @Test fun finiteEofUsesAdvanceAndExitReportsOutgoingActualPositionWithTheOriginalTicket() = runtimeTest {
        val adapter = adapter(this)
        assertTrue(adapter.launch(finite)); runCurrent()
        events.ended(); runCurrent()
        val advance = (commands.single().second as ChannelRuntimeCommand.Finite).command as FiniteCommand.Advance
        assertEquals(FiniteAdvanceReason.Eof, advance.reason)
        assertEquals(finite.ticket, advance.ticket)
        assertEquals(finite, commands.single().first)
        host.finish(); runCurrent()
        assertEquals(2, commands.size)
        assertTrue((commands.last().second as ChannelRuntimeCommand.Finite).command is FiniteCommand.Exit)
        assertTrue(adapter.launch(finite)); runCurrent()
        position = 33000
        host.finish(); runCurrent()
        val exit = (commands.last().second as ChannelRuntimeCommand.Finite).command as FiniteCommand.Exit
        assertEquals(33000, exit.observation!!.position_ms)
        assertEquals(finite.ticket, exit.observation!!.ticket)
        assertEquals(0, ordinaryBindings)
    }

    @Test fun personalNextCapturesOutgoingObservationAndFailedSkipReleasesSteering() = runtimeTest {
        host.close()
        var playing = true
        val native = java.lang.reflect.Proxy.newProxyInstance(androidx.media3.common.Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java)) { _, method, args ->
            when (method.name) {
                "getCurrentPosition" -> position
                "getDuration" -> 100000L
                "getVolume" -> 1f
                "isCommandAvailable" -> true
                "pause" -> { playing = false; events.paused(); null }
                "setPlayWhenReady" -> { playing = args!![0] as Boolean; if (!playing) events.paused(); null }
                else -> null
            }
        } as androidx.media3.common.Player
        host = PlaybackSessionHost({ ordinaryBindings++; null }, changes, {
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing get() = playing
                override fun prepare(playback: PreparedPlayback) {}
                override fun listen(events: SessionPlayer.Events) { this@ChannelPlaybackExecutionAdapterTest.events = events }
                override fun release() {}
            }
        })
        val adapter = ChannelPlaybackExecutionAdapter(host, object : ChannelPlaybackRuntimePort {
            override val changes = this@ChannelPlaybackExecutionAdapterTest.changes
            override fun isCurrent(context: ChannelPlaybackContext) = true
            override fun resolveRoute(context: ChannelPlaybackContext) = route
            override suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?) =
                ApiResult.Success(PreparedPlayback(route, "https://example.test/stream", 700, 60))
            override suspend fun submit(context: ChannelPlaybackContext, command: ChannelRuntimeCommand): ApiResult<Unit> {
                commands += context to command
                return ApiResult.NetworkError("Uncertain; owner retains original operation")
            }
        }, this)
        assertTrue(adapter.launch(personal)); runCurrent()
        position = 34567
        assertTrue(adapter.skipCurrent() is ApiResult.NetworkError)
        assertFalse(playing)
        assertEquals(1, commands.size)
        val skip = (commands.single().second as ChannelRuntimeCommand.Personal).command as PersonalCommand.SkipTurn
        assertEquals(34567, skip.observation!!.position_ms)
        assertEquals(personal.ticket, skip.ticket)
        assertTrue(adapter.skipCurrent() is ApiResult.NetworkError)
        assertEquals(2, commands.size)
        events.ended(); advanceTimeBy(10000); runCurrent()
        assertEquals(3, commands.size)
        assertTrue((commands.last().second as ChannelRuntimeCommand.Personal).command is PersonalCommand.CompleteItem)
        assertTrue(host.notificationControlsCurrent)
        assertEquals(0, ordinaryBindings)
    }

    @Test fun explicitRetryRetainsTypedTicketAndActualPositionAndStaleRouteNeverLaunches() = runtimeTest {
        assertFalse(adapter(this, wrongRoute = true).launch(personal))
        val adapter = adapter(this)
        assertTrue(adapter.launch(personal)); runCurrent()
        position = 42000
        events.error(PlaybackFailureMapper.network())
        runCurrent()
        assertTrue(host.state.value is PlaybackPlayerState.Error)
        assertEquals(1, preparations) // No automatic replay of an authoritative preparation.
        host.retry(host.launchId); runCurrent()
        assertEquals(listOf(null, 42000L), offsets)
        assertEquals(personal, (host.context as ChannelExecutionContext).channel)
        current = false
        events.ended(); runCurrent()
        assertTrue(commands.isEmpty())
        assertEquals(0, ordinaryBindings)
    }
}
