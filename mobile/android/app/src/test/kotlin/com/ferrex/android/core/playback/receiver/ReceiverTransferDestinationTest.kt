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
import java.time.Instant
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
class ReceiverTransferDestinationTest {
    @Test fun distinctDestinationPermitPreservesTransferredViewingAndLoadsOnlyItsAllocatedPlayerAfterOwnershipCommit() = exercise(false)
    @Test fun destinationRetirementForcesItsOwnOriginalDrainAndRetainsObservedTransferFacts() = exercise(true)
    @Test fun nativeDestinationAllocationAndStartKeepIndependentCanonicalCursors() = exercise(false, modern = true)
    @Test fun nativeReplayCreatesFreshViewingAndRestoresOwnedTransferAfterAnUnconfirmedEof() = exercise(false, replay = true)
    private fun exercise(retire: Boolean, modern: Boolean = false, replay: Boolean = false) = runTest {
        val main = StandardTestDispatcher(testScheduler); Dispatchers.setMain(main)
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "idle-start-")
        val actualQueue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        val changes = MutableStateFlow(0)
        var creations = 0; var loads = 0; var ready = false; var ended = false; var playing = false; var position = 48000L
        val begins = mutableListOf<String>()
        lateinit var events: SessionPlayer.Events
        val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_SEEK_TO_DEFAULT_POSITION).add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME).build()
        val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
            "getApplicationLooper" -> actualQueue.applicationLooper
            "getPlaybackLooper" -> actualQueue.playbackLooper
            "createMessage" -> actualQueue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlaybackState" -> if (ended) Player.STATE_ENDED else if (ready) Player.STATE_READY else Player.STATE_IDLE
            "getCurrentPosition" -> position // Controlled actual query distinct from resume hint60000.
            "getDuration" -> 100000L
            "getVolume" -> 0.6f
            "getPlayWhenReady", "isPlaying" -> playing
            "getPlayerError" -> null
            "hashCode" -> System.identityHashCode(self)
            "equals" -> self === args?.get(0)
            else -> null
        } } as ExoPlayer
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes, {
            creations++
            object : SessionPlayer {
                override val media3 = native
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing get() = playing
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++; ready = true; ended = false; playing = playback.playWhenReady; if (playback.route.startOver) position = 0; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        try {
            val endpoint = rxEndpoint().copy(deviceSessionId = rxId(17), clientDeviceId = rxId(18), serverAuthSessionId = rxId(20), nativeOwnerId = rxId(19))
            val scope = ReceiverExecutionScope(endpoint, rxId(21), 6)
            val transport = object : OrdinaryViewingTransport {
                override val scope = endpoint
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> {
                    check(replay); begins += body
                    return OrdinaryHttpResult.Success((rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(
                        viewingId = rxId(90), deliveryId = rxId(91), deviceId = endpoint.clientDeviceId, serverGeneration = 3, revision = 1))
                }
                override suspend fun observe(id: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                    check(replay); return OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain)
                }
            }
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val ordinary = OrdinaryPlaybackOwner(host, endpoint, transport, OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined),
                backgroundScope, changes, { true }, { _, _ -> true }, { issued, position ->
                    ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/unused", position ?: 60000, 60))
                }, { 60000 }, {}, {})
            if (replay) ordinary.requestReplay = { target, current, complete ->
                backgroundScope.launch {
                    val result = ordinary.begin(target)
                    if (current() && result is OrdinaryStartResult.Issued) { assertTrue(ordinary.launch(result.playback)); complete(null) }
                }
                true
            }
            val facts = ReceiverEnrollmentFacts(endpoint, ReceiverPresence(scope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 6, 3, null, "2026-10-14T12:00:00Z")
            val bound = ServiceReceiverSession(host, scope, facts, ReceiverExecutionFileStore({ root.resolve("execution") }, Dispatchers.Unconfined),
                backgroundScope, { true }, { 100 }, ordinary, { route }, idleOrdinaryStartAvailable = { true }, transferAvailable = { context -> !replay || context == null || ordinary.hasInstalledContext(context) }, nativeObservationEnabled = { modern })
            assertTrue(bound.executor.initialize()); runCurrent()
            val published = mutableListOf<LivePlaybackState>()
            val live = LivePlaybackTarget(host, backgroundScope, { 100 }, { published += it }, { _, _, _ -> },
                publicationWithheld = bound::nativePublicationWithheld)
            live.connected()
            val beforeAllocation = published.size
            val idle = bound.authorizationSnapshot()!!.snapshot
            fun canonical(snapshot: ReceiverSnapshot) = snapshot.expected().let { if (modern) it.copy(snapshotSequence = it.snapshotSequence + 10_000) else it }
            val operation = receiverUuidV7(Instant.parse("2026-10-14T12:00:00Z").toEpochMilli())
            val original = SubmitTransfer(1, operation, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                TransferEndpoint(rxId(22), 2, rxSnapshot().expected(), 7), TransferEndpoint(rxId(23), 3, canonical(idle), 11),
                com.ferrex.android.core.companion.wire.Placement.Now)
            val paused = TransferReceipt(1, operation, rxId(24), 2, original.issuedAt, original.expiresAt, rxScope().incarnation, scope.incarnation, 7, 11,
                TransferState.SourcePausedObserved, false, false, rxId(25), null, null, null, null, null)
            val delivery = TransferDelivery(paused.destinationOperationId, "a".repeat(64), original, paused)
            val allocated = bound.allocateTransferDestination(delivery)!!
            assertTrue(allocated.fence.localGeneration > idle.fence.localGeneration)
            assertEquals(1, creations); assertEquals(0, loads); assertNull(bound.publicationSnapshot())
            repeat(3) { live.refreshAuthority() }
            assertEquals(beforeAllocation, published.size)
            assertTrue(published.all { it.generation == idle.fence.localGeneration })
            val captured = bound.authorizationSnapshot()!!
            val preparation = PrepareTransferDestination(receiverUuidV7(Instant.parse("2026-10-14T12:00:01Z").toEpochMilli()), "2026-10-14T12:00:01Z", captured.snapshot)
            val body = "  " + connectedJson.encodeToString(preparation) + "  "
            assertNotNull(bound.executor.captureTransferAuthorization(TransferEndpointRole.Destination, connectedJson.encodeToString(delivery), body, captured))
            val sourceBinding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding
            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(sourceBinding.copy(deviceId = endpoint.clientDeviceId,
                deliveryId = rxId(31), serverGeneration = sourceBinding.serverGeneration + 1, revision = 6), 17, 60000)
            val permit = TransferDestinationPermit(operation, paused.destinationOperationId, rxId(32), "2026-10-14T12:00:15Z", captured.snapshot.expected(), prepared)
            val authorized = paused.copy(sequence = 3, state = TransferState.DestinationStartAuthorized, ownershipCommitted = true, destinationExecutionId = permit.executionId)
            val authority = CompanionAuthority(endpoint.serverOrigin, endpoint.accountId.value, "login", "publication", endpoint.serverAuthSessionId.value,
                endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
            fun fresh(value: CompanionAuthority = authority) = FreshTransferDestinationAuthorization.captured(value,
                ReceiverKey(endpoint.deviceSessionId.value, scope.incarnation.value), delivery, body, permit, authorized, { true })
            val wrong = fresh(authority.copy(serverAuthSessionId = rxId(26).value))
            assertNull(bound.enqueueFreshTransferDestination(wrong, captured, 1000).await()); assertNotNull(wrong.takeForExecutor { true })
            val first = fresh()
            val running = bound.enqueueFreshTransferDestination(first, captured, 1000); runCurrent()
            val record = withContext(Dispatchers.Default) { withTimeout(5000) { running.await() } }!!
            assertEquals(ReceiverExecutionStage.Observed, record.stage)
            assertEquals(ReceiverAuthorizationKind.TransferDestination, record.authorizationKind)
            assertEquals(paused.destinationOperationId, record.operationId); assertNotEquals(operation, record.operationId)
            assertEquals(canonical(idle), record.originalExpected); assertEquals(authorized, record.transferFacts)
            assertEquals(body, record.authorizationJson)
            assertEquals(1, loads); assertEquals(1, creations); assertEquals(allocated.fence.localGeneration, host.nativeGeneration)
            val retained = ordinary.recoverFacts(paused.destinationOperationId)!!
            assertEquals(OrdinaryPreparedKind.TransferDestination, retained.preparedKind)
            assertEquals(sourceBinding.viewingId, retained.binding!!.viewingId); assertEquals(17L, retained.reporterRevision)
            assertEquals(endpoint.clientDeviceId, retained.binding!!.deviceId); assertNotEquals(sourceBinding.deliveryId, retained.binding!!.deliveryId)
            assertNull(ordinary.recoverFacts(operation)); assertTrue(retained.beginBody.isEmpty())
            val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson!!)
            assertEquals(48000L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
            assertNull(bound.publicationSnapshot())
            live.refreshAuthority(); assertEquals(beforeAllocation, published.size)
            val started = authorized.copy(sequence = 4, state = TransferState.DestinationStarted, observed = packet.effect)
            assertTrue(bound.confirmTransferStarted(record, started)); assertEquals(packet.snapshot.context, bound.publicationSnapshot()!!.context)
            live.refreshAuthority()
            assertEquals(allocated.fence.localGeneration, published.last().generation)
            assertEquals(packet.snapshot.context, published.last().context)
            live.disconnected()
            assertEquals(started, bound.executor.factualRecord(record.executionId)!!.transferFacts)
            assertNull(bound.enqueueFreshTransferDestination(first, captured, 1000).await())
            val closed = bound.executor.drain()
            assertEquals(1L, closed.dispatchBarrier); assertEquals(1L, closed.drainedThrough)
            if (replay) {
                position = 100000; ended = true; playing = false; events.ended(); events.changed(); runCurrent()
                val originalWatch = ordinary.recoverFacts(paused.destinationOperationId)!!
                assertNotNull(originalWatch.pending); assertEquals(OrdinaryTerminal.Eof, originalWatch.terminalIntent!!.terminal)
                assertFalse(ordinary.hasInstalledContext(packet.snapshot.context))
                androidx.media3.common.util.Util.handlePlayButtonAction(host.screenPlayer!!); runCurrent()
                assertEquals(1, begins.size)
                val begin = connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(begins.single())
                assertEquals(StartIntent.ReplayFromBeginning, begin.intent)
                assertEquals(2, loads); assertEquals(2, creations); assertEquals(0L, position)
                val context = host.context!!.toReceiverWireContext()
                assertTrue(ordinary.hasInstalledContext(context)); assertNotEquals(packet.snapshot.context, context)
                assertEquals(originalWatch, ordinary.recoverFacts(paused.destinationOperationId))
                val freshScope = scope.copy(controlEpoch = scope.controlEpoch + 1)
                val fresh = ServiceReceiverSession(host, freshScope, facts.copy(controlEpoch = freshScope.controlEpoch),
                    ReceiverExecutionFileStore({ root.resolve("fresh-execution") }, Dispatchers.Unconfined), backgroundScope, { true }, { 100 }, ordinary,
                    { route }, transferAvailable = ordinary::hasInstalledContext)
                assertTrue(fresh.executor.initialize()); runCurrent()
                assertTrue(ActionKind.Transfer in fresh.authorizationSnapshot()!!.snapshot.capabilities.actions)
                fresh.executor.drain(); fresh.closePublication()
            }
            if (retire) {
                val proof = RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)
                val retirement = RetireTransferEndpoint(1, receiverUuidV7(Instant.parse("2026-10-14T12:00:02Z").toEpochMilli()),
                    "2026-10-14T12:00:02Z", endpoint.serverAuthSessionId, permit.executionId, permit.expected.fence, proof)
                val body = "  " + connectedJson.encodeToString(retirement)
                assertNull(bound.executor.captureProtocolRetirement(closed, permit.executionId, body, knownSourceClosure = proof))
                assertNotNull(bound.executor.captureProtocolRetirement(closed, permit.executionId, body))
                assertNull(bound.executor.captureProtocolFailure(permit.executionId, connectedJson.encodeToString(ReportFailure(permit.executionId, FailureKind.Unknown))))
                val queue = QueueSnapshot(1, 12, emptyList(), emptyList(), null, false)
                val oldFacts = RetiredTransferFacts(1, endpoint.serverAuthSessionId, TransferEndpointRole.Destination, true, true, started,
                    queue, queue, false, false, null, closed.witnessId)
                assertNull(bound.executor.mergeRetiredTransferFacts(permit.executionId, oldFacts.copy(endpoint = TransferEndpointRole.Source)))
                val known = bound.executor.mergeRetiredTransferFacts(permit.executionId, oldFacts)!!
                assertTrue(known.authorityRetired); assertEquals(ReceiverExecutionStage.Observed, known.stage)
                assertEquals(started.observed, known.transferFacts!!.observed)
                assertEquals(record.observedPacketJson, known.observedPacketJson)
                assertEquals(body, known.retirementBodyJson)
            }
            bound.closePublication()

        } finally { host.close(); actualQueue.release(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
