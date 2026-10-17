@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.*
import org.junit.Assert.*

class ChannelRuntimeControllerBindingTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { Dispatchers.resetMain() }

    private inner class Fixture(val test: TestScope) {
        val owner = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val changes = MutableStateFlow(0)
        var authority = true
        var serviceAccepted = true
        var routeReady = true
        var routeRequests = 0
        var resolveColdRoute: suspend () -> Boolean = { routeReady = true; true }
        var preparations = 0
        var ordinary = 0
        var position = 700L
        lateinit var events: SessionPlayer.Events
        val transport = FakeChannelTransport()
        val store = MemoryChannelStore()
        val host = PlaybackSessionHost({ ordinary++; null }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs get() = position
                override val durationMs = 1000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { preparations++ }
                override fun listen(events: SessionPlayer.Events) { this@Fixture.events = events }
                override fun release() {}
            }
        }, requestService = { serviceAccepted })
        val acknowledgements = mutableListOf<ChannelMutation>()
        val rejectedLoads = mutableListOf<ChannelPlaybackContext>()
        val binding = ChannelRuntimeControllerBinding(host, transport, store, owner, { authority }, changes,
            leaseRemaining = { 60000 },
            routeResolver = { if (routeReady) PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") else null },
            streamPreparation = { _, route, position -> ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", position ?: 700, 60)) },
            acknowledged = { _, mutation, _ -> acknowledgements += mutation }, authFailed = {}, launchRejected = { rejectedLoads += it }, now = { 100 },
            prepareRoute = { routeRequests++; resolveColdRoute() })
        val checkpointGate = CompletableDeferred<Unit>()
        init {
            transport.answer = { mutation ->
                val request = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
                when (request.command) {
                    is PersonalCommand.Resume -> transport.acknowledge(mutation, directive = true)
                    is PersonalCommand.Checkpoint -> { checkpointGate.await(); transport.acknowledge(mutation) }
                    is PersonalCommand.CompleteItem -> next(mutation, request)
                    else -> transport.acknowledge(mutation)
                }
            }
        }
        private fun next(mutation: ChannelMutation, request: PersonalCommandRequest): ChannelResult<ChannelMutationValue> {
            val ticket = personalTicket().copy(ticket = finiteTicket().copy(directive_id = CH_SOURCE, server_generation = 4),
                viewing_binding = personalTicket().viewing_binding.copy(viewing_id = CH_OPERATION))
            val original = personalSession(ticket = ticket, revision = request.expected_session_revision!! + 1)
            val session = original.copy(current_turn = original.current_turn!!.copy(items = original.current_turn!!.items.map { it.copy(viewing_id = ticket.viewing_binding.viewing_id) }))
            return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(
                ChannelMode(request.expected_mode_revision + 1, CH_CHANNEL, CH_DEVICE, 4), ChannelSessionDocument.Personal(session), ChannelDirective.Personal(ticket),
                ChannelCommandReceipt(mutation.operationId, request.expected_mode_revision + 1, session.revision, false, true))))
        }
        fun start() {
            binding.controller.bind(channelBinding())
            binding.controller.open(CH_CHANNEL)
            assertTrue(binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)))
        }
        fun close() { host.close(); owner.cancel() }
        fun kinds() = transport.mutations.map { channelJson.parseToJsonElement(it.body).jsonObject.getValue("command").jsonObject.getValue("kind").jsonPrimitive.content }
    }

    @Test fun queuedEofSettlesAfterCheckpointButCannotAutoplayAfterExplicitBack() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.start(); runCurrent()
            assertEquals(1, f.preparations)
            advanceTimeBy(10000); runCurrent()
            assertEquals(listOf("resume", "checkpoint"), f.kinds())
            f.events.ended(); runCurrent()
            assertEquals(2, f.transport.mutations.size)
            f.host.finish()
            f.checkpointGate.complete(Unit); runCurrent()
            assertEquals(listOf("resume", "checkpoint", "complete_item"), f.kinds())
            assertEquals(1, f.preparations)
            assertNull(f.host.activeRoute)
            assertNull(f.binding.controller.admittedState().pending)
            assertEquals(3, f.acknowledgements.size)
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }

    @Test fun detachedBoardKeepsTheEngineOwnerAndAcknowledgedEofCanContinueOnce() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.start(); runCurrent()
            advanceTimeBy(10000); runCurrent()
            f.binding.controller.showDirectory()
            f.events.ended(); runCurrent()
            f.checkpointGate.complete(Unit); runCurrent()
            assertEquals(listOf("resume", "checkpoint", "complete_item"), f.kinds())
            assertEquals(2, f.preparations)
            val context = (f.host.context as ChannelExecutionContext).channel as ChannelPlaybackContext.Personal
            assertEquals(CH_SOURCE, context.ticket.ticket.directive_id)
            assertEquals(CH_OPERATION, context.ticket.viewing_binding.viewing_id)
            assertTrue(f.rejectedLoads.isEmpty())
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }


    @Test fun refusedAcknowledgedLoadRetriesTheExactTicketOnceWithoutAnotherResume() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.serviceAccepted = false
            f.start(); runCurrent()
            val issued = f.rejectedLoads.single()
            assertEquals(listOf("resume"), f.kinds())
            assertEquals(0, f.preparations)
            assertFalse(f.binding.retryRefusedLaunch(issued))
            f.serviceAccepted = true
            assertTrue(f.binding.retryRefusedLaunch(issued)); runCurrent()
            assertEquals(1, f.preparations)
            assertFalse(f.binding.retryRefusedLaunch(issued))
            assertEquals(listOf("resume"), f.kinds())
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }

    @Test fun refusedLoadCannotReplaceAnInterveningEngineOrOutliveAuthority() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.serviceAccepted = false
            f.start(); runCurrent()
            val issued = f.rejectedLoads.single()
            f.authority = false; f.serviceAccepted = true
            assertFalse(f.binding.retryRefusedLaunch(issued))
            f.authority = true
            val route = PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "different")
            val binding = BoundPlaybackSession(ticket = null, streamUrl = null, resume = null, progress = object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
            }, isCurrent = { true }, onInvalidated = {}, onProgress = {}, flush = { _, _ -> }, expiresInMillis = { 60000 }, sessionKey = "other",
                preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", 0, 60)) })
            assertTrue(f.host.launchExecution(PlaybackExecution(ChannelExecutionContext(issued), route, binding, f.changes)))
            runCurrent()
            assertFalse(f.binding.retryRefusedLaunch(issued))
            assertEquals(listOf("resume"), f.kinds())
        } finally { f.close() }
    }

    @Test fun restoredJournalAndFactualSessionNeverLoadThroughTheRuntimeBinding() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            val scope = ChannelJournalScope.from(channelBinding())
            val mutation = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE,
                PersonalCommand.Resume(CH_CHANNEL)), ChannelNegotiation(true, true))
            f.store.records[scope] = ChannelPendingRecord(scope, 1, 2, mutation, true)
            f.binding.controller.bind(channelBinding())
            f.binding.controller.open(CH_CHANNEL); runCurrent()
            assertNotNull(f.binding.controller.admittedState().pending)
            assertEquals(0, f.preparations)
            assertTrue(f.transport.mutations.isEmpty())
            assertTrue(f.binding.controller.retryPending()); runCurrent()
            assertEquals(1, f.transport.mutations.size)
            assertNull(f.binding.controller.admittedState().pending)
            assertNull(f.host.activeRoute)
            assertEquals(0, f.preparations)
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }

    @Test fun coldAcknowledgedRouteAndExplicitRetryDoNotIssueAnotherResume() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.routeReady = false
            f.resolveColdRoute = { false }
            f.start(); runCurrent()
            val issued = f.rejectedLoads.single()
            assertFalse(f.binding.retryRefusedLaunch(issued))
            val gate = CompletableDeferred<Unit>()
            f.resolveColdRoute = { gate.await(); f.routeReady = true; true }
            assertTrue(f.binding.retryRefusedLaunch(issued)); runCurrent()
            assertEquals(0, f.preparations)
            gate.complete(Unit); runCurrent()
            assertEquals(1, f.preparations)
            assertEquals(3, f.routeRequests)
            assertEquals(listOf("resume"), f.kinds())
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }

    @Test fun coldResolutionCannotOutliveAuthorityOrItsInitiatingScene() = runTest(dispatcher) {
        for (leaveScene in listOf(false, true)) {
            val f = Fixture(this)
            try {
                val gate = CompletableDeferred<Unit>()
                f.routeReady = false
                f.resolveColdRoute = { gate.await(); f.routeReady = true; true }
                f.start(); runCurrent()
                if (leaveScene) f.binding.controller.showDirectory() else f.authority = false
                gate.complete(Unit); runCurrent()
                assertEquals(0, f.preparations)
                assertNull(f.host.activeRoute)
            } finally { f.close() }
        }
    }

    @Test fun laterAcknowledgedSessionRetiresTheEarlierColdTicket() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            val gate = CompletableDeferred<Unit>()
            f.routeReady = false
            f.resolveColdRoute = { gate.await(); f.routeReady = true; true }
            f.start(); runCurrent()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)))
            runCurrent()
            gate.complete(Unit); runCurrent()
            assertEquals(listOf("resume", "resume"), f.kinds())
            assertEquals(0, f.preparations)
            assertNull(f.host.activeRoute)
        } finally { f.close() }
    }

    @Test fun cancelledOldResolutionCannotReplaceAYoungerLaunchAfterRebinding() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            val oldGate = CompletableDeferred<Unit>()
            f.routeReady = false
            f.resolveColdRoute = { withContext(NonCancellable) { oldGate.await(); f.routeReady = true; true } }
            f.start(); runCurrent()
            f.binding.controller.bind(null)
            f.resolveColdRoute = { f.routeReady = true; true }
            f.start(); runCurrent()
            assertEquals(1, f.preparations)
            val younger = f.host.launchId
            oldGate.complete(Unit); runCurrent()
            assertEquals(1, f.preparations)
            assertEquals(younger, f.host.launchId)
            assertEquals(2, f.routeRequests)
        } finally { f.close() }
    }
}
