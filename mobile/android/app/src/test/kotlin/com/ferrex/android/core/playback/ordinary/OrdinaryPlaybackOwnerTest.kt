@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.CompanionDelivery
import com.ferrex.android.core.companion.CompanionAuthority
import com.ferrex.android.core.companion.FreshQueueBoundaryDecision
import com.ferrex.android.core.companion.QueueBoundaryDecisionPurpose
import com.ferrex.android.core.companion.ReceiverKey
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.*
import org.junit.Assert.*
import java.nio.file.Files
import java.nio.file.Path

class OrdinaryPlaybackOwnerTest {
    private val dispatcher = StandardTestDispatcher()
    private val roots = mutableListOf<Path>()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { Dispatchers.resetMain(); roots.forEach { it.toFile().deleteRecursively() } }
    private inner class Fixture(scope: CoroutineScope) {
        val endpoint = rxEndpoint()
        val changes = MutableStateFlow(0)
        var current = true
        var nativeOwned = true
        var preparations = 0
        var position = 12000L
        var playing = true
        lateinit var events: SessionPlayer.Events
        val beginBodies = mutableListOf<String>()
        val channelStarts = mutableListOf<WireUuid?>()
        val observations = mutableListOf<OrdinaryViewingObservationRequest>()
        /** How long the device was asleep. Its clock went on, and no pause in here did. */
        var slept = 0L
        /** Nobody answers, as while the server restarts. */
        var loseBegin = false
        var loseObservation = false
        /** The server answers, and not with a receipt. */
        var refusal: OrdinaryHttpResult.Failure? = null
        var beforeObservation: ((OrdinaryViewingObservationRequest) -> Unit)? = null
        var gate: CompletableDeferred<Unit>? = null
        val binding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(revision = 7)
        val route = PlaybackRouteContract("file", binding.mediaId.id.value, BrowseMediaType.Movie, 12.0, false, "source")
        val transport = object : OrdinaryViewingTransport {
            override val scope get() = endpoint
            override fun current() = current
            override suspend fun begin(body: String, channelOccurrence: WireUuid?): OrdinaryHttpResult<OrdinaryViewingBinding> {
                beginBodies += body
                channelStarts.add(channelOccurrence)
                if (loseBegin) { loseBegin = false; return OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, absent = true) }
                return OrdinaryHttpResult.Success(binding)
            }
            override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                val request = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(body)
                beforeObservation?.invoke(request)
                observations += request
                gate?.await()
                refusal?.let { return it }
                if (loseObservation) { loseObservation = false; return OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, absent = true) }
                return OrdinaryHttpResult.Success(OrdinaryViewingReceipt(request.commandId, viewingId, request.eventSequence,
                    request.expectedViewingRevision + 1, 40, 41, false, request.terminal != OrdinaryTerminal.Heartbeat))
            }
        }
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "ordinary-fixtures")), "owner-").also(roots::add)
        val disk = OrdinaryViewingFileStore({ root }, Dispatchers.Unconfined)
        var failedDispatchWrites = 0
        var failedObservationWrites = 0
        var failedTerminalWrites = 0
        var failedDelegationWrites = 0
        val store = object : OrdinaryViewingStore {
            override suspend fun read(scope: ReceiverEndpointIdentity, id: WireUuid) = disk.read(scope, id)
            override suspend fun write(record: OrdinaryViewingRecord) {
                if (record.normalEofDecisionJson != null && failedDelegationWrites > 0) {
                    failedDelegationWrites--; throw java.io.IOException("Injected unconfirmed normal EOF delegation persistence")
                }
                if (record.phase == OrdinaryJournalPhase.DispatchIntent && failedDispatchWrites > 0) {
                    failedDispatchWrites--; throw java.io.IOException("Injected unconfirmed intent persistence")
                }
                if (record.terminalIntent != null && record.pending == null && failedTerminalWrites > 0) {
                    failedTerminalWrites--; throw java.io.IOException("Injected unconfirmed terminal persistence")
                }
                if (record.pending != null && failedObservationWrites > 0) {
                    failedObservationWrites--; throw java.io.IOException("Injected unconfirmed observation persistence")
                }
                disk.write(record)
            }
        }
        val host = PlaybackSessionHost({ error("No ordinary legacy writer") }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs get() = position
                override val durationMs = 100000L
                override val playing get() = this@Fixture.playing
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { preparations++ }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, clock = { dispatcher.scheduler.currentTime + slept })
        var id = 20
        val owner = makeOwner(scope)
        fun makeOwner(scope: CoroutineScope) = OrdinaryPlaybackOwner(host, endpoint, transport, store, scope, changes,
            { true }, { _, _ -> nativeOwned }, { issued, offset -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/unused", offset ?: 12000, 60)) }, {}, {}, { rxId(id++) })
        suspend fun start(): IssuedOrdinaryPlayback = (owner.begin(route) as OrdinaryStartResult.Issued).playback.also { assertTrue(owner.launch(it)) }
    }

    @Test fun openingPausedCannotDisplaceAnotherScreensBookmarkOnBackgroundOrStop() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.playing = false
            f.start(); runCurrent()
            assertEquals(1, f.preparations)
            f.position = 96_000
            f.events.activity() // Initial seek, still paused.
            f.events.paused()
            f.host.checkpointBackground()
            f.host.finish(); runCurrent()
            assertTrue(f.observations.isEmpty())
            assertNull(f.owner.state.value!!.terminalIntent)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun aBriefPlayBeforeTheFirstHeartbeatStillSavesPauseAndStop() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.playing = false
            f.start(); runCurrent()
            f.playing = true
            f.events.activity()
            f.playing = false
            f.position = 13_000
            f.events.paused(); runCurrent()
            f.host.finish(); runCurrent()
            assertEquals(listOf(OrdinaryTerminal.Heartbeat, OrdinaryTerminal.Stop), f.observations.map { it.terminal })
            assertTrue(f.observations.all { it.positionMs == 13_000L })
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun uncertainHeartbeatRetriesAutomaticallyWithOriginalBodyBeforeNextCheckpoint() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            f.loseObservation = true
            f.events.paused(); runCurrent()
            assertEquals(1, f.observations.size)
            assertNotNull(f.owner.state.value!!.pending)
            advanceTimeBy(1000); runCurrent()
            assertEquals(2, f.observations.size)
            assertEquals(f.observations[0], f.observations[1])
            assertNull(f.owner.state.value!!.pending)
            f.position = 23_000; f.events.paused(); runCurrent()
            assertEquals(3, f.observations.size)
            assertEquals(23_000L, f.observations.last().positionMs)
            assertEquals(f.observations[0].eventSequence + 1, f.observations.last().eventSequence)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun queueContinuationWaitsForExactEofReceiptAndReleasesOutgoingObservationLock() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            val receipt = CompletableDeferred<Unit>()
            f.gate = receipt
            var continued = 0
            f.owner.onQueueEofCommitted = { route ->
                assertEquals(f.route, route)
                assertEquals(OrdinaryJournalPhase.Closed, f.owner.state.value!!.phase)
                assertEquals(OrdinaryTerminal.Eof, f.observations.last().terminal)
                // This acquires the outgoing serial lock again. A continuation
                // invoked under that lock deadlocks here.
                assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success)
                continued++
                true
            }
            f.events.ended(); runCurrent()
            assertEquals(0, continued)
            receipt.complete(Unit); runCurrent()
            assertEquals(1, continued)
            f.events.ended(); runCurrent()
            assertEquals(1, continued)
        } finally { f.host.close(); process.cancel() }
    }


    @Test fun confirmedFollowerEofRetainsOriginalReceiptUntilAuthorityReturnsOnce() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var follower = true; var advances = 0
            f.owner.onQueueEofCommitted = {
                if (follower) false else { advances++; f.host.finish(authorized = false, priorityStop = true); true }
            }
            f.position = 100_000; f.events.ended(); runCurrent()
            val launch = f.host.launchId; val native = f.host.nativeGeneration
            val original = f.observations.single()
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.state.value!!.phase)
            assertEquals(0, advances)
            assertNotNull(f.host.retainedNativeEnd(launch, native))
            assertFalse(f.host.resumeRetainedNativeEnd(launch + 1, native))
            follower = false // The same authority entry used only after a matching Adopt.
            assertTrue(f.host.resumeRetainedNativeEnd(launch, native)); runCurrent()
            assertEquals(1, advances)
            assertNull(f.host.activeRoute)
            assertEquals(listOf(original), f.observations)
            assertFalse(f.host.resumeRetainedNativeEnd(launch, native)); runCurrent()
            assertEquals(1, advances)
            assertEquals(original.commandId, f.owner.recoverFacts(issued.operationId)!!.lastReceipt!!.commandId)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun followerEofBehindUncertainHeartbeatRetiresWithoutQueueAuthorityOrReplay() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var follower = true; var advances = 0
            f.owner.onQueueEofCommitted = { if (follower) false else { advances++; true } }
            f.loseObservation = true
            f.events.paused(); runCurrent()
            val original = f.observations.single()
            f.position = 100_000; f.events.ended(); runCurrent()
            val launch = f.host.launchId; val native = f.host.nativeGeneration
            assertNull(f.host.activeRoute)
            follower = false
            assertFalse(f.host.resumeRetainedNativeEnd(launch, native))
            assertEquals(0, advances)
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success); runCurrent()
            assertEquals(original, f.observations[1])
            assertEquals(OrdinaryTerminal.Eof, f.observations[2].terminal)
            assertEquals(0, advances)
            assertNull(f.host.activeRoute)
            assertEquals(3, f.observations.size)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun leaderEofExitsImmediatelyBehindThirtySecondUncertainBarrierAndLaterReconcilesWithoutAutoplay() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var advances = 0
            f.owner.onQueueEofCommitted = { advances++; true }
            f.beforeObservation = { f.loseObservation = true }
            f.events.paused(); runCurrent()
            val original = f.observations.single()
            // Exercise the actual retry worker until its next wakeup is30s
            // away. No explicit retry is used before or after native EOF.
            for (wait in listOf(1_000L, 2_000L, 4_000L, 8_000L, 16_000L)) {
                advanceTimeBy(wait); runCurrent()
            }
            assertTrue(f.observations.size >= 6)
            assertTrue(f.observations.all { it == original })
            val beforeEof = f.observations.size
            val originalBody = f.owner.recoverFacts(issued.operationId)!!.pending!!.body
            f.position = 100_000; f.events.ended(); runCurrent()
            assertNull("native EOF must not wait for a backoff timer", f.host.activeRoute)
            assertEquals(beforeEof, f.observations.size)
            val retained = f.owner.recoverFacts(issued.operationId)!!
            assertEquals(originalBody, retained.pending!!.body)
            val eof = retained.terminalIntent!!
            assertEquals(100_000L, eof.positionMs)
            assertEquals(0, advances)
            f.nativeOwned = false
            f.beforeObservation = null
            advanceTimeBy(29_999); runCurrent()
            assertEquals(beforeEof, f.observations.size)
            advanceTimeBy(1); runCurrent()
            assertEquals(beforeEof + 2, f.observations.size)
            assertEquals(original, f.observations[beforeEof])
            val terminal = f.observations.last()
            assertEquals(eof.commandId, terminal.commandId)
            assertEquals(eof.eventSequence, terminal.eventSequence)
            assertEquals(100_000L, terminal.positionMs)
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
            assertEquals(0, advances)
            assertEquals(1, f.preparations)
            assertEquals(1, f.beginBodies.size)
            assertNull(f.host.activeRoute)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun whoeverWaitsForTheNextTitleGetsItOnceTheServerAnswersTheEndOfThisOne() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            var advances = 0; var failures = 0
            f.owner.onQueueEofCommitted = { advances++; true }
            f.owner.onQueueEofFailed = { failures++ }
            f.owner.onQueueEofUnanswered = { it == f.route }
            f.beforeObservation = { f.loseObservation = true }
            f.position = 100_000; f.events.ended(); runCurrent()
            assertEquals(f.route, f.host.activeRoute)
            assertTrue(f.host.awaitsServer.value)
            // A restart that takes its time.
            advanceTimeBy(70_000); runCurrent()
            assertEquals(f.route, f.host.activeRoute)
            assertEquals(0, advances)
            f.beforeObservation = null; f.loseObservation = false
            advanceTimeBy(5_000); runCurrent()
            assertEquals(1, advances)
            assertEquals(0, failures)
            assertFalse(f.host.awaitsServer.value)
            assertEquals("One end, however often it was sent", 1, f.observations.distinct().size)
            assertEquals(OrdinaryTerminal.Eof, f.observations.last().terminal)
            advanceTimeBy(200_000); runCurrent()
            assertEquals(1, advances); assertEquals(0, failures)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun theEndOfATitleDoesNotWaitOutThePauseAfterALostReport() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            var advances = 0
            f.owner.onQueueEofCommitted = { advances++; true }
            f.owner.onQueueEofUnanswered = { true }
            f.beforeObservation = { f.loseObservation = true }
            f.events.paused(); runCurrent()
            for (wait in listOf(1_000L, 2_000L, 4_000L, 8_000L, 16_000L)) { advanceTimeBy(wait); runCurrent() }
            val original = f.observations.first()
            assertTrue(f.observations.all { it == original })
            // The server is back, and the next attempt half a minute away.
            f.beforeObservation = null; f.loseObservation = false
            f.position = 100_000; f.events.ended(); runCurrent()
            assertEquals(1, advances)
            assertEquals(original, f.observations[f.observations.size - 2])
            assertEquals(OrdinaryTerminal.Eof, f.observations.last().terminal)
            assertFalse(f.host.awaitsServer.value)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun aServerThatStaysAwayIsToldToWhoeverWaitsAfterTwoMinutes() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var advances = 0; var failures = 0
            f.owner.onQueueEofCommitted = { advances++; true }
            f.owner.onQueueEofFailed = { failures++ }
            f.owner.onQueueEofUnanswered = { true }
            f.beforeObservation = { f.loseObservation = true }
            f.position = 100_000; f.events.ended(); runCurrent()
            advanceTimeBy(119_000); runCurrent()
            assertEquals(0, failures)
            advanceTimeBy(1_001); runCurrent()
            assertEquals(1, failures)
            assertNull(f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            // The end itself is not lost, only nobody waits for it any more.
            f.beforeObservation = null; f.loseObservation = false
            f.nativeOwned = false
            advanceTimeBy(31_000); runCurrent()
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
            assertEquals(0, advances)
        } finally { f.host.close(); process.cancel() }
    }

    /** The server answers hours later, as soon as something wakes the device. By then nobody sits in front of it. */
    @Test fun anEndThatIsConfirmedAfterTheDeviceSleptIsFollowedByNothing() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            f.owner.onQueueEofCommitted = { error("Nobody waits any more") }
            f.owner.onQueueEofFailed = { error("It is confirmed") }
            f.owner.onQueueEofUnanswered = { true }
            f.loseObservation = true
            f.position = 100_000; f.events.ended(); runCurrent()
            assertEquals(f.route, f.host.activeRoute)
            assertTrue(f.host.awaitsServer.value)
            f.slept = 3_600_000
            advanceTimeBy(1_001); runCurrent()
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
            assertNull(f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            advanceTimeBy(200_000); runCurrent()
            assertEquals(2, f.observations.size)
            assertEquals(1, f.preparations)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun anEndThatNobodyWaitsForAnyMoreGoesWithoutAWord() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var failures = 0; var waits = true
            f.owner.onQueueEofCommitted = { error("Nobody waits") }
            f.owner.onQueueEofFailed = { failures++ }
            f.owner.onQueueEofUnanswered = { waits }
            f.beforeObservation = { f.loseObservation = true }
            f.position = 100_000; f.events.ended(); runCurrent()
            advanceTimeBy(10_000); runCurrent()
            assertEquals(f.route, f.host.activeRoute)
            waits = false
            advanceTimeBy(5_000); runCurrent()
            assertNull(f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            assertEquals(0, failures)
            f.beforeObservation = null; f.loseObservation = false
            f.nativeOwned = false
            advanceTimeBy(31_000); runCurrent()
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
            assertEquals(0, failures)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun anErrorOfTheServerItselfIsNoOutage() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            var failures = 0
            f.owner.onQueueEofCommitted = { error("No receipt") }
            f.owner.onQueueEofFailed = { failures++ }
            f.owner.onQueueEofUnanswered = { error("It answered") }
            f.refusal = OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, status = 500)
            f.position = 100_000; f.events.ended(); runCurrent()
            assertEquals(1, failures)
            assertNull(f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            assertNotNull("Its receipt is still owed", f.owner.state.value!!.pending)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun aStartThatIsGivenUpLeavesRoomForAnotherTitle() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.loseBegin = true
            assertTrue((f.owner.begin(f.route) as OrdinaryStartResult.Refused).failure.absent)
            val first = requireNotNull(f.owner.undecided).first
            assertTrue("Nobody gave it up", f.owner.begin(f.route.copy(startOver = true)) is OrdinaryStartResult.Refused)
            assertEquals(1, f.beginBodies.size)
            f.owner.abandonBegin(first)
            val issued = (f.owner.begin(f.route.copy(startOver = true)) as OrdinaryStartResult.Issued).playback
            assertNotEquals(first, issued.operationId)
            assertTrue(f.owner.retryBegin(first) is OrdinaryStartResult.Refused)
            assertEquals(2, f.beginBodies.size)
            assertEquals("Its record stays", first, f.owner.recoverFacts(first)!!.operationId)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun aServerThatSaysNoEndsTheWaitAtOnce() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            var failures = 0
            f.owner.onQueueEofCommitted = { error("Refused") }
            f.owner.onQueueEofFailed = { failures++ }
            f.owner.onQueueEofUnanswered = { true }
            f.loseObservation = true
            f.position = 100_000; f.events.ended(); runCurrent()
            assertTrue(f.host.awaitsServer.value)
            f.refusal = OrdinaryHttpResult.Failure(CompanionDelivery.Rejected, status = 409, code = "fixture_refused")
            advanceTimeBy(1_000); runCurrent()
            assertEquals(1, failures)
            assertNull(f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            assertEquals(2, f.observations.size)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun uncertainTerminalReceiptRetiresEndedOutputAndReconcilesOnlyItsOriginalBody() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var advances = 0
            f.owner.onQueueEofCommitted = { advances++; true }
            f.loseObservation = true
            f.position = 100_000; f.events.ended(); runCurrent()
            val original = f.observations.single()
            val retained = f.owner.recoverFacts(issued.operationId)!!.pending!!.body
            assertNull(f.host.activeRoute)
            assertEquals(0, advances)
            f.nativeOwned = false // Production readback also stops naming a released native owner.
            f.current = false
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.HttpError)
            assertEquals(1, f.observations.size)
            f.current = true
            // Native retirement does not clear, replace or replay the original EOF operation.
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success); runCurrent()
            assertEquals(listOf(original, original), f.observations)
            assertEquals(connectedJson.encodeToString(original), retained)
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
            assertEquals(0, advances)
            assertEquals(1, f.preparations)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun queueEofAcknowledgementCannotAdvanceAfterNewLocalInputOnTheSameLaunch() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            val receipt = CompletableDeferred<Unit>()
            f.gate = receipt
            var continued = 0
            f.owner.onQueueEofCommitted = { continued++; true }
            f.events.ended(); runCurrent()
            f.host.beforeLocalMutation()
            receipt.complete(Unit); runCurrent()
            assertEquals(0, continued)
            assertEquals(1, f.observations.count { it.terminal == OrdinaryTerminal.Eof })
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun pausedBackgroundCheckpointCoalescesBehindUncertainHeartbeatAndDrainsWithoutPlay() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            f.loseObservation = true
            f.events.paused(); runCurrent()
            val original = f.observations.single()
            assertNotNull(f.owner.state.value!!.pending)
            f.playing = false; f.position = 55_000
            f.events.paused(); runCurrent()
            f.position = 63_000
            f.host.checkpointBackground(); runCurrent()
            assertEquals(1, f.observations.size)
            advanceTimeBy(1000); runCurrent()
            assertEquals(3, f.observations.size)
            assertEquals(original, f.observations[1])
            val latest = f.observations[2]
            assertEquals(63_000L, latest.positionMs)
            assertEquals(OrdinaryTerminal.Heartbeat, latest.terminal)
            assertNotEquals(original.commandId, latest.commandId)
            assertEquals(original.eventSequence + 1, latest.eventSequence)
            assertEquals(original.expectedViewingRevision + 1, latest.expectedViewingRevision)
            assertNull(f.owner.state.value!!.pending)
            assertFalse(f.playing); assertEquals(1, f.preparations)
            advanceTimeBy(10_000); runCurrent()
            assertEquals(3, f.observations.size)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun terminalObservationSupersedesQueuedCheckpointWithoutOvertakingOriginalHeartbeat() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.start(); runCurrent()
            f.loseObservation = true
            f.events.paused(); runCurrent()
            val original = f.observations.single()
            f.playing = false; f.position = 63_000
            f.host.checkpointBackground(); runCurrent()
            f.position = 100_000; f.events.ended(); runCurrent()
            advanceTimeBy(1000); runCurrent()
            assertEquals(3, f.observations.size)
            assertEquals(original, f.observations[1])
            val terminal = f.observations[2]
            assertEquals(OrdinaryTerminal.Eof, terminal.terminal)
            assertEquals(100_000L, terminal.positionMs)
            assertEquals(original.eventSequence + 1, terminal.eventSequence)
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.state.value!!.phase)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun firstNormalOwnerForcesOneDelegationBeforeTheOriginalSdkAndRetainsExactUncertainRecovery() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            val operation = receiverUuidV7(java.time.Instant.parse("2026-10-14T12:00:00Z").toEpochMilli())
            var submissions = 0
            var originalSdk: OrdinaryViewingObservationRequest? = null
            val nativeStore = ReceiverExecutionFileStore({ f.root.resolve("native") }, Dispatchers.Unconfined)
            val services = object : OrdinaryServiceEofPort {
                override val operationId = operation
                override val endpoint get() = f.endpoint
                override fun current() = f.current
                override suspend fun submit(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<JsonObject> = error("Bare facts cannot delegate")
                override suspend fun decide(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<OrdinaryServiceEofDecision> {
                    submissions++; originalSdk = original
                    val baseline = rxSnapshot().copy(context = issued.context.issued, state = RuntimeState.Ended,
                        position = ConfirmedPosition(91, original.positionMs, original.durationMs),
                        capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)))
                    val sampled = baseline.copy(sequence = baseline.sequence + 1)
                    val native = object : ReceiverNativePort {
                        override fun snapshot() = baseline
                        override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("NormalOwner has no native permit")
                        override suspend fun captureEndedSource(expected: ExpectedPlayback) = sampled
                        override suspend fun joinDispatchBarrier() {}
                    }
                    val executor = ReceiverNativeExecutor(rxScope(), nativeStore, native, process, { f.current }, { 100 })
                    assertTrue(executor.initialize())
                    val actual = executor.captureEndedSource(baseline.expected())!!
                    val closed = executor.drain()
                    val source = executor.closedEndedSource(actual, closed)!!
                    val eof = buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(original)) }
                    val request = SubmitQueueBoundary(1, operation, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", 7,
                        baseline.expected(), actual, eof, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0))
                    val originalJson = connectedJson.encodeToString(request)
                    assertNotNull(executor.captureQueueBoundary(source, originalJson))
                    val receipt = QueueBoundaryReceipt(1, operation, 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", baseline.expected(),
                        7, QueueBoundaryChoice.AdvanceNormally, QueueBoundaryState.NormalAdvanceSelected, false, null, null, null)
                    val authority = CompanionAuthority(f.endpoint.serverOrigin, f.endpoint.accountId.value, "login", "publication", f.endpoint.serverAuthSessionId.value,
                        f.endpoint.deviceSessionId.value, f.endpoint.clientDeviceId.value)
                    val fresh = FreshQueueBoundaryDecision.captured(authority, ReceiverKey(f.endpoint.deviceSessionId.value, rxScope().incarnation.value),
                        request, originalJson, receipt, QueueBoundaryDecisionPurpose.NormalOwner, { f.current })
                    val decision = executor.consumeQueueBoundaryDecision(source, fresh, 1000)!!
                    return OrdinaryHttpResult.Success(OrdinaryServiceEofDecision.FirstNormalOwner(decision))
                }
            }
            assertTrue(f.owner.installServiceEofOwner(issued.operationId, issued.context, services))
            f.failedDelegationWrites = 1
            f.position = 100000; f.events.ended(); runCurrent()
            assertEquals(1, submissions); assertTrue(f.observations.isEmpty())
            assertNull(f.disk.read(f.endpoint, issued.operationId)!!.normalEofDecisionJson)
            assertNotNull(f.owner.state.value!!.normalEofDecisionJson)
            f.beforeObservation = { body ->
                assertNotNull(runBlocking { f.disk.read(f.endpoint, issued.operationId) }!!.normalEofDecisionJson)
                assertEquals(originalSdk, body)
            }
            f.loseObservation = true
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.NetworkError)
            assertEquals(1, f.observations.size); assertEquals(1, submissions)
            f.position = 99
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success)
            assertEquals(2, f.observations.size); assertEquals(f.observations[0], f.observations[1]); assertEquals(1, submissions)
            val retained = f.owner.recoverFacts(issued.operationId)!!
            assertEquals(OrdinaryJournalPhase.Closed, retained.phase); assertNull(retained.serviceEofFactJson)
            assertFalse(connectedJson.decodeFromString<QueueBoundaryReceipt>(retained.normalEofDecisionJson!!).eofAccepted)
            assertEquals(originalSdk!!.commandId, retained.lastReceipt!!.commandId)
            assertEquals(100000L, f.observations.last().positionMs)
            assertEquals(0L, nativeStore.read(rxScope()).lastDispatchSequence)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun aFalseBoundaryFactNeverDelegatesTheNormalSdkEof() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            var facts = 0
            val services = object : OrdinaryServiceEofPort {
                override val operationId = rxId(50)
                override val endpoint get() = f.endpoint
                override fun current() = true
                override suspend fun submit(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<JsonObject> {
                    facts++
                    return OrdinaryHttpResult.Success(buildJsonObject { put("version", 1); put("operation_id", operationId.value); put("eof_accepted", false) })
                }
            }
            assertTrue(f.owner.installServiceEofOwner(issued.operationId, issued.context, services))
            f.position = 100000; f.events.ended(); runCurrent()
            assertTrue(f.observations.isEmpty()); assertEquals(1, facts)
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.NetworkError)
            assertTrue(f.observations.isEmpty()); assertEquals(2, facts)
            val retained = f.owner.recoverFacts(issued.operationId)!!
            assertNull(retained.normalEofDecisionJson); assertNotNull(retained.pending)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun replacementCapturesTheOriginalNormalStopButCannotDispatchItBeforeTheCoupledPhase() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            val source = rxSnapshot().copy(context = issued.context.issued, state = RuntimeState.Paused,
                position = ConfirmedPosition(8, 48000, 100000))
            val stop = f.owner.captureReplacementStop(rxId(12), source)!!
            assertEquals(48000L, stop.positionMs)
            assertEquals(OrdinaryTerminal.Stop, stop.terminal)
            assertEquals(f.binding, stop.binding)
            assertEquals(7L, stop.expectedViewingRevision)
            assertEquals(f.host.launchId, stop.localEngineGeneration)
            assertEquals(stop, connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(f.owner.recoverFacts(issued.operationId)!!.pending!!.body))
            assertEquals(rxId(12), f.owner.recoverFacts(issued.operationId)!!.replacementSourceExecutionId)
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.NetworkError)
            assertTrue(f.observations.isEmpty())
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun servicesEofRetainsOneOwnerThroughUncertaintyAndNeverPostsAnOrdinaryEof() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            val submitted = mutableListOf<OrdinaryViewingObservationRequest>()
            var unconfirmed = true
            val services = object : OrdinaryServiceEofPort {
                override val operationId = rxId(50)
                override val endpoint get() = f.endpoint
                override fun current() = true
                override suspend fun submit(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<JsonObject> {
                    submitted += original
                    if (unconfirmed) { unconfirmed = false; return OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain) }
                    return OrdinaryHttpResult.Success(buildJsonObject { put("version", 1); put("operation_id", operationId.value); put("eof_accepted", true) })
                }
            }
            assertTrue(f.owner.installServiceEofOwner(issued.operationId, issued.context, services))
            f.position = 100000; f.events.ended(); runCurrent()
            assertEquals(1, submitted.size)
            assertTrue(f.observations.isEmpty())
            assertNotNull(f.owner.recoverFacts(issued.operationId)!!.pending)
            f.position = 99
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success); runCurrent()
            assertEquals(submitted[0], submitted[1])
            assertEquals(100000L, submitted[1].positionMs)
            assertTrue(f.observations.isEmpty())
            val fact = f.owner.recoverFacts(issued.operationId)!!
            assertEquals(OrdinaryJournalPhase.Closed, fact.phase)
            assertNotNull(fact.serviceEofFactJson)
            assertNull(fact.lastReceipt) // A Services boundary fact cannot fabricate an ordinary watch receipt.
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun freshPreparedUsesItsExplicitReporterSeedAndNeverBeginsOrLoadsFromColdFacts() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(binding = f.binding, initialViewingRevision = 13, resumePositionMs = 60000)
            val original = rxEnvelope()
            val permit = original.permit.copy(action = Action.PlaySelected(StartTarget.OrdinaryMedia(f.binding.mediaId, StartIntent.Resume),
                com.ferrex.android.core.companion.wire.Placement.Now), prepared = prepared)
            val envelope = original.copy(permit = permit, originalJson = connectedJson.encodeToString(permit))
            val issued = (f.owner.acceptFreshPrepared(envelope, f.route) as OrdinaryStartResult.Issued).playback
            assertTrue(f.beginBodies.isEmpty())
            assertEquals(0, f.preparations)
            assertEquals(13L, issued.context.initialViewingRevision)
            assertEquals(60000L, issued.route.initialStartPositionMs)
            assertTrue(f.owner.launch(issued)); runCurrent()
            advanceTimeBy(10000); runCurrent()
            assertEquals(13L, f.observations.single().expectedViewingRevision)
            assertEquals(7L, f.observations.single().binding.revision)
            assertEquals(envelope.originalJson, f.owner.recoverFacts(issued.operationId)!!.preparedPermitJson)
            val cold = f.makeOwner(process)
            assertTrue(cold.acceptFreshPrepared(envelope, f.route) is OrdinaryStartResult.Refused)
            assertEquals(1, f.preparations)
            assertTrue(f.beginBodies.isEmpty())
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun failedTerminalIntentWriteRetriesTheCapturedEofWithoutALaterSampleOrNewIdentity() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            f.failedTerminalWrites = 1
            f.position = 100000; f.events.ended(); runCurrent()
            val intent = f.owner.state.value!!.terminalIntent!!
            assertTrue(f.observations.isEmpty())
            assertNull(f.owner.recoverFacts(issued.operationId)!!.terminalIntent)
            f.position = 99
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success); runCurrent()
            val eof = f.observations.single()
            assertEquals(intent.commandId, eof.commandId)
            assertEquals(intent.eventSequence, eof.eventSequence)
            assertEquals(100000L, eof.positionMs)
            assertEquals(OrdinaryTerminal.Eof, eof.terminal)
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun credentialReplacementPreservesPositiveNativeOwnerWithoutBorrowingHttpOrAutoplay() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            val generation = f.host.nativeGeneration
            f.current = false; f.changes.value++; runCurrent()
            assertSame(issued.context, f.host.context)
            assertEquals(generation, f.host.nativeGeneration)
            advanceTimeBy(10000); runCurrent()
            assertTrue(f.observations.isEmpty())
            val replacement = object : OrdinaryViewingTransport by f.transport {
                override val scope = f.endpoint.copy(serverAuthSessionId = rxId(16))
                override fun current() = true
            }
            assertTrue(f.owner.rebindReporter(issued.operationId, replacement) { context, offset ->
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(context.route, "https://example.test/unused", offset ?: 12000, 60))
            })
            assertTrue(f.observations.isEmpty()) // Rebinding itself never replays or prepares.
            advanceTimeBy(10000); runCurrent()
            assertEquals(1, f.observations.size)
            val facts = f.owner.recoverFacts(issued.operationId)!!
            assertEquals(f.endpoint, facts.scope)
            assertEquals(replacement.scope, facts.lastDispatchEndpoint)
            assertEquals(1, f.beginBodies.size)
            assertEquals(1, f.preparations)
            f.host.definiteAuthorityLoss = { if (!f.nativeOwned) PlaybackEndReason.AccountChanged else null }
            f.nativeOwned = false; f.changes.value++; runCurrent()
            assertNull(f.host.activeRoute)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun failedDispatchIntentPersistenceCannotBeSkippedByExplicitBeginRetry() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.failedDispatchWrites = 2
            val first = f.owner.begin(f.route) as OrdinaryStartResult.Refused
            assertEquals(CompanionDelivery.NotDispatched, first.failure.delivery)
            val original = f.owner.state.value!!
            assertEquals(OrdinaryJournalPhase.Prepared, original.phase)
            assertEquals(0, f.beginBodies.size)
            assertTrue(f.owner.retryBegin(original.operationId) is OrdinaryStartResult.Refused)
            assertEquals(0, f.beginBodies.size)
            assertEquals(OrdinaryJournalPhase.Prepared, f.owner.recoverFacts(original.operationId)!!.phase)
            assertTrue(f.owner.retryBegin(original.operationId) is OrdinaryStartResult.Issued)
            assertEquals(listOf(original.beginBody), f.beginBodies)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun failedObservationPersistenceKeepsOriginalDraftAndRetryMustConfirmItBeforeHttp() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            f.failedObservationWrites = 2
            advanceTimeBy(10000); runCurrent()
            val originalBody = f.owner.state.value!!.pending!!.body
            assertEquals(0, f.observations.size)
            assertNull(f.owner.recoverFacts(issued.operationId)!!.pending)
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.NetworkError)
            assertEquals(0, f.observations.size)
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success)
            assertEquals(1, f.observations.size)
            assertEquals(connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(originalBody), f.observations.single())
            assertEquals(8L, f.owner.recoverFacts(issued.operationId)!!.reporterRevision)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun uncertainBeginRetainsOriginalIdentityAndColdFactsCannotBecomeAPlayer() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            f.loseBegin = true
            val occurrence = WireUuid(java.util.UUID.randomUUID().toString())
            val refused = f.owner.begin(f.route.copy(channelOccurrence = occurrence.value)) as OrdinaryStartResult.Refused
            assertEquals(CompanionDelivery.Uncertain, refused.failure.delivery)
            val original = f.owner.state.value!!
            val cold = f.makeOwner(process)
            assertEquals(original, cold.recoverFacts(original.operationId))
            assertTrue(cold.retryBegin(original.operationId) is OrdinaryStartResult.Refused)
            assertEquals(1, f.beginBodies.size)
            val issued = (f.owner.retryBegin(original.operationId) as OrdinaryStartResult.Issued).playback
            assertEquals(listOf(original.beginBody, original.beginBody), f.beginBodies)
            assertEquals(listOf(occurrence, occurrence), f.channelStarts)
            assertEquals(0, f.preparations)
            assertTrue(f.owner.launch(issued)); runCurrent()
            assertEquals(1, f.preparations)
            assertFalse(f.owner.launch(issued))
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun reporterUsesAcknowledgedRevisionWithoutMutatingTheIssuedDeliveryOrRepeatingBeginOnRetry() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            advanceTimeBy(10000); runCurrent()
            assertEquals(7L, f.observations.single().expectedViewingRevision)
            assertEquals(7L, f.observations.single().binding.revision)
            f.position = 24000
            advanceTimeBy(10000); runCurrent()
            assertEquals(8L, f.observations.last().expectedViewingRevision)
            assertEquals(7L, f.observations.last().binding.revision)
            assertEquals(issued.context.issued, f.host.context.let { (it as ServiceIssuedPlaybackContext).issued })
            val nativeGeneration = f.host.nativeGeneration
            f.host.retry(f.host.launchId); runCurrent()
            assertTrue(f.host.nativeGeneration > nativeGeneration)
            assertEquals(1, f.beginBodies.size)
            assertEquals(2, f.preparations)
        } finally { f.host.close(); process.cancel() }
    }

    @Test fun capturedEofWaitsForOriginalUncertainHeartbeatAndCannotUseALaterPlayerSample() = runTest(dispatcher) {
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val f = Fixture(process)
        try {
            val issued = f.start(); runCurrent()
            f.loseObservation = true
            advanceTimeBy(10000); runCurrent()
            val original = f.observations.single()
            f.position = 100000; f.events.ended(); runCurrent()
            f.position = 99
            assertEquals(1, f.observations.size)
            assertNotNull(f.owner.state.value!!.terminalIntent)
            assertTrue(f.owner.retryObservation(issued.operationId) is ApiResult.Success); runCurrent()
            assertEquals(original, f.observations[1])
            val eof = f.observations[2]
            assertEquals(OrdinaryTerminal.Eof, eof.terminal)
            assertEquals(100000L, eof.positionMs)
            assertEquals(8L, eof.expectedViewingRevision)
            assertTrue(eof.eventSequence > original.eventSequence)
            assertEquals(OrdinaryJournalPhase.Closed, f.owner.recoverFacts(issued.operationId)!!.phase)
            assertEquals(3, f.observations.size)
        } finally { f.host.close(); process.cancel() }
    }
}
