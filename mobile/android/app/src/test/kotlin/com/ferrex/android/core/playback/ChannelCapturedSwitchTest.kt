@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import java.lang.reflect.Proxy

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35], application = android.app.Application::class)
class ChannelCapturedSwitchTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { Dispatchers.resetMain() }
    @Test fun switchCapturesOutgoingPlayerBeforeQuiescenceAndWaitsForActualReporterAcknowledgement() = runTest(dispatcher) {
        val owner = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val changes = MutableStateFlow(0)
        val transport = FakeChannelTransport()
        val checkpoint = CompletableDeferred<Unit>()
        val destination = CH_OPERATION
        var position = 700L; var playing = true; var preparations = 0
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().addAll(Player.COMMAND_PLAY_PAUSE, Player.COMMAND_GET_VOLUME,
            Player.COMMAND_SET_VOLUME, Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
        val native = Proxy.newProxyInstance(Player::class.java.classLoader,
            arrayOf(Player::class.java)) { _, method, args -> when (method.name) {
                "getApplicationLooper" -> android.os.Looper.getMainLooper()
                "getAvailableCommands" -> commands
                "getCurrentMediaItemIndex" -> 0
                "getCurrentPosition" -> position
                "getVolume" -> 1f
                "getPlayWhenReady", "isPlaying" -> playing
                "getPlaybackState" -> androidx.media3.common.Player.STATE_READY
                "setPlayWhenReady" -> { playing = args!![0] as Boolean; if (!playing) events.paused(); null }
                "getDuration" -> 1000L
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "pause" -> { playing = false; events.paused(); null }
                else -> null
            } } as Player
        val host = PlaybackSessionHost({ error("No ordinary fallback") }, changes, {
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 1000L
                override val playing get() = playing
                override fun prepare(playback: PreparedPlayback) { preparations++ }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        })
        val channelTransport = object : ChannelTransport by transport {
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelDocument.Personal(personalDefinition().copy(id = channelId, revision = if (channelId == destination) 6 else 1)))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelSessionDocument> {
                val ticket = personalTicket().copy(ticket = finiteTicket().copy(channel_id = channelId))
                return ChannelResult.Success(ChannelSessionDocument.Personal(personalSession(ticket = ticket).copy(channel_id = channelId)))
            }
        }
        val binding = ChannelRuntimeControllerBinding(host, channelTransport, MemoryChannelStore(), owner, { true }, changes, { PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") },
            { _, route, offset -> ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", offset ?: 700, 60)) },
            { _, _, _ -> }, {}, { 100 })
        transport.answer = { mutation ->
            val request = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
            when (request.command) {
                is PersonalCommand.Resume -> transport.acknowledge(mutation, directive = true)
                is PersonalCommand.Checkpoint -> { checkpoint.await(); transport.acknowledge(mutation) }
                is PersonalCommand.Switch -> ChannelResult.Failure(ChannelFailure("channel_request_uncertain", null, ChannelDelivery.Uncertain, mutation.operationId))
                else -> error("Unexpected extra writer")
            }
        }
        try {
            binding.controller.bind(channelBinding()); binding.controller.open(CH_CHANNEL)
            assertTrue(binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            val outgoing = binding.readState().ownedContext as ChannelPlaybackContext.Personal
            assertTrue(binding.readState().capturedSwitchAvailable)
            assertTrue(binding.switchChannel(outgoing, ChannelSwitchTarget.Finite(destination)) is ApiResult.HttpError)
            advanceTimeBy(10000); runCurrent()
            assertEquals(2, transport.mutations.size)
            binding.controller.open(destination); runCurrent()
            position = 850
            val switching = backgroundScope.async { binding.switchChannel(outgoing, ChannelSwitchTarget.Personal(destination)) }
            runCurrent()
            assertFalse(playing)
            assertFalse(switching.isCompleted)
            position = 99 // A later engine/query cannot rewrite the outgoing captured sample.
            checkpoint.complete(Unit); runCurrent()
            assertTrue(switching.await() is ApiResult.HttpError)
            val requests = transport.mutations.map { channelJson.decodeFromString<PersonalCommandRequest>(it.body) }
            assertEquals(3, requests.size)
            val request = requests.last()
            val command = request.command as PersonalCommand.Switch
            val observation = command.observation!!
            assertEquals(destination, command.channel_id)
            assertEquals(850, observation.position_ms)
            assertEquals(outgoing.ticket, observation.ticket)
            assertEquals(5, request.expected_mode_revision)
            assertEquals(4L, request.expected_session_revision)
            assertEquals(6L, request.expected_definition_revision)
            assertEquals(host.launchId, observation.local_engine_generation)
            assertTrue(observation.event_sequence > (requests[1].command as PersonalCommand.Checkpoint).observation.event_sequence)
            assertEquals(1, preparations)
            assertTrue(binding.readState().capturedSwitchAvailable)
            val original = transport.mutations.last()
            assertTrue(binding.switchChannel(outgoing, ChannelSwitchTarget.Personal(destination)) !is ApiResult.Success)
            assertEquals(4, transport.mutations.size)
            assertEquals(original.operationId, transport.mutations.last().operationId)
            assertEquals(original.body, transport.mutations.last().body)
            assertNotNull(binding.controller.admittedState().pending)
        } finally { checkpoint.complete(Unit); host.close(); owner.cancel() }
    }
}
