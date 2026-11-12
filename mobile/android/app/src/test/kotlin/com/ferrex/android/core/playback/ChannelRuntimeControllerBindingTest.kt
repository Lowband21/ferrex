@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.remote.RemoteAdapter
import com.ferrex.android.core.remote.RemoteClock
import com.ferrex.android.core.remote.Id
import com.ferrex.android.core.remote.DeviceState
import com.ferrex.android.core.remote.CommandPayload
import com.ferrex.android.core.remote.CommandBody
import com.ferrex.android.core.remote.CommandResult
import com.ferrex.android.core.remote.LoadChannel
import com.ferrex.android.core.remote.ChannelSession
import com.ferrex.android.core.remote.ChannelKind as RemoteChannelKind
import com.ferrex.android.core.remote.OwnerRev
import com.ferrex.android.core.remote.Start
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

    private inner class Fixture(val test: TestScope, dispatcher: CoroutineDispatcher = Dispatchers.Unconfined) {
        val owner = CoroutineScope(SupervisorJob() + dispatcher)
        val changes = MutableStateFlow(0)
        var authority = true
        var serviceAccepted = true
        var routeReady = true
        var routeRequests = 0
        var resolveColdRoute: suspend () -> Boolean = { routeReady = true; true }
        var preparations = 0
        val preparedStates = mutableListOf<PreparedPlayback>()
        var ordinary = 0
        var ordinaryBinding: ((PlaybackRouteContract) -> BoundPlaybackSession?)? = null
        var position = 700L
        lateinit var events: SessionPlayer.Events
        val transport = FakeChannelTransport()
        val store = MemoryChannelStore()
        val host = PlaybackSessionHost({ route -> ordinary++; ordinaryBinding?.invoke(route) }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs get() = position
                override val durationMs = 1000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { preparations++; preparedStates += playback }
                override fun listen(events: SessionPlayer.Events) { this@Fixture.events = events }
                override fun release() {}
            }
        }, requestService = { serviceAccepted })
        val acknowledgements = mutableListOf<ChannelMutation>()
        val rejectedLoads = mutableListOf<ChannelPlaybackContext>()
        val binding = ChannelRuntimeControllerBinding(host, transport, store, owner, { authority }, changes,
            routeResolver = { if (routeReady) PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") else null },
            streamPreparation = { _, route, position -> ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", position ?: 700, 60)) },
            acknowledged = { _, mutation, _ -> acknowledgements += mutation }, launchRejected = { rejectedLoads += it }, now = { 100 },
            prepareRoute = { routeRequests++; resolveColdRoute() })
        val checkpointGate = CompletableDeferred<Unit>()
        init {
            transport.answer = { mutation ->
                val request = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
                when (request.command) {
                    is PersonalCommand.Resume, is PersonalCommand.RetryCurrent -> transport.acknowledge(mutation, directive = true)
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

    @Test fun remoteChannelResumePreservesOriginAndPausedIntentButLocalSelectionStillCancels() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            var localSelections = 0
            f.host.onOrdinarySourceSelection = { localSelections++ }
            val resumed = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, true, true, CH_OPERATION) }
            runCurrent()
            assertTrue(resumed.await() is ApiResult.Success)
            assertEquals(1, f.preparations); assertFalse(f.preparedStates.single().playWhenReady)
            assertEquals(0, localSelections)
            f.host.launch(PlaybackRouteContract("local", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "source"))
            assertEquals(1, localSelections)
        } finally { f.close() }
    }

    @Test fun backCancelsPendingRemoteChannelAndLateSuccessNeverReopensOrReplays() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            val reply = CompletableDeferred<Unit>()
            f.transport.answer = { mutation ->
                if (mutation.commandKind == "resume") { reply.await(); f.transport.acknowledge(mutation, directive = true) }
                else f.transport.acknowledge(mutation)
            }
            val resumed = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) }
            runCurrent()
            f.binding.cancelRemoteCommand(CH_OPERATION)
            f.host.finish()
            reply.complete(Unit); runCurrent()
            assertTrue(resumed.await() is ApiResult.HttpError)
            assertEquals(0, f.preparations); assertNull(f.host.activeRoute)
            val count = f.transport.mutations.size
            assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) is ApiResult.HttpError)
            assertEquals(count, f.transport.mutations.size)
            assertEquals(1, f.transport.mutations.count { it.commandKind == "resume" })
        } finally { f.close() }
    }

    @Test fun channelExitCancelsAndSettlesThePendingLoadBeforeAnyNativeRouteExists() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            val reply = CompletableDeferred<Unit>()
            f.transport.answer = { mutation ->
                if (mutation.commandKind == "resume") { reply.await(); f.transport.acknowledge(mutation, directive = true) }
                else f.transport.acknowledge(mutation)
            }
            val resumed = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) }
            runCurrent(); f.binding.cancelRemoteCommand(CH_OPERATION)
            val exited = backgroundScope.async { f.binding.exitChannel(CH_CHANNEL, CH_SOURCE) }
            runCurrent(); assertFalse(exited.isCompleted); assertNull(f.host.activeRoute)
            reply.complete(Unit); runCurrent()
            assertTrue(resumed.await() is ApiResult.HttpError)
            assertTrue(exited.await() is ApiResult.Success)
            assertEquals(0, f.preparations); assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
        } finally { f.close() }
    }

    @Test fun everyServerEofFailureLeavesVisibleRecoveryAndExitStillSendsAfterTerminal() = runTest(dispatcher) {
        val errors = javaClass.classLoader!!.getResourceAsStream("channels/command-errors.json")!!.bufferedReader().use { channelJson.parseToJsonElement(it.readText()).jsonArray }
        for (envelope in errors) {
            val error = envelope.jsonObject.getValue("error").jsonObject
            val code = error.getValue("code").jsonPrimitive.content
            val f = Fixture(this, StandardTestDispatcher(testScheduler))
            try {
                f.start(); runCurrent(); assertEquals(1, f.preparations)
                f.position = 1_123 // native overshoot is clamped on the command
                f.transport.answer = { mutation -> if (mutation.commandKind == "complete_item") {
                    ChannelResult.Failure(ChannelFailure(code, error.getValue("status").jsonPrimitive.int,
                        if (error.getValue("delivery").jsonPrimitive.content == "rejected") ChannelDelivery.Rejected else ChannelDelivery.Uncertain,
                        mutation.operationId, message = error.getValue("message").jsonPrimitive.content))
                } else f.transport.acknowledge(mutation) }
                f.events.ended(); runCurrent(); advanceTimeBy(7_001); runCurrent()
                val status = f.host.channelStatus.value!!
                assertFalse(code, status.sending); assertFalse(code, status.problem.isNullOrBlank())
                assertNotNull(code, f.host.activeRoute); assertEquals(1, f.preparations)
                val end = f.transport.mutations.first { it.commandKind == "complete_item" }
                val request = channelJson.decodeFromString<PersonalCommandRequest>(end.body)
                assertEquals(1000L, (request.command as PersonalCommand.CompleteItem).observation.position_ms)
                f.host.finish(); runCurrent()
                assertTrue(code, f.kinds().contains("exit")); assertNull(f.host.activeRoute)
                assertEquals(0, f.ordinary)
            } finally { f.close() }
        }
    }

    @Test fun remoteAdapterTimeoutCancelsRealPendingResumeAndLateResponseCannotReplaceNewLocalPlay() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            val reply = CompletableDeferred<Unit>()
            f.transport.answer = { mutation ->
                if (mutation.commandKind == "resume") { reply.await(); f.transport.acknowledge(mutation, directive = true) }
                else f.transport.acknowledge(mutation)
            }
            val results = mutableListOf<CommandResult>()
            val boot = Id(java.util.UUID.randomUUID().toString())
            val adapter = RemoteAdapter(f.host, backgroundScope, RemoteClock(), { boot }, { testScheduler.currentTime * 1000 },
                { PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) }, {}, { _, result -> results += result },
                DeviceState("fixture", true, false, 1_000_000u, null), channels = f.binding)
            f.host.onOrdinarySourceSelection = adapter::localSelection
            val command = CommandPayload(Id(CH_OPERATION), null, CommandBody.LoadChannel(LoadChannel(
                Id(java.util.UUID.randomUUID().toString()), OwnerRev(1u), ChannelSession(Id(CH_CHANNEL), RemoteChannelKind.Personal, "Evening films"), Start.Playing)))
            adapter.command(command); runCurrent()
            assertEquals(1, f.transport.mutations.count { it.commandKind == "resume" })
            assertNull(f.host.activeRoute)
            advanceTimeBy(21_000); adapter.tick(); runCurrent()
            assertEquals("Playback request timed out.", (results.single() as CommandResult.Err).value.detail)
            f.ordinaryBinding = { route -> BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/local", 0, 60)) }) }
            val local = PlaybackRouteContract("local-file", java.util.UUID.randomUUID().toString(), BrowseMediaType.Movie, 0.0, false, "source")
            assertTrue(f.host.launch(local)); runCurrent()
            val launch = f.host.launchId
            assertEquals(1, f.preparations)
            reply.complete(Unit); runCurrent()
            assertEquals(local, f.host.activeRoute); assertEquals(launch, f.host.launchId)
            assertEquals(1, f.preparations)
            val mutations = f.transport.mutations.size
            adapter.command(command); runCurrent()
            assertEquals(mutations, f.transport.mutations.size)
            assertEquals(results.first(), results.last())
            assertEquals(local, f.host.activeRoute); assertEquals(launch, f.host.launchId)
        } finally { f.close() }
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
            assertEquals(listOf("resume", "checkpoint", "complete_item", "exit"), f.kinds())
            assertEquals(1, f.preparations)
            assertNull(f.host.activeRoute)
            assertNull(f.binding.controller.admittedState().pending)
            assertEquals(4, f.acknowledgements.size)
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
            assertEquals(1, f.kinds().count { it == "resume" })
            assertTrue("Refused launch reports LoadFailed", "load_failed" in f.kinds())
            assertEquals(0, f.preparations)
            assertTrue(f.binding.retryRefusedLaunch(issued)); runCurrent()
            assertEquals(0, f.preparations)
            f.serviceAccepted = true
            assertTrue(f.binding.retryRefusedLaunch(f.rejectedLoads.last())); runCurrent()
            assertEquals(1, f.preparations)
            assertFalse(f.binding.retryRefusedLaunch(issued))
            assertEquals(1, f.kinds().count { it == "resume" })
            assertTrue("Refused launch reports LoadFailed", "load_failed" in f.kinds())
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
            }, isCurrent = { true }, onInvalidated = {}, onProgress = {}, flush = { _, _ -> }, sessionKey = "other",
                preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", 0, 60)) })
            assertTrue(f.host.launchExecution(PlaybackExecution(ChannelExecutionContext(issued), route, binding, f.changes)))
            runCurrent()
            assertFalse(f.binding.retryRefusedLaunch(issued))
            assertEquals(1, f.kinds().count { it == "resume" })
            assertTrue("Refused launch reports LoadFailed", "load_failed" in f.kinds())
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
            assertNull(f.binding.controller.admittedState().pending)
            assertEquals(0, f.preparations)
            assertEquals(1, f.transport.mutations.size)
            assertFalse(f.binding.controller.retryPending())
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
            assertTrue(f.binding.retryRefusedLaunch(issued)); runCurrent()
            val gate = CompletableDeferred<Unit>()
            f.resolveColdRoute = { gate.await(); f.routeReady = true; true }
            assertTrue(f.binding.retryRefusedLaunch(f.rejectedLoads.last())); runCurrent()
            assertEquals(0, f.preparations)
            gate.complete(Unit); runCurrent()
            assertEquals(1, f.preparations)
            assertEquals(3, f.routeRequests)
            assertEquals(1, f.kinds().count { it == "resume" })
            assertTrue("Refused launch reports LoadFailed", "load_failed" in f.kinds())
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

    @Test fun newerAcknowledgementOfTheSameTicketKeepsOneColdPreparation() = runTest(dispatcher) {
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
            assertEquals(1, f.preparations)
            assertNotNull(f.host.activeRoute)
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
