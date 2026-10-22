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
class ReceiverTransferSourceTest {
    @Test fun originalFreshTransferPausesAndHoldsOnlyItsSdkHeartbeatThenForcesItsOwnClosedExecutorProof() = exercise(false)
    @Test fun confirmedOwnershipMovesCloseTheOriginalHeldSourceWithoutStopOrReleasingAReplacement() = exercise(true)
    @Test fun sameEpochSourceSuccessorCarriesTheActualQuiescedProofBeforeOwnershipRelease() = exercise(true, true)
    @Test fun nativeSourcePauseRetainsOriginalProofWithIndependentCanonicalCursor() = exercise(false, modern = true)
    @Test fun playingSourceConfirmsPauseAndItsOriginalReporterBeforeClosure() = exercise(false, modern = true, playingSource = true)
    @Test fun newerLocalPauseRetainsHistoryButFencesThePreviousQuiescenceProof() = exercise(false, localBeforeProof = true)
    @Test fun visibleSpeedMenuCannotMutateAQuiescedSourceBehindItsOriginalProof() = exercise(false, speedDuringProof = true)
    private fun exercise(moveOwnership: Boolean, reenroll: Boolean = false, modern: Boolean = false, playingSource: Boolean = false, localBeforeProof: Boolean = false, speedDuringProof: Boolean = false) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "eof-capture-")
        val queues = mutableListOf<ExoPlayer>()
        val changes = MutableStateFlow(0)
        var nativeState = Player.STATE_IDLE; var loads = 0; var pauses = 0; var playing = playingSource
        lateinit var events: SessionPlayer.Events
        var parameters = androidx.media3.common.PlaybackParameters.DEFAULT
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_SET_SPEED_AND_PITCH).build()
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
                "getPlaybackParameters" -> parameters
                "setPlaybackParameters" -> { parameters = args!![0] as androidx.media3.common.PlaybackParameters; events.changed(); null }
                "getPlayWhenReady", "isPlaying" -> playing
                "getPlayerError" -> null
                "pause", "setPlayWhenReady" -> { pauses++; playing = (args?.firstOrNull() as? Boolean) ?: false; events.changed(); null }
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
        var failForce = false
        val store = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined) { path ->
            if (failForce) error("Controlled post-rename transfer force failure")
            FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        var session: ServiceReceiverSession? = null
        try {
            val endpoint = rxEndpoint(); val scope = rxScope()
            var sdk = 0
            val transport = object : OrdinaryViewingTransport {
                override val scope = endpoint
                override fun current() = true
                override suspend fun begin(body: String) = OrdinaryHttpResult.Success((rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding)
                override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> { sdk++; error("Held transfer heartbeat must never use normal HTTP") }
            }
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val ordinary = OrdinaryPlaybackOwner(host, endpoint, transport, OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined),
                backgroundScope, changes, { true }, { _, _ -> true }, { issued, hint -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(
                    issued.route, "https://example.test/unused", hint ?: 0, 60)) }, { 60000 }, {}, {})
            val issued = (ordinary.begin(route) as OrdinaryStartResult.Issued).playback
            assertTrue(ordinary.launch(issued)); runCurrent()
            val facts = ReceiverEnrollmentFacts(endpoint, ReceiverPresence(scope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId,
                "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            val bound = ServiceReceiverSession(host, scope, facts, store, backgroundScope, { true }, { 100 }, ordinary, { route },
                transferAvailable = { it is com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary }, nativeObservationEnabled = { modern })
            session = bound; assertTrue(bound.executor.initialize()); runCurrent()
            var supervisor: ReceiverAuthoritySupervisor? = null
            var successor: ServiceReceiverSession? = null
            if (reenroll) {
                lateinit var owner: ReceiverAuthoritySupervisor
                owner = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { candidate, enrollment ->
                    if (candidate == scope) bound.executor else ServiceReceiverSession(host, candidate, enrollment, store, backgroundScope,
                        { true }, { 100 }, ordinary, { route }, idleOrdinaryStartAvailable = { true },
                        quiescedPredecessor = owner.transferSourcePredecessor(candidate)).also { successor = it }.executor
                }
                owner.publish(endpoint); assertTrue(owner.enroll(facts)); supervisor = owner
            }
            assertNotNull(withContext(Dispatchers.Default) { withTimeout(5000) { bound.refreshPosition() } })
            val captured = bound.authorizationSnapshot()!!
            val capturedExpected = captured.snapshot.expected().let { if (modern) it.copy(snapshotSequence = it.snapshotSequence + 10_000) else it }
            val operation = receiverUuidV7(Instant.parse("2026-10-14T12:00:00Z").toEpochMilli())
            val destinationExpected = ExpectedPlayback(ReceiverFence(rxId(21), 6, 3), 9, null)
            val original = SubmitTransfer(1, operation, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                TransferEndpoint(rxId(22), 2, capturedExpected, 7), TransferEndpoint(rxId(23), 3, destinationExpected, 11),
                com.ferrex.android.core.companion.wire.Placement.Now)
            val receipt = TransferReceipt(1, operation, rxId(24), 2, original.issuedAt, original.expiresAt, scope.incarnation, rxId(21), 7, 11,
                TransferState.SourcePauseAuthorized, false, false, rxId(25), null, null, null, null, null)
            val delivery = TransferDelivery(operation, "a".repeat(64), original, receipt)
            val request = AuthorizeTransferSource(receiverUuidV7(Instant.parse("2026-10-14T12:00:01Z").toEpochMilli()), "2026-10-14T12:00:01Z", captured.snapshot)
            val deliveryBody = connectedJson.encodeToString(delivery)
            val body = "  " + connectedJson.encodeToString(request) + "  "
            failForce = true
            assertNull(bound.executor.captureTransferAuthorization(TransferEndpointRole.Source, deliveryBody, body, captured))
            assertEquals(body, store.read(scope).transfers.single().authorizationJson)
            assertNull(bound.executor.captureTransferAuthorization(TransferEndpointRole.Source, deliveryBody, body, captured))
            assertEquals(0, pauses)
            failForce = false
            assertNotNull(bound.executor.captureTransferAuthorization(TransferEndpointRole.Source, deliveryBody, body, captured))
            val permit = TransferQuiescePermit(operation, rxId(25), "2026-10-14T12:00:15Z", captured.snapshot.expected())
            val authority = CompanionAuthority(endpoint.serverOrigin, endpoint.accountId.value, "login", "publication", endpoint.serverAuthSessionId.value,
                endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
            fun fresh(value: CompanionAuthority = authority) = FreshTransferSourceAuthorization.captured(value,
                ReceiverKey(endpoint.deviceSessionId.value, scope.incarnation.value), delivery, body, permit, receipt, { true })
            val wrong = fresh(authority.copy(serverAuthSessionId = rxId(26).value))
            assertNull(bound.enqueueFreshTransferSource(wrong, captured, 1000).await())
            assertNotNull(wrong.takeForExecutor { true })
            val accepted = fresh()
            val running = bound.enqueueFreshTransferSource(accepted, captured, 1000); runCurrent()
            val record = withContext(Dispatchers.Default) { withTimeout(5000) { running.await() } }!!
            assertEquals(ReceiverAuthorizationKind.TransferSource, record.authorizationKind)
            assertEquals(ReceiverExecutionStage.Observed, record.stage)
            assertEquals(1, pauses); assertEquals(1, queues.size); assertEquals(1, loads); assertEquals(0, sdk)
            assertEquals(body, record.authorizationJson); assertEquals(delivery.payloadDigest, record.payloadDigest)
            val closure = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(record.sourceClosureJson!!)
            assertEquals(RuntimeState.Paused, closure.snapshot.state)
            val heartbeat = connectedJson.decodeFromJsonElement<OrdinaryViewingObservationRequest>(closure.heartbeat.jsonObject.getValue("request"))
            assertEquals(OrdinaryTerminal.Heartbeat, heartbeat.terminal)
            assertEquals(48000L, heartbeat.positionMs); assertEquals(host.launchId, heartbeat.localEngineGeneration)
            assertEquals(1L, heartbeat.eventSequence)
            assertTrue(ordinary.retryObservation(issued.operationId) is ApiResult.NetworkError); assertEquals(0, sdk)
            assertNull(bound.enqueueFreshTransferSource(accepted, captured, 1000).await())
            val committed = receipt.copy(sequence = 4, state = TransferState.DestinationStartUnknown, ownershipCommitted = true,
                destinationExecutionId = rxId(32), destinationQueueRevision = 12)
            if (moveOwnership) assertFalse(bound.confirmSourceOwnershipMoved(record, committed))
            val closed = if (reenroll) {
                val actual = supervisor!!.closeTransferSource(permit.executionId)!!
                assertEquals(record.sourceClosureJson, actual.record.sourceClosureJson)
                assertEquals(closure.snapshot, actual.source.snapshot)
                actual.closed
            } else bound.executor.drain()
            val proof = QuiescedTransferSource(receiverUuidV7(Instant.parse("2026-10-14T12:00:02Z").toEpochMilli()), "2026-10-14T12:00:02Z",
                permit.executionId, 7, closure.snapshot, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 1, 1), closure.heartbeat)
            val proofBody = "  " + connectedJson.encodeToString(proof)
            failForce = true
            assertNull(bound.executor.captureTransferSourceProof(closed, permit.executionId, proofBody))
            failForce = false
            val saved = bound.executor.captureTransferSourceProof(closed, permit.executionId, proofBody)!!
            val retainedSource = ReceiverTransferClosedSource(closed, record, closure)
            assertTrue(bound.executor.transferSourceProofCurrent(retainedSource))
            if (speedDuringProof) {
                host.screenPlayer!!.playbackParameters = androidx.media3.common.PlaybackParameters(2f)
                runCurrent()
                assertEquals(androidx.media3.common.PlaybackParameters.DEFAULT, parameters)
                assertEquals(0L, host.localMutationSequence)
                assertTrue(bound.executor.transferSourceProofCurrent(retainedSource))
                assertEquals(proofBody, store.read(scope).transfers.single().sourceProofJson)
                return@runTest
            }
            if (localBeforeProof) {
                host.dispatchControl(PlaybackControl.SetPlaying(false))
                assertEquals(1L, host.localMutationSequence)
                assertFalse(bound.executor.transferSourceProofCurrent(retainedSource))
                assertEquals(proofBody, store.read(scope).transfers.single().sourceProofJson)
                return@runTest
            }
            assertEquals(proofBody, saved.sourceProofJson); assertEquals(1L, store.read(scope).lastDispatchSequence)
            if (reenroll) {
                bound.closePublication()
                assertTrue(supervisor!!.enroll(facts)); runCurrent()
                val active = successor!!
                assertEquals(closed.witnessId, active.scope.predecessorClosureWitness)
                assertTrue(active.authorizationSnapshot()!!.snapshot.sequence > closure.snapshot.sequence)
                assertEquals(closure.snapshot.fence, active.authorizationSnapshot()!!.snapshot.fence)
            }
            if (moveOwnership) {
                assertTrue(bound.confirmSourceOwnershipMoved(record, committed)); runCurrent()
                val watch = ordinary.recoverFacts(issued.operationId)!!
                assertEquals(OrdinaryJournalPhase.Closed, watch.phase); assertNull(watch.pending); assertNull(watch.lastReceipt)
                assertEquals(committed, watch.transferOwnershipFact!!.receipt)
                assertEquals(original, watch.transferOwnershipFact!!.original)
                assertEquals(1, pauses); assertEquals(1, loads); assertEquals(0, sdk); assertNull(host.context)
                assertTrue(ordinary.retryObservation(issued.operationId) is ApiResult.HttpError)
                assertEquals(ReceiverExecutionStage.Observed, bound.executor.factualRecord(permit.executionId)!!.stage)
                assertEquals(committed, bound.executor.factualRecord(permit.executionId)!!.transferFacts)
                if (reenroll) {
                    assertNull(successor!!.publicationSnapshot())
                    assertTrue(successor!!.confirmTransferredSourceIdle(bound.executor.factualRecord(permit.executionId)!!))
                    assertEquals(RuntimeState.Idle, successor!!.publicationSnapshot()!!.state)
                    assertTrue(successor!!.publicationSnapshot()!!.fence.localGeneration > closure.snapshot.fence.localGeneration)
                    successor!!.executor.fence(); successor!!.executor.drain(); successor!!.closePublication()
                }
            }
            val cold = ServiceReceiverSession(host, scope, facts, store, backgroundScope, { true }, { 100 }, ordinary, { route })
            assertFalse(cold.executor.initialize()); cold.closePublication()
        } finally { session?.closePublication(); host.finish(authorized = false); host.close(); queues.forEach { it.release() }; root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
