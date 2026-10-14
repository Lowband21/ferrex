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
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.nio.channels.FileChannel
import java.nio.file.*
import java.time.Instant

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ReceiverQueueBoundaryCaptureTest {
    @Test fun endedZeroDispatchSourceForcesNormalDecisionAndCannotBecomeColdAuthority() = exercise(false)
    @Test fun firstAwaitRuntimeAloneAllocatesAndForcesTheExactPrivatePreparation() = exercise(true)
    private fun exercise(allocate: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "eof-capture-")
        val queues = mutableListOf<ExoPlayer>()
        val changes = MutableStateFlow(0)
        var nativeState = Player.STATE_IDLE; var loads = 0
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
        val host = PlaybackSessionHost({ error("No legacy fallback") }, changes, {
            val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build().also(queues::add)
            nativeState = Player.STATE_IDLE
            val player = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
                "getApplicationLooper" -> queue.applicationLooper
                "getPlaybackLooper" -> queue.playbackLooper
                "createMessage" -> queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> nativeState
                "getCurrentPosition" -> 48000L
                "getDuration" -> 100000L
                "getVolume" -> 1f
                "getPlayWhenReady", "isPlaying" -> false
                "getPlayerError" -> null
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            } } as ExoPlayer
            object : SessionPlayer {
                override val media3 = player
                override val positionMs = 48000L
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++; nativeState = Player.STATE_READY; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        val projections = mutableListOf<ReceiverNativeSnapshotOwner>()
        var failForce = false; var forceCalls = 0
        val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined) { directory ->
            forceCalls++; if (failForce) error("Controlled post-rename directory force failure")
            FileChannel.open(directory, StandardOpenOption.READ).use { it.force(true) }
        }
        try {
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val context = ServiceIssuedPlaybackContext(rxContext(), 5)
            val binding = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
            }, { true }, {}, {}, { _, _ -> error("EOF must never create Stop") }, preparationSource = PlaybackPreparationSource {
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", 0, 60))
            }, ended = { _, _ -> })
            assertTrue(host.launchExecution(PlaybackExecution(context, route, binding, changes))); runCurrent()
            val facts = ReceiverEnrollmentFacts(rxEndpoint(), ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            var source: ReceiverEndedSourceClosure? = null
            lateinit var latestPort: Media3ReceiverNativePort
            val supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, enrollment ->
                val snapshots = ReceiverNativeSnapshotOwner(host, scope, enrollment, backgroundScope, idleOrdinaryStartAvailable = { true },
                    actualEndedPredecessor = source?.snapshot, eofBoundaryAvailable = { true }).also(projections::add)
                latestPort = Media3ReceiverNativePort(host, snapshots)
                ReceiverNativeExecutor(scope, store, latestPort, backgroundScope, { true }, { 100 })
            }
            supervisor.publish(rxEndpoint()); assertTrue(supervisor.enroll(facts)); runCurrent()
            val original = supervisor.currentExecutor()!!
            val expected = original.authorizationSnapshot(rxScope())!!.snapshot.expected()
            assertNull(supervisor.closeEndedSource(expected))
            nativeState = Player.STATE_ENDED; events.changed(); events.ended(); runCurrent()
            val closing = backgroundScope.async { supervisor.closeEndedSource(expected) }; runCurrent()
            source = withContext(Dispatchers.Default) { withTimeout(5000) { closing.await() } }!!
            val closed = source!!
            assertEquals(0L, closed.closed.dispatchBarrier); assertEquals(0L, closed.closed.drainedThrough)
            assertTrue(closed.closed.records.isEmpty()); assertNull(original.authorizationSnapshot(rxScope()))
            val eof = OrdinaryViewingObservationRequest(rxId(20), (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding,
                81, 403, 48000, 100000, OrdinaryTerminal.Eof, 5)
            val originalEof = buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(eof)) }
            val identity = receiverUuidV7(Instant.parse("2026-10-14T12:00:00Z").toEpochMilli())
            val request = SubmitQueueBoundary(1, identity, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", 7,
                expected, closed.snapshot, originalEof, RetiredExecutorQuiescence(closed.closed.witnessId, closed.closed.executorInstanceId, 0, 0))
            val body = connectedJson.encodeToString(request)
            failForce = true
            assertNull(original.captureQueueBoundary(closed, body))
            val afterRename = store.read(rxScope())
            assertEquals(body, afterRename.queueBoundaries.single().originalJson)
            assertEquals(0L, afterRename.lastDispatchSequence); assertNull(afterRename.executorInstanceId)
            val forced = forceCalls
            assertNull(original.captureQueueBoundary(closed, body)); assertTrue(forceCalls > forced)
            failForce = false
            assertNotNull(original.captureQueueBoundary(closed, body))
            val choice = if (allocate) QueueBoundaryChoice.ResumeContinuation(ContextKind.Ordinary) else QueueBoundaryChoice.AdvanceNormally
            val receipt = QueueBoundaryReceipt(1, identity, 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", expected, 7, choice,
                if (allocate) QueueBoundaryState.Selected else QueueBoundaryState.NormalAdvanceSelected, allocate, null, null, null)
            val authority = CompanionAuthority(rxEndpoint().serverOrigin, rxEndpoint().accountId.value, "login", "publication",
                rxEndpoint().serverAuthSessionId.value, rxEndpoint().deviceSessionId.value, rxEndpoint().clientDeviceId.value)
            val fresh = FreshQueueBoundaryDecision.captured(authority, ReceiverKey(rxEndpoint().deviceSessionId.value, rxScope().incarnation.value),
                request, body, receipt, if (allocate) QueueBoundaryDecisionPurpose.AllocateRuntime else QueueBoundaryDecisionPurpose.NormalOwner, { true })
            val decision = original.consumeQueueBoundaryDecision(closed, fresh, 1000)!!
            assertNull(original.consumeQueueBoundaryDecision(closed, fresh, 1000))
            assertEquals(receipt, connectedJson.decodeFromString<QueueBoundaryReceipt>(store.read(rxScope()).queueBoundaries.single().decisionReceiptJson!!))
            val cold = ReceiverNativeExecutor(rxScope(), store, latestPort, backgroundScope, { true }, { 100 })
            assertFalse(cold.initialize()); assertEquals(1, loads)
            if (!allocate) {
                assertTrue(decision.claimNormalOwner(originalEof.toString()) { true })
                assertFalse(decision.claimNormalOwner(originalEof.toString()) { true })
                assertEquals(1, queues.size)
            } else {
                projections.first().close()
                assertTrue(supervisor.enroll(facts)); runCurrent()
                val successor = supervisor.currentExecutor()!!
                val nextScope = closed.closed.scope.copy(predecessorClosureWitness = closed.closed.witnessId)
                val allocated = latestPort.allocateQueueBoundary(decision) { true }!!
                assertEquals(2, queues.size); assertEquals(1, loads); assertNull(latestPort.publicationSnapshot())
                assertTrue(allocated.fence.localGeneration > closed.snapshot.fence.localGeneration)
                val captured = successor.authorizationSnapshot(nextScope)!!
                val preparation = PrepareQueueBoundary(1, receiverUuidV7(Instant.parse("2026-10-14T12:00:01Z").toEpochMilli()), "2026-10-14T12:00:01Z", captured.snapshot)
                val prepareBody = "  " + connectedJson.encodeToString(preparation) + "  "
                failForce = true
                assertNull(successor.captureQueueBoundaryPreparation(decision, captured, prepareBody))
                failForce = false
                val prepared = successor.captureQueueBoundaryPreparation(decision, captured, prepareBody)!!
                assertEquals(prepareBody, prepared.preparationJson)
                assertEquals(0L, store.read(nextScope).lastDispatchSequence)
                assertNull(latestPort.allocateQueueBoundary(decision) { true })
                successor.fence(); successor.drain()
            }
        } finally { projections.forEach { it.close() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }; root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
