@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.nio.file.Files
import java.nio.file.Path

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ReceiverChannelStartedTest {
    @Test fun finiteFreshDispatchKeepsOriginalDeliveryAllocatedFenceAndActualStarted() = exercise(false)
    @Test fun personalFreshDispatchKeepsFullIndependentTicketAndActualStarted() = exercise(true)

    @Test fun coldPersonalReceiverPreparesCanonicalMetadataInsideOriginalDispatch() = exercise(true, cold = true)
    @Test fun retiredColdReceiverPreparationCannotLoadTheAllocatedPlayer() = exercise(false, cold = true, retireDuringPreparation = true)

    private fun exercise(personal: Boolean, cold: Boolean = false, retireDuringPreparation: Boolean = false) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "channel-start-")
        val realQueue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        val changes = MutableStateFlow(0)
        var loads = 0; var creations = 0; var ready = false
        var metadataReady = !cold; var metadataReads = 0; var authorityCurrent = true
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
        val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
            "getApplicationLooper" -> realQueue.applicationLooper
            "getPlaybackLooper" -> realQueue.playbackLooper
            "createMessage" -> realQueue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
            "getCurrentPosition" -> 730L
            "getDuration" -> 1000L
            "getVolume" -> 1f
            "getPlayWhenReady", "isPlaying" -> false
            "getPlayerError" -> null
            "hashCode" -> System.identityHashCode(self)
            "equals" -> self === args?.get(0)
            else -> null
        } } as ExoPlayer
        val host = PlaybackSessionHost({ error("No ordinary fallback") }, changes, {
            creations++
            object : SessionPlayer {
                override val media3 = native
                override val positionMs = 730L
                override val durationMs = 1000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) {
                    assertEquals(711L, playback.startPositionMs); loads++; ready = true; events.changed()
                }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        try {
            val binding = channelBinding(); val delegate = FakeChannelTransport()
            var facts = ChannelModeResponse(ChannelMode(3, null, null, 3), emptyList())
            val transport = object : ChannelTransport by delegate {
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(facts)
            }
            val ticket = finiteTicket()
            val route = PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.1, false, "source")
            val channel = ChannelRuntimeControllerBinding(host, transport, MemoryChannelStore(), backgroundScope, { true }, changes,
                { 60000 }, { route.takeIf { metadataReady } }, { _, resolved, position ->
                    assertEquals(711L, position)
                    ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(resolved, "https://example.test/unused", position ?: 0, 60))
                }, { _, _, _ -> }, {}, {}, { 100 })
            channel.controller.bind(binding); runCurrent()
            val session = if (personal) ChannelSessionDocument.Personal(personalSession(binding, revision = 7)) else
                ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 7,
                    ChannelLineup(CH_TURN, 1, "hash", listOf(FiniteEntry(CH_OCCURRENCE, ticket.media_id, "Fixture", 1000, 700, ticket.media_id))),
                    0, true, 700, 1000, FiniteSessionStatus.Playing, ticket))
            facts = ChannelModeResponse(ChannelMode(9, CH_CHANNEL, CH_DEVICE, 3), listOf(session))
            val endpoint = ReceiverEndpointIdentity(binding.origin, WireUuid(binding.route.identity.serverId), WireUuid(binding.route.identity.accountId),
                rxId(3), WireUuid(binding.deviceId), rxId(6), rxId(7))
            val scope = ReceiverExecutionScope(endpoint, rxId(8), 4)
            val kind = if (personal) ContextKind.PersonalChannel else ContextKind.FiniteChannel
            val enrollment = ReceiverEnrollmentFacts(endpoint, ReceiverPresence(scope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId,
                "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            val snapshots = ReceiverNativeSnapshotOwner(host, scope, enrollment, backgroundScope, idleChannelStartAvailable = { it == kind })
            val port = Media3ReceiverNativePort(host, snapshots, channels = channel, prepareOrdinaryTarget = { media ->
                assertEquals(CH_MEDIA, media.id.value)
                metadataReads++
                metadataReady = true
                if (retireDuringPreparation) authorityCurrent = false
                true
            }); runCurrent()
            val idle = port.snapshot()!!
            assertEquals(listOf(kind), idle.capabilities.contexts)
            val target = if (personal) StartTarget.PersonalChannel(WireUuid(CH_CHANNEL)) else StartTarget.FiniteChannel(WireUuid(CH_CHANNEL))
            val action = Action.PlaySelected(target, com.ferrex.android.core.companion.wire.Placement.Now)
            val pending = CommandReceipt(1, rxId(13), 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", idle.expected(), action, Execution.Pending, null, null, null)
            val allocated = port.allocateIdleAuthorization(CommandDelivery(1, pending, "digest")) { true }!!
            assertEquals(1, creations); assertEquals(0, loads); assertNull(port.publicationSnapshot())
            val prepared = if (personal) com.ferrex.android.core.companion.wire.PreparedPlayback.PersonalChannel(9, 7,
                connectedJson.decodeFromString<PersonalChannelPlaybackTicket>(connectedJson.encodeToString(personalTicket())), 17, 711) else
                com.ferrex.android.core.companion.wire.PreparedPlayback.FiniteChannel(9, 7,
                    connectedJson.decodeFromString<ChannelPlaybackTicket>(connectedJson.encodeToString(ticket)), 17, 711)
            val permit = ExecutionPermit(rxId(12), rxId(13), "2026-10-14T12:00:15Z", allocated.expected(), action, prepared)
            val store = ReceiverExecutionFileStore({ root.resolve("execution") }, Dispatchers.Unconfined)
            val executor = ReceiverNativeExecutor(scope, store, port, backgroundScope, { authorityCurrent }, { 100 })
            assertTrue(executor.initialize())
            val captured = executor.authorizationSnapshot(scope)!!
            val authorization = connectedJson.encodeToString(AuthorizeCommand("digest", captured.snapshot))
            val wrong = permit.copy(action = action.copy(target = StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, rxId(10)), StartIntent.Resume)))
            assertNull(executor.enqueueFreshAuthorization(scope, captured, connectedJson.encodeToString(wrong), authorization, 1000, pending.expected).await())
            val result = executor.enqueueFreshAuthorization(scope, captured, connectedJson.encodeToString(permit), authorization, 1000, pending.expected)
            runCurrent()
            val record = withContext(Dispatchers.Default) { withTimeout(5000) { result.await() } }!!
            assertEquals(1, metadataReads)
            if (retireDuringPreparation) {
                assertEquals(ReceiverExecutionStage.Unknown, record.stage)
                assertEquals(0, loads)
                assertNull(record.observedPacketJson)
                assertNull(host.context)
                executor.fence(); assertEquals(1L, executor.drain().dispatchBarrier)
                snapshots.close()
                return@runTest
            }
            assertEquals(ReceiverExecutionStage.Observed, record.stage)
            assertEquals(pending.expected, record.originalExpected)
            assertEquals(allocated.expected(), connectedJson.decodeFromString<ExecutionPermit>(record.permitJson).expected)
            assertEquals(allocated.fence.localGeneration, host.nativeGeneration)
            assertEquals(1, loads); assertEquals(1, creations); assertTrue(delegate.mutations.isEmpty())
            val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson!!)
            assertEquals(prepared.issuedContext(), packet.snapshot.context)
            assertEquals(730L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
            assertNull(packet.progress); assertNull(port.snapshot()); assertNull(port.publicationSnapshot())
            val issued = (host.context as ChannelExecutionContext).servicesPrepared!!
            assertEquals(17L, issued.initialViewingRevision)
            val receipt = pending.copy(sequence = 2, execution = Execution.Observed, executionId = permit.executionId, observed = packet.effect)
            val settled = executor.mergeFactualReceipt(record.executionId, receipt)!!
            assertTrue(port.confirmStarted(settled, receipt))
            assertEquals(packet.snapshot, port.publicationSnapshot())
            assertNull(executor.enqueueFreshAuthorization(scope, captured, record.permitJson, authorization, 1000, pending.expected).await())
            executor.fence(); assertEquals(1L, executor.drain().dispatchBarrier)
            snapshots.close()
        } finally { host.close(); realQueue.release(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
