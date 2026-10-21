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
import com.ferrex.android.core.playback.ordinary.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.nio.file.Files
import java.nio.file.Path

/** Real Media3 queue joins, controlled actual state queries; no physical decoding/output assertion. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ReceiverBusyReplacementBindingTest {
    private class NativeFixture : SessionPlayer {
        val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        var ready = false
        var wantsPlay = true
        var loads = 0
        var releases = 0
        lateinit var events: SessionPlayer.Events
        private val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE)
            .add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME).build()
        override val media3 = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args ->
            when (method.name) {
                "getApplicationLooper" -> queue.applicationLooper
                "getPlaybackLooper" -> queue.playbackLooper
                "createMessage" -> queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
                "getCurrentPosition" -> positionMs
                "getDuration" -> durationMs
                "getVolume" -> 0.6f
                "getPlayWhenReady" -> wantsPlay
                "isPlaying" -> ready && wantsPlay
                "pause" -> { wantsPlay = false; events.changed(); null }
                "getPlayerError" -> null
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            }
        } as ExoPlayer
        override val positionMs = 48000L
        override val durationMs = 100000L
        override val playing get() = ready && wantsPlay
        override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++; ready = true; events.changed() }
        override fun listen(value: SessionPlayer.Events) { events = value }
        override fun release() { releases++ }
    }

    @Test fun busySourceClosesBeforePrivateSuccessorAllocationAndOnlyFreshTargetExecutionCanLoad() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "busy-start-")
        val natives = mutableListOf<NativeFixture>()
        val changes = MutableStateFlow(0)
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes,
            // Both a paused source and a paused Started are valid. Keep periodic virtual-time Heartbeats outside this queue-join check.
            { NativeFixture().also { it.wantsPlay = false; natives += it } }, ownerScope = backgroundScope)
        val projections = mutableListOf<ReceiverNativeSnapshotOwner>()
        try {
            val endpoint = rxEndpoint()
            val sourceBinding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding
            var begins = 0; var observations = 0
            val transport = object : OrdinaryViewingTransport {
                override val scope = endpoint
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> {
                    begins++; return OrdinaryHttpResult.Success(sourceBinding)
                }
                override suspend fun observe(id: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                    observations++; error("Replacement Stop belongs exclusively to its coupled phase")
                }
            }
            val route = PlaybackRouteContract("file", sourceBinding.mediaId.id.value, BrowseMediaType.Movie, 0.0, false, "source")
            val ordinary = OrdinaryPlaybackOwner(host, endpoint, transport, OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined),
                backgroundScope, changes, { true }, { _, _ -> true }, { issued, position ->
                    ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/unused", position ?: 60000, 60))
                }, { 60000 }, {}, {})
            val executionStore = ReceiverExecutionFileStore({ root.resolve("execution") }, Dispatchers.Unconfined)
            val barrier = CompletableDeferred<Unit>()
            var predecessor: ReceiverOrdinarySourceClosure? = null
            val ports = mutableListOf<Media3ReceiverNativePort>()
            val scopes = mutableListOf<ReceiverExecutionScope>()
            val supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}, { scope, facts ->
                scopes += scope
                val projection = ReceiverNativeSnapshotOwner(host, scope, facts, backgroundScope,
                    idleOrdinaryStartAvailable = { true }, actualPredecessor = predecessor).also(projections::add)
                val port = Media3ReceiverNativePort(host, projection, ordinary) { route }.also(ports::add)
                val source = scopes.size == 1
                val guarded = object : ReceiverNativePort by port {
                    override suspend fun joinDispatchBarrier() { if (source) barrier.await(); port.joinDispatchBarrier() }
                }
                ReceiverNativeExecutor(scope, executionStore, guarded, backgroundScope, { true }, { 100 })
            })
            val facts = ReceiverEnrollmentFacts(endpoint, ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, 1, "2026-10-14T12:00:00Z")
            supervisor.publish(endpoint); assertTrue(supervisor.enroll(facts))
            val sourceViewing = (ordinary.begin(route) as OrdinaryStartResult.Issued).playback
            assertTrue(ordinary.launch(sourceViewing)); runCurrent()
            val sourcePort = ports.single()
            val baseline = sourcePort.refreshPosition()!!
            val action = Action.PlaySelected(StartTarget.OrdinaryMedia(sourceBinding.mediaId, StartIntent.Resume),
                com.ferrex.android.core.companion.wire.Placement.Now)
            val sourcePermit = ExecutionPermit(rxId(12), rxId(13), "2026-10-14T12:00:15Z", baseline.expected(), action, null)
            val original = supervisor.currentExecutor()!!
            val captured = original.authorizationSnapshot(scopes.single())!!
            val sourceTask = original.enqueueFreshAuthorization(scopes.single(), captured, connectedJson.encodeToString(sourcePermit),
                connectedJson.encodeToString(AuthorizeCommand("digest", captured.snapshot)), 1000, baseline.expected())
            runCurrent()
            val sourceRecord = withContext(Dispatchers.Default) { withTimeout(5000) { sourceTask.await() } }!!
            assertEquals(ReceiverExecutionStage.Unknown, sourceRecord.stage)
            assertNull(sourceRecord.observedPacketJson)
            assertNotNull("source record=$sourceRecord; snapshot=${sourcePort.snapshot()}; native=${host.engine.value}; watch=${ordinary.recoverFacts(sourceViewing.operationId)}", sourceRecord.sourceClosureJson)
            predecessor = connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(sourceRecord.sourceClosureJson!!)
            assertEquals(48000L, predecessor!!.stopped.positionMs)
            assertNotEquals(predecessor!!.stopped.localEngineGeneration, predecessor!!.source_snapshot.fence.localGeneration)
            assertNotEquals(predecessor!!.stopped.eventSequence, predecessor!!.source_snapshot.position!!.eventSequence)
            assertFalse(natives.single().wantsPlay)
            assertEquals(0, observations)
            val closing = backgroundScope.async { supervisor.closeOrdinarySource(sourcePermit.executionId) }; runCurrent()
            assertFalse(closing.isCompleted)
            assertFalse(supervisor.enroll(facts))
            assertEquals(1, natives.size)
            barrier.complete(Unit)
            val closed = withContext(Dispatchers.Default) { withTimeout(5000) { closing.await() } }!!
            projections.single().close()
            assertTrue(supervisor.enroll(facts)); runCurrent()
            val targetPort = ports.last()
            assertNull(targetPort.allocateOrdinaryReplacement(closed.copy(witnessId = rxId(77)), sourcePermit.executionId) { true })
            assertEquals(1, natives.size)
            val allocated = targetPort.allocateOrdinaryReplacement(closed, sourcePermit.executionId) { true }!!
            assertEquals(2, natives.size)
            assertEquals(1, natives.first().releases)
            assertEquals(0, natives.last().loads)
            assertNull(targetPort.publicationSnapshot())
            assertNull(allocated.context); assertNull(allocated.position)
            assertTrue(allocated.sequence > predecessor!!.source_snapshot.sequence)
            assertTrue(allocated.fence.localGeneration > sourcePermit.expected.fence.localGeneration)
            assertEquals(sourcePermit.expected.fence.incarnation, allocated.fence.incarnation)
            assertEquals(sourcePermit.expected.fence.controlEpoch, allocated.fence.controlEpoch)
            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(
                binding = sourceBinding.copy(viewingId = rxId(40)), initialViewingRevision = 13, resumePositionMs = 60000)
            val targetPermit = ExecutionPermit(rxId(42), sourcePermit.operationId, "2026-10-14T12:00:15Z", allocated.expected(), action, prepared)
            val successor = supervisor.currentExecutor()!!
            val targetCapture = successor.authorizationSnapshot(scopes.last())!!
            val requestId = receiverUuidV7()
            val body = connectedJson.encodeToString(AuthorizeOrdinaryReplacement(1, requestId,
                java.time.Instant.ofEpochMilli(java.util.UUID.fromString(requestId.value).mostSignificantBits ushr 16).toString(),
                sourcePermit.executionId, predecessor!!.source_snapshot,
                RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough),
                buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(predecessor!!.stopped)) }, targetCapture.snapshot))
            assertNotNull(successor.captureOrdinaryReplacementAuthorization(closed, sourcePermit.executionId, targetCapture, body))
            val beforeNative = executionStore.read(scopes.last())
            assertEquals(0L, beforeNative.lastDispatchSequence)
            assertNull(beforeNative.executorInstanceId)
            assertEquals(body, beforeNative.replacementRequests.single().body)
            assertNull(successor.enqueueFreshAuthorization(scopes.last(), targetCapture, connectedJson.encodeToString(targetPermit),
                connectedJson.encodeToString(AuthorizeCommand("digest", targetCapture.snapshot)), 1000, baseline.expected()).await())
            assertNull(successor.enqueueFreshReplacementAuthorization(scopes.last(), targetCapture, connectedJson.encodeToString(targetPermit),
                body, 1000, allocated.expected()).await())
            assertEquals(0, natives.last().loads)
            val loaded = successor.enqueueFreshReplacementAuthorization(scopes.last(), targetCapture, connectedJson.encodeToString(targetPermit),
                body, 1000, baseline.expected())
            runCurrent()
            val targetRecord = withContext(Dispatchers.Default) { withTimeout(5000) { loaded.await() } }!!
            assertEquals(ReceiverExecutionStage.Observed, targetRecord.stage)
            assertEquals(body, targetRecord.authorizationJson)
            assertEquals(ReceiverAuthorizationKind.OrdinaryReplacement, targetRecord.authorizationKind)
            assertEquals(baseline.expected(), targetRecord.originalExpected)
            assertEquals(1, begins); assertEquals(0, observations)
            assertEquals(1, natives.last().loads)
            assertEquals(allocated.fence.localGeneration, host.nativeGeneration)
            assertNull(targetPort.publicationSnapshot())
            val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(targetRecord.observedPacketJson!!)
            assertEquals(48000L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
            val receipt = CommandReceipt(1, sourcePermit.operationId, 3, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                baseline.expected(), action, Execution.Observed, targetPermit.executionId, packet.effect, null)
            assertFalse(targetPort.confirmStarted(sourceRecord, receipt))
            assertFalse(targetPort.confirmStarted(targetRecord, receipt.copy(expected = targetPermit.expected)))
            assertTrue(targetPort.confirmStarted(targetRecord, receipt))
            assertEquals(packet.snapshot.context, targetPort.publicationSnapshot()!!.context)
            assertEquals(sourceRecord, executionStore.read(closed.scope).records.single())
            assertEquals(sourcePermit.expected.fence, closed.witnessFor(sourcePermit.executionId).expected)
            successor.fence(); successor.drain()
        } finally {
            projections.forEach { it.close() }; host.close(); natives.forEach { it.queue.release() }
            root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
