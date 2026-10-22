@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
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
class ReceiverIdleStartedBindingTest {
    @Test fun oneExecutorLoadsAllocatedPlayerAndPublishesOnlyItsCorrelatedStartedFact() = exercise(false)
    @Test fun nativeIdleAllocationAndStartedUseIndependentCanonicalCursors() = exercise(true)
    private fun exercise(modern: Boolean) = runTest {
        val main = StandardTestDispatcher(testScheduler); Dispatchers.setMain(main)
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "idle-start-")
        val actualQueue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        val changes = MutableStateFlow(0)
        var creations = 0; var loads = 0; var ready = false
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME).build()
        val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
            "getApplicationLooper" -> actualQueue.applicationLooper
            "getPlaybackLooper" -> actualQueue.playbackLooper
            "createMessage" -> actualQueue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
            "getCurrentPosition" -> 48000L // Controlled actual query distinct from resume hint60000.
            "getDuration" -> 100000L
            "getVolume" -> 0.6f
            "getPlayWhenReady", "isPlaying" -> false
            "getPlayerError" -> null
            "hashCode" -> System.identityHashCode(self)
            "equals" -> self === args?.get(0)
            else -> null
        } } as ExoPlayer
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes, {
            creations++
            object : SessionPlayer {
                override val media3 = native
                override val positionMs = 48000L
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++; ready = true; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        try {
            val endpoint = rxEndpoint(); val scope = rxScope()
            val transport = object : OrdinaryViewingTransport {
                override val scope = endpoint
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> = error("Prepared load must never Begin")
                override suspend fun observe(id: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> = error("No periodic observation in this bounded check")
            }
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val ordinary = OrdinaryPlaybackOwner(host, endpoint, transport, OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined),
                backgroundScope, changes, { true }, { _, _ -> true }, { issued, position ->
                    ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/unused", position ?: 60000, 60))
                }, { 60000 }, {}, {})
            val facts = ReceiverEnrollmentFacts(endpoint, ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            val snapshots = ReceiverNativeSnapshotOwner(host, scope, facts, backgroundScope, idleOrdinaryStartAvailable = { true }, nativeObservationEnabled = { modern })
            val port = Media3ReceiverNativePort(host, snapshots, ordinary) { route }
            val published = mutableListOf<LivePlaybackState>()
            val outcomes = mutableMapOf<WireUuid, LiveOutcome>()
            val live = LivePlaybackTarget(host, backgroundScope, { 100 }, { published += it },
                { id, outcome, _ -> outcomes[id] = outcome }, publicationWithheld = snapshots::publicationWithheld)
            live.connected()
            runCurrent()
            val idle = snapshots.snapshot()!!
            val action = Action.PlaySelected(StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, rxId(10)), StartIntent.Resume),
                com.ferrex.android.core.companion.wire.Placement.Now)
            fun canonical(snapshot: ReceiverSnapshot) = snapshot.expected().let { if (modern) it.copy(snapshotSequence = it.snapshotSequence + 10_000) else it }
            val pending = CommandReceipt(1, rxId(13), 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                canonical(idle), action, Execution.Pending, null, null, null)
            val allocated = port.allocateIdleAuthorization(CommandDelivery(1, pending, "digest")) { true }!!
            assertTrue(allocated.fence.localGeneration > idle.fence.localGeneration)
            assertTrue(allocated.sequence > idle.sequence)
            assertEquals(1, creations); assertEquals(0, loads)
            val publishedBeforeAllocation = published.size
            repeat(3) { live.refreshAuthority() }
            assertNull(snapshots.publicSnapshot())
            assertEquals(publishedBeforeAllocation, published.size)
            assertTrue(published.all { it.generation == idle.fence.localGeneration })
            val premature = LiveServerMessage.Execute(rxId(97), rxId(98), scope.incarnation, "2026-10-14T12:00:15Z", LiveControl.Play)
            live.execute(premature, 1000); runCurrent()
            assertEquals(LiveOutcome.Rejected, outcomes[premature.id]); assertEquals(0, loads)
            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(
                binding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding,
                initialViewingRevision = 13, resumePositionMs = 60000)
            val permit = ExecutionPermit(rxId(12), rxId(13), "2026-10-14T12:00:15Z", allocated.expected(), action, prepared)
            val store = ReceiverExecutionFileStore({ root.resolve("execution") }, Dispatchers.Unconfined)
            val executor = ReceiverNativeExecutor(scope, store, port, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val captured = executor.authorizationSnapshot(scope)!!
            val result = executor.enqueueFreshAuthorization(scope, captured, connectedJson.encodeToString(permit),
                connectedJson.encodeToString(AuthorizeCommand("digest", captured.snapshot)), 1000, pending.expected)
            runCurrent()
            val record = withTimeout(5000) { result.await() }!!
            assertEquals(ReceiverExecutionStage.Observed, record.stage)
            assertEquals(1, loads); assertEquals(1, creations)
            assertEquals(allocated.fence.localGeneration, host.nativeGeneration)
            assertNull(port.snapshot()) // Passive status cannot bind a new context inside the authorized generation.
            live.refreshAuthority()
            assertEquals(publishedBeforeAllocation, published.size) // Unknown/lost Started acknowledgement stays private.
            val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson!!)
            assertEquals(48000L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
            val receipt = pending.copy(sequence = 2, execution = Execution.Observed, executionId = permit.executionId,
                observed = packet.effect)
            assertFalse(port.confirmStarted(record, receipt.copy(executionId = rxId(96))))
            live.refreshAuthority(); assertEquals(publishedBeforeAllocation, published.size)
            assertTrue(port.confirmStarted(record, receipt))
            assertEquals(packet.snapshot.context, port.snapshot()!!.context)
            live.refreshAuthority()
            assertEquals(allocated.fence.localGeneration, published.last().generation)
            assertEquals(packet.snapshot.context, published.last().context)
            live.disconnected()
            executor.fence(); executor.drain()
            snapshots.close()
        } finally { host.close(); actualQueue.release(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
