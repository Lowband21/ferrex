@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test

class ChannelPreparedRuntimeTest {
    @Test fun firstPreparedRetainsIndependentSeedHintAndAllocatedGenerationThenUsesOnlyTheExistingController() = exercise(false)
    @Test fun originalCapabilityLossDuringStreamIoCannotLoadTheAllocatedChannelPlayer() = exercise(true)

    private fun exercise(retireDuringStream: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val changes = MutableStateFlow(0)
        var creations = 0; var loads = 0; var current = true; var streamOffset: Long? = null
        val stream = CompletableDeferred<Unit>()
        val host = PlaybackSessionHost({ error("No ordinary fallback") }, changes, {
            creations++
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs = 730L
                override val durationMs = 1000L
                override val playing = false
                override fun prepare(playback: PreparedPlayback) { loads++; assertEquals(711L, playback.startPositionMs) }
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        try {
            val owner = channelBinding(); val delegate = FakeChannelTransport(); val ticket = finiteTicket()
            val entry = FiniteEntry(ticket.occurrence_id, ticket.media_id, "Fixture", 1000, 700, ticket.media_id)
            val channel = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 7, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0,
                true, 700, 1000, FiniteSessionStatus.Playing, ticket)
            var facts = ChannelModeResponse(ChannelMode(3, null, null, 3), emptyList())
            val transport = object : ChannelTransport by delegate {
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(facts)
            }
            val route = PlaybackRouteContract("file", ticket.media_id.id, BrowseMediaType.Episode, 0.1, false, "source")
            val binding = ChannelRuntimeControllerBinding(host, transport, MemoryChannelStore(), backgroundScope, { true }, changes,
                { 60000 }, { route }, { _, resolved, position ->
                    streamOffset = position; stream.await()
                    ApiResult.Success(PreparedPlayback(resolved, "https://example.test/unused", position ?: 0, 60))
                }, { _, _, _ -> }, {}, {}, { 100 })
            binding.controller.bind(owner); runCurrent()
            facts = ChannelModeResponse(ChannelMode(9, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Finite(channel)))
            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.FiniteChannel(9, 7,
                connectedJson.decodeFromString<ChannelPlaybackTicket>(connectedJson.encodeToString(ticket)), 17, 711)
            val endpoint = ReceiverEndpointIdentity(owner.origin, WireUuid(owner.route.identity.serverId), WireUuid(owner.route.identity.accountId),
                WireUuid(CH_DEVICE), WireUuid(owner.deviceId), WireUuid(CH_SESSION), WireUuid(CH_TURN))
            val issued = (binding.admitReceiverPrepared(prepared, endpoint) { current } as ChannelResult.Success).value
            assertEquals(17L, issued.initialViewingRevision); assertEquals(711L, issued.resumePositionMs)
            assertTrue(delegate.mutations.isEmpty())
            assertEquals(0, creations); assertEquals(0, loads)
            val allocated = host.allocateIdleReceiverRuntime(host.nativeGeneration) { current }!!
            assertEquals(1, creations); assertEquals(0, loads)
            assertTrue(binding.launchReceiverPrepared(issued, allocated) { current }); runCurrent()
            assertEquals(711L, streamOffset)
            val execution = host.context as ChannelExecutionContext
            assertSame(issued, execution.servicesPrepared)
            assertSame(issued.context, execution.channel)
            if (retireDuringStream) current = false
            stream.complete(Unit); runCurrent()
            if (retireDuringStream) {
                assertEquals(0, loads); assertNull(host.context)
                assertTrue(host.nativeGeneration > allocated)
                assertTrue(delegate.mutations.isEmpty())
            } else {
                assertEquals(1, loads); assertEquals(1, creations); assertEquals(allocated, host.nativeGeneration)
                delegate.answer = { ChannelResult.Failure(ChannelFailure("rejected", 409, ChannelDelivery.Rejected, it.operationId)) }
                assertTrue(binding.controller.finite(owner, CH_CHANNEL,
                    FiniteCommand.Checkpoint(FiniteObservation(ticket, host.launchId, 1, 730, 1000)), issued.context as ChannelPlaybackContext.Finite)); runCurrent()
                val request = channelJson.decodeFromString<FiniteCommandRequest>(delegate.mutations.single().body)
                assertEquals(9L, request.expected_mode_revision); assertEquals(7L, request.expected_session_revision)
                assertTrue(request.command is FiniteCommand.Checkpoint)
                assertSame(issued, (host.context as ChannelExecutionContext).servicesPrepared)
            }
        } finally { stream.complete(Unit); host.finish(authorized = false); host.close(); Dispatchers.resetMain() }
    }
}
