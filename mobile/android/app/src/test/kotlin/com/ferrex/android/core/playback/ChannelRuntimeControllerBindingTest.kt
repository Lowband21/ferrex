@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.wire.RuntimeState
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.di.AdmissionFailure
import com.ferrex.android.core.di.AndroidOrdinaryPlaybackRoot
import com.ferrex.android.core.di.OrdinaryLaunchResult
import com.ferrex.android.core.di.OrdinaryRootAuthority
import com.ferrex.android.core.playback.ordinary.OrdinaryHttpBinding
import com.ferrex.android.core.playback.ordinary.OrdinaryViewingFileStore
import com.ferrex.android.core.playback.receiver.captureNativePlaybackFacts
import com.ferrex.android.core.playback.receiver.rxEndpoint
import com.ferrex.android.core.playback.receiver.rxId
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.*
import org.junit.Assert.*

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35], application = android.app.Application::class)
class ChannelRuntimeControllerBindingTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { Dispatchers.resetMain() }

    internal class Fixture(val test: TestScope, dispatcher: CoroutineDispatcher = Dispatchers.Unconfined,
        transportPort: (FakeChannelTransport) -> ChannelTransport = { it }, native: androidx.media3.common.Player? = null,
        prepareStream: suspend (ChannelPlaybackContext, PlaybackRouteContract, Long?) -> ApiResult<PreparedPlayback> = { _, route, position ->
            ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", position ?: 700, 60))
        }) {
        val owner = CoroutineScope(SupervisorJob() + dispatcher)
        /** How long the device was asleep. Its clock went on, and no pause in here did. */
        var slept = 0L
        val changes = MutableStateFlow(0)
        var authority = true
        var serviceAccepted = true
        var routeReady = true
        var routeRequests = 0
        var resolveColdRoute: suspend () -> Boolean = { routeReady = true; true }
        var preparations = 0
        var releases = 0
        val preparedStates = mutableListOf<PreparedPlayback>()
        var ordinary = 0
        var ordinaryBinding: ((PlaybackRouteContract) -> BoundPlaybackSession?)? = null
        var position = 700L
        var duration = 1000L
        lateinit var events: SessionPlayer.Events
        val transport = FakeChannelTransport()
        val store = MemoryChannelStore()
        val host = PlaybackSessionHost({ route -> ordinary++; ordinaryBinding?.invoke(route) }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = native
                override val positionMs get() = position
                override val durationMs get() = duration
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { preparations++; preparedStates += playback }
                override fun listen(events: SessionPlayer.Events) { this@Fixture.events = events }
                override fun release() { releases++ }
            }
        }, requestService = { serviceAccepted }, clock = { test.testScheduler.currentTime + slept })
        val acknowledgements = mutableListOf<ChannelMutation>()
        val rejectedLoads = mutableListOf<ChannelPlaybackContext>()
        val binding = ChannelRuntimeControllerBinding(host, transportPort(transport), store, owner, { authority }, changes,
            routeResolver = { if (routeReady) PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") else null },
            streamPreparation = prepareStream,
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

    /** Stateful factual reads for both wire families, with the actual command path held at HTTP. */
    private fun playbackTransport(personal: Boolean, delegate: FakeChannelTransport, advanceAtEof: Boolean = false,
        beforeMutation: suspend (ChannelMutation) -> ChannelResult<ChannelMutationValue>? = { null }): ChannelTransport {
        val ticket = finiteTicket()
        val entry = FiniteEntry(CH_OCCURRENCE, ticket.media_id, "Derek", 1000, 700, ticket.media_id)
        val entries = if (advanceAtEof) listOf(entry, entry.copy(occurrence_id = CH_SOURCE), entry.copy(occurrence_id = CH_VIEWING)) else listOf(entry)
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite playback", CH_CHANNEL,
            source = FiniteSource.Manual(entries.map { it.source_media_id })), entries, emptyList())
        val definition = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false))
        var mode = ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3)
        var session: ChannelSessionDocument = if (personal) ChannelSessionDocument.Personal(personalSession()) else
            ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", entries),
                0, true, 700, 1000, FiniteSessionStatus.Playing, ticket))
        return object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = if (personal) delegate.list(binding, negotiation) else ChannelResult.Success(listOf(definition))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = if (personal) delegate.definition(binding, channelId, negotiation) else ChannelResult.Success(definition)
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(mode, listOf(session)))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(session)
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                delegate.mutations += mutation
                beforeMutation(mutation)?.let { return it }
                val response = if (advanceAtEof && mutation.commandKind in setOf("advance", "complete_item", "skip_turn", "next_item")) {
                    val revision = mutation.expectedModeRevision!! + 1
                    val generation = mode.generation + 1
                    val nextSession: ChannelSessionDocument
                    val directive: ChannelDirective
                    when (val previous = session) {
                        is ChannelSessionDocument.Personal -> {
                            val old = previous.session.ticket!!
                            val next = old.copy(ticket = old.ticket.copy(directive_id = mutation.operationId, server_generation = generation),
                                viewing_binding = old.viewing_binding.copy(viewing_id = mutation.operationId))
                            nextSession = ChannelSessionDocument.Personal(previous.session.copy(revision = previous.revision + 1, ticket = next,
                                current_turn = previous.session.current_turn!!.let { turn -> turn.copy(items = turn.items.map { it.copy(viewing_id = next.viewing_binding.viewing_id) }) }))
                            directive = ChannelDirective.Personal(next)
                        }
                        is ChannelSessionDocument.Finite -> {
                            val cursor = previous.session.cursor + 1
                            val next = previous.session.ticket!!.copy(directive_id = mutation.operationId, server_generation = generation,
                                occurrence_id = entries[cursor].occurrence_id)
                            nextSession = ChannelSessionDocument.Finite(previous.session.copy(revision = previous.revision + 1, ticket = next, cursor = cursor))
                            directive = ChannelDirective.Finite(next)
                        }
                    }
                    ChannelCommandResponse(ChannelMode(revision, CH_CHANNEL, CH_DEVICE, generation), nextSession, directive,
                        ChannelCommandReceipt(mutation.operationId, revision, nextSession.revision, false, true))
                } else if (personal) {
                    ((delegate.acknowledge(mutation, directive = mutation.commandKind == "resume") as ChannelResult.Success).value as ChannelMutationValue.Command).value
                } else {
                    val request = channelJson.decodeFromString<FiniteCommandRequest>(mutation.body)
                    val exiting = request.command is FiniteCommand.Exit
                    val next = (session as ChannelSessionDocument.Finite).session.copy(revision = request.expected_session_revision!! + 1,
                        status = if (exiting) FiniteSessionStatus.Paused else FiniteSessionStatus.Playing, ticket = ticket.takeUnless { exiting })
                    ChannelCommandResponse(ChannelMode(request.expected_mode_revision + 1, CH_CHANNEL.takeUnless { exiting }, CH_DEVICE.takeUnless { exiting }, if (exiting) 4 else 3),
                        ChannelSessionDocument.Finite(next), if (exiting) null else ChannelDirective.Finite(ticket),
                        ChannelCommandReceipt(mutation.operationId, request.expected_mode_revision + 1, next.revision, false, true))
                }
                mode = response.mode; session = response.session!!
                return ChannelResult.Success(ChannelMutationValue.Command(response))
            }
        }
    }

    @Test fun eofAcknowledgementInstallsTwoSuccessiveIssuedItemsWithEagerNativeAuthorityObservation() = runTest(dispatcher) {
        // Mutations run on the queued dispatcher, while native authority collectors resume
        // immediately on publication, matching Main.immediate rather than hiding the handoff.
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            for (personal in listOf(false, true)) {
                val f = Fixture(this, StandardTestDispatcher(testScheduler),
                    transportPort = { playbackTransport(personal, it, advanceAtEof = true) })
                try {
                    f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                    assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                        else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                    runCurrent()
                    val identities = mutableSetOf((f.host.context as ChannelExecutionContext).channel)
                    repeat(2) { index ->
                        val outgoing = f.host.context as ChannelExecutionContext
                        val launch = f.host.launchId
                        f.events.ended(); runCurrent()
                        assertEquals("Acknowledged EOF must install the next issued source", index + 2, f.preparations)
                        val installed = f.host.context as ChannelExecutionContext
                        assertNotSame(outgoing, installed)
                        assertTrue(f.host.launchId > launch)
                        assertTrue(identities.add(installed.channel))
                        val issued = when (val channel = installed.channel) {
                            is ChannelPlaybackContext.Finite -> channel.ticket
                            is ChannelPlaybackContext.Personal -> channel.ticket.ticket
                        }
                        val command = f.transport.mutations.last { it.commandKind in setOf("advance", "complete_item") }
                        assertEquals(command.operationId, issued.directive_id)
                        assertEquals(index + 4L, issued.server_generation)
                        assertTrue(f.host.state.value is PlaybackPlayerState.Ready)
                    }
                    assertEquals(0, f.ordinary); assertTrue(f.rejectedLoads.isEmpty())
                    assertNull(f.binding.controller.admittedState().pending)
                } finally { f.close(); runCurrent() }
            }
        } finally { Dispatchers.setMain(dispatcher) }
    }

    @Test fun coldEofPreparationSurvivesQueuedRetirementOfItsAcknowledgedOutgoingPlayer() = runTest(dispatcher) {
        // Real Main collectors may retire the old engine AFTER route preparation suspended.
        // The next directive's explicit transition token must bridge that exact retirement.
        for (personal in listOf(false, true)) for (closeDuringPreparation in listOf(false, true)) {
            val f = Fixture(this, StandardTestDispatcher(testScheduler),
                transportPort = { playbackTransport(personal, it, advanceAtEof = true) })
            val metadata = CompletableDeferred<Unit>()
            try {
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                    else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                runCurrent()
                val visit = f.host.presentationVisit!!; visit.orientationLocked = true
                f.routeReady = false
                f.resolveColdRoute = { metadata.await(); f.routeReady = true; true }
                f.events.ended(); runCurrent()
                assertEquals(1, f.routeRequests)
                assertNull(f.host.context)
                assertSame(visit, f.host.presentationVisit)
                if (closeDuringPreparation) f.host.finish()
                metadata.complete(Unit); runCurrent()
                if (closeDuringPreparation) {
                    assertEquals("Back must fence late metadata", 1, f.preparations)
                    assertNull(f.host.context); assertNull(f.host.presentationVisit)
                } else {
                    assertEquals("Cold issued item must survive normal outgoing retirement", 2, f.preparations)
                    assertTrue(f.host.state.value is PlaybackPlayerState.Ready)
                    assertSame(visit, f.host.presentationVisit)
                    assertTrue(visit.orientationLocked)
                }
            } finally { metadata.complete(Unit); f.close(); runCurrent() }
        }
    }

    @Test fun acknowledgedEofCannotReopenAfterBackOrReplaceANewerExecutionWithEagerObservers() = runTest(dispatcher) {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            for (personal in listOf(false, true)) for (replace in listOf(false, true)) {
                val reply = CompletableDeferred<Unit>(); val entered = CompletableDeferred<Unit>()
                val f = Fixture(this, StandardTestDispatcher(testScheduler), transportPort = { delegate ->
                    playbackTransport(personal, delegate, advanceAtEof = true) { mutation ->
                        if (mutation.commandKind in setOf("advance", "complete_item")) { entered.complete(Unit); reply.await() }
                        null
                    }
                })
                try {
                    f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                    assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                        else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                    runCurrent(); f.events.ended(); runCurrent(); assertTrue(entered.isCompleted)
                    val replacement = object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }
                    if (replace) {
                        val route = PlaybackRouteContract("replacement", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "replacement")
                        val bound = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
                            override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
                        }, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource {
                            ApiResult.Success(PreparedPlayback(route, "https://example.test/replacement", 0, 60))
                        })
                        assertTrue(f.host.launchExecution(PlaybackExecution(replacement, route, bound, f.changes))); runCurrent()
                    } else { f.host.finish(); runCurrent() }
                    val preparations = f.preparations; val launch = f.host.launchId
                    reply.complete(Unit); runCurrent()
                    assertEquals(preparations, f.preparations); assertEquals(launch, f.host.launchId)
                    if (replace) assertSame(replacement, f.host.context) else assertNull(f.host.activeRoute)
                    assertNull(f.binding.controller.admittedState().pending)
                } finally { reply.complete(Unit); f.close(); runCurrent() }
            }
        } finally { Dispatchers.setMain(dispatcher) }
    }

    @Test fun cancelledFiniteAndPersonalStreamPreparationCannotReachNativeWhileCleanupIsHeldOrUncertain() = runTest(dispatcher) {
        for (personal in listOf(false, true)) for (uncertain in listOf(false, true)) {
            val stream = CompletableDeferred<Unit>(); val entered = CompletableDeferred<Unit>(); val exit = CompletableDeferred<Unit>()
            val f = Fixture(this, StandardTestDispatcher(testScheduler), transportPort = { delegate -> playbackTransport(personal, delegate) { mutation ->
                if (mutation.commandKind == "exit") {
                    if (uncertain) ChannelResult.Failure(ChannelFailure("channel_request_uncertain", 503, ChannelDelivery.Uncertain, mutation.operationId))
                    else { exit.await(); null }
                } else null
            } }, prepareStream = { _, route, position ->
                withContext(NonCancellable) { entered.complete(Unit); stream.await() }
                ApiResult.Success(PreparedPlayback(route, "https://example.test/cancelled", position ?: 700, 60))
            })
            try {
                f.binding.controller.bind(channelBinding()); runCurrent()
                val original = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, personal, false, CH_OPERATION) }; runCurrent()
                assertTrue(original.await() is ApiResult.Success); assertTrue(entered.isCompleted); assertEquals(0, f.preparations)
                val captured = f.host.context as ChannelExecutionContext
                assertTrue(f.host.retainsChannelExecution(captured))
                val cleanup = backgroundScope.async { f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE) }; runCurrent()
                assertNull(f.host.context); assertFalse(f.host.retainsChannelExecution(captured)); assertFalse(cleanup.isCompleted)
                assertTrue(f.kinds().contains("exit"))
                stream.complete(Unit); runCurrent()
                assertEquals(0, f.preparations); assertNull(f.host.activeRoute)
                if (uncertain) {
                    advanceTimeBy(14_100); runCurrent()
                    assertTrue(cleanup.isCompleted); assertFalse(cleanup.await() is ApiResult.Success)
                    assertNotNull(f.binding.controller.admittedState().pending)
                } else {
                    exit.complete(Unit); runCurrent()
                    assertEquals(ApiResult.Success(ChannelCancellationDisposition.Released), cleanup.await())
                }
                assertEquals(0, f.preparations)
                assertTrue(f.binding.resumeChannel(CH_CHANNEL, personal, false, CH_OPERATION) is ApiResult.HttpError)
            } finally { stream.complete(Unit); exit.complete(Unit); f.close(); runCurrent() }
        }
    }

    @Test fun terminalCleanupWithHeldMetadataOrStreamRemainsSafeAfterOperationRetirementPressure() = runTest(dispatcher) {
        for (personal in listOf(false, true)) for (metadata in listOf(false, true)) {
            val callback = CompletableDeferred<Unit>(); val entered = CompletableDeferred<Unit>()
            val f = Fixture(this, StandardTestDispatcher(testScheduler), transportPort = { playbackTransport(personal, it) }, prepareStream = { _, route, position ->
                if (!metadata) withContext(NonCancellable) { entered.complete(Unit); callback.await() }
                ApiResult.Success(PreparedPlayback(route, "https://example.test/cancelled", position ?: 700, 60))
            })
            try {
                if (metadata) {
                    f.routeReady = false
                    f.resolveColdRoute = { withContext(NonCancellable) { entered.complete(Unit); callback.await() }; f.routeReady = true; true }
                }
                f.binding.controller.bind(channelBinding()); runCurrent()
                val original = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, personal, false, CH_OPERATION) }; runCurrent()
                assertTrue(original.await() is ApiResult.Success); assertTrue(entered.isCompleted)
                val cleanup = backgroundScope.async { f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE) }; runCurrent()
                assertEquals(ApiResult.Success(ChannelCancellationDisposition.Released), cleanup.await())
                repeat(70) {
                    val harmless = backgroundScope.async { f.binding.exitChannel(CH_CHANNEL, java.util.UUID.randomUUID().toString()) }; runCurrent()
                    assertTrue(harmless.await() is ApiResult.Success)
                }
                // Metadata still holds the object; a retired native scope is already safely fenced.
                if (metadata) assertTrue(f.binding.resumeChannel(CH_CHANNEL, personal, false, CH_OPERATION) is ApiResult.HttpError)
                callback.complete(Unit); runCurrent()
                assertEquals(0, f.preparations); assertNull(f.host.context); assertNull(f.host.activeRoute)
            } finally { callback.complete(Unit); f.close(); runCurrent() }
        }
    }

    @Test fun cancellingInstalledResumeRetiresOnlyItsActualExecutionAndPreservesReplacementInput() = runTest(dispatcher) {
        for (personal in listOf(false, true)) for (replacement in 0..2) {
            val exit = CompletableDeferred<Unit>()
            val f = Fixture(this, StandardTestDispatcher(testScheduler), transportPort = { delegate -> playbackTransport(personal, delegate) {
                if (it.commandKind == "exit") exit.await()
                null
            } })
            try {
                f.binding.controller.bind(channelBinding()); runCurrent()
                val original = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, personal, false, CH_OPERATION) }; runCurrent()
                assertTrue(original.await() is ApiResult.Success); assertEquals(1, f.preparations)
                val old = f.host.context as ChannelExecutionContext
                assertTrue(f.host.retainsChannelExecution(old))
                if (replacement == 0) {
                    repeat(70) {
                        val unrelated = backgroundScope.async { f.binding.exitChannel(CH_SOURCE, java.util.UUID.randomUUID().toString()) }; runCurrent()
                        assertFalse(unrelated.await() is ApiResult.Success)
                    }
                    assertSame(old, f.host.context); assertTrue(f.host.retainsChannelExecution(old))
                    assertEquals(1, f.preparations)
                }
                var newer: PlaybackContext? = null
                if (replacement != 0) {
                    newer = if (replacement == 1) object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary } else ChannelExecutionContext(old.channel)
                    val route = PlaybackRouteContract("replacement", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "replacement")
                    val bound = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
                        override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
                    }, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/replacement", 0, 60)) })
                    assertTrue(f.host.launchExecution(PlaybackExecution(newer, route, bound, f.changes))); runCurrent()
                    if (replacement == 2) { assertEquals(old, newer); assertNotSame(old, newer) }
                }
                val launch = f.host.launchId; val generation = f.host.nativeGeneration; val releases = f.releases
                f.binding.cancelRemoteCommand(CH_OPERATION)
                if (replacement == 0) {
                    assertNull(f.host.context); assertNull(f.host.activeRoute); assertEquals(releases + 1, f.releases)
                } else {
                    assertSame(newer, f.host.context); assertEquals(launch, f.host.launchId); assertEquals(generation, f.host.nativeGeneration); assertEquals(releases, f.releases)
                }
                assertFalse(f.host.retainsChannelExecution(old)); runCurrent()
                if (replacement != 0) assertSame(newer, f.host.context)
                exit.complete(Unit); runCurrent()
                if (replacement != 0) assertSame(newer, f.host.context)
            } finally { exit.complete(Unit); f.close(); runCurrent() }
        }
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

    @Test fun everyServerEofFailureExitsPresentationAndRetainsOriginalRecoveryUntilExplicitExit() = runTest(dispatcher) {
        val errors = javaClass.classLoader!!.getResourceAsStream("channels/command-errors.json")!!.bufferedReader().use { channelJson.parseToJsonElement(it.readText()).jsonArray }
        for (envelope in errors) {
            val error = envelope.jsonObject.getValue("error").jsonObject
            val code = error.getValue("code").jsonPrimitive.content
            val f = Fixture(this, StandardTestDispatcher(testScheduler))
            try {
                f.binding.controller.bind(channelBinding()); runCurrent()
                f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
                assertEquals(1, f.preparations)
                f.position = 1_123 // native overshoot is clamped on the command
                f.transport.answer = { mutation -> if (mutation.commandKind == "complete_item") {
                    ChannelResult.Failure(ChannelFailure(code, error.getValue("status").jsonPrimitive.int,
                        if (error.getValue("delivery").jsonPrimitive.content == "rejected") ChannelDelivery.Rejected else ChannelDelivery.Uncertain,
                        mutation.operationId, message = error.getValue("message").jsonPrimitive.content))
                } else f.transport.acknowledge(mutation) }
                f.events.ended(); runCurrent(); advanceTimeBy(7_001); runCurrent()
                assertFalse(code, f.binding.controller.admittedState().sending)
                assertNotNull(code, f.binding.controller.admittedState().failure)
                assertNull(code, f.host.activeRoute); assertEquals(1, f.preparations)
                val end = f.transport.mutations.first { it.commandKind == "complete_item" }
                val request = channelJson.decodeFromString<PersonalCommandRequest>(end.body)
                assertEquals(1000L, (request.command as PersonalCommand.CompleteItem).observation.position_ms)
                // The controller's existing critical-command retry reconciles the
                // identical operation. Native retirement cannot mint another EOF.
                assertEquals(listOf(end), f.transport.mutations.filter { it.commandKind == "complete_item" }.distinct())
                assertFalse(code, f.kinds().contains("exit"))
                if (error.getValue("delivery").jsonPrimitive.content != "rejected") {
                    assertEquals(end, f.binding.controller.admittedState().pending!!.mutation)
                    assertEquals(end, f.store.records.values.single().mutation)
                }
                val exit = async { f.binding.exitChannel(CH_CHANNEL, java.util.UUID.randomUUID().toString()) }; runCurrent()
                assertTrue(code, exit.await() is ApiResult.Success)
                assertTrue(code, f.kinds().contains("exit")); assertNull(f.host.activeRoute)
                assertEquals(0, f.ordinary)
            } finally { f.close() }
        }
    }

    @Test fun eofDeadlinePreservesExactPendingCommandAndLateAcknowledgementCannotAutoplay() = runTest(dispatcher) {
        for (personal in listOf(false, true)) {
            val reply = CompletableDeferred<Unit>()
            val f = Fixture(this, StandardTestDispatcher(testScheduler), transportPort = { delegate ->
                playbackTransport(personal, delegate, advanceAtEof = true) { mutation ->
                    if (mutation.commandKind in setOf("advance", "complete_item")) reply.await()
                    null
                }
            })
            try {
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                    else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                runCurrent(); f.events.ended(); runCurrent()
                val original = f.binding.controller.admittedState().pending!!.mutation
                assertEquals(original, f.store.records.values.single().mutation)
                advanceTimeBy(60_000); runCurrent()
                assertNotNull("the ended picture stays while the answer may still come", f.host.activeRoute)
                assertTrue(f.host.awaitsServer.value)
                advanceTimeBy(65_001); runCurrent()
                assertNull(f.host.activeRoute)
                assertFalse(f.host.awaitsServer.value)
                assertTrue(f.binding.controller.admittedState().sending)
                assertEquals(original, f.binding.controller.admittedState().pending!!.mutation)
                assertEquals(original, f.store.records.values.single().mutation)
                assertEquals(1, f.transport.mutations.count { it.operationId == original.operationId })
                assertFalse(f.kinds().contains("exit"))
                reply.complete(Unit); runCurrent()
                assertNull(f.binding.controller.admittedState().pending)
                assertTrue(f.store.records.isEmpty())
                assertEquals(1, f.preparations)
                assertNull(f.host.activeRoute)
                assertEquals(1, f.transport.mutations.count { it.operationId == original.operationId })
                assertTrue(f.acknowledgements.any { it.operationId == original.operationId })
            } finally { reply.complete(Unit); f.close(); runCurrent() }
        }
    }

    private fun terminalControlNative(
        endedAt: (() -> Long)? = null, duration: Long = 1_000L,
        wanted: java.util.concurrent.atomic.AtomicBoolean? = null, onSeek: () -> Unit = {}
    ): androidx.media3.common.Player {
        var volume = 1f
        val commands = androidx.media3.common.Player.Commands.Builder().addAll(
            androidx.media3.common.Player.COMMAND_GET_VOLUME, androidx.media3.common.Player.COMMAND_SET_VOLUME,
            androidx.media3.common.Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)
            .addIf(androidx.media3.common.Player.COMMAND_PLAY_PAUSE, wanted != null).build()
        return java.lang.reflect.Proxy.newProxyInstance(androidx.media3.common.Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java)) { self, method, args -> when (method.name) {
                "getApplicationLooper" -> android.os.Looper.getMainLooper()
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getVolume" -> volume
                "setVolume" -> { volume = args!![0] as Float; null }
                "getPlaybackState" -> if (endedAt != null) androidx.media3.common.Player.STATE_ENDED else androidx.media3.common.Player.STATE_READY
                "getCurrentPosition" -> endedAt?.invoke() ?: 700L
                "getDuration", "getBufferedPosition" -> duration
                "getPlayWhenReady" -> wanted?.get() ?: true
                "setPlayWhenReady" -> { wanted?.set(args!![0] as Boolean); null }
                "isPlaying" -> true
                "seekTo" -> { onSeek(); null }
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false
                    java.lang.Integer.TYPE -> 0
                    java.lang.Long.TYPE -> 0L
                    java.lang.Float.TYPE -> 0f
                    java.lang.Double.TYPE -> 0.0
                    else -> null
                }
            } } as androidx.media3.common.Player
    }

    @Test fun volumeAndMutePreserveEofAdvancementAndFailureOrDeadlineRetirement() = runTest(dispatcher) {
        for (personal in listOf(false, true)) for (outcome in listOf("success", "failure", "deadline")) {
            val reply = CompletableDeferred<Unit>()
            val f = Fixture(this, StandardTestDispatcher(testScheduler), native = terminalControlNative(), transportPort = { delegate ->
                playbackTransport(personal, delegate, advanceAtEof = true) { mutation ->
                    if (mutation.commandKind in setOf("advance", "complete_item")) {
                        reply.await()
                        if (outcome == "failure") ChannelResult.Failure(ChannelFailure("channel_request_uncertain", 503,
                            ChannelDelivery.Uncertain, mutation.operationId)) else null
                    } else null
                }
            })
            try {
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                    else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                runCurrent(); f.events.ended(); runCurrent()
                val execution = f.host.context as ChannelExecutionContext
                val end = f.host.channelNativeEnd(execution)!!
                val original = f.binding.controller.admittedState().pending!!.mutation
                val input = f.host.localMutationSequence
                assertTrue(f.host.dispatchControl(PlaybackControl.Volume(0.4f)))
                assertTrue(f.host.dispatchControl(PlaybackControl.Muted(true)))
                assertTrue(f.host.localMutationSequence > input)
                assertTrue(f.host.retainsChannelEnd(execution, end))
                if (outcome == "deadline") {
                    advanceTimeBy(60_000); runCurrent()
                    assertTrue(f.host.retainsChannelEnd(execution, end))
                    advanceTimeBy(65_001); runCurrent()
                    assertNull(f.host.activeRoute)
                    assertEquals(original, f.store.records.values.single().mutation)
                }
                reply.complete(Unit); runCurrent()
                if (outcome == "failure") { advanceTimeBy(7_001); runCurrent() }
                assertEquals(if (outcome == "success") 2 else 1, f.preparations)
                if (outcome != "success") assertNull(f.host.activeRoute)
                assertEquals(listOf(original), f.transport.mutations.filter { it.operationId == original.operationId }.distinct())
                assertFalse(f.kinds().contains("exit"))
                if (outcome == "failure") assertEquals(original, f.store.records.values.single().mutation)
                else assertNull(f.binding.controller.admittedState().pending)
            } finally { reply.complete(Unit); f.close(); runCurrent() }
        }
    }

    @Test fun acknowledgedEofCannotAutoplayOverActivityInTheSameNativeGeneration() = runTest(dispatcher) {
        for (personal in listOf(false, true)) for (receiverSeek in listOf(false, true)) {
            val reply = CompletableDeferred<Unit>()
            lateinit var f: Fixture
            f = Fixture(this, StandardTestDispatcher(testScheduler), native = terminalControlNative { f.events.activity() }, transportPort = { delegate ->
                playbackTransport(personal, delegate, advanceAtEof = true) { mutation ->
                    if (mutation.commandKind in setOf("advance", "complete_item")) reply.await()
                    null
                }
            })
            try {
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                    else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                runCurrent(); f.events.ended(); runCurrent()
                val execution = f.host.context as ChannelExecutionContext
                val launch = f.host.launchId
                val generation = f.host.nativeGeneration
                val input = f.host.localMutationSequence
                val original = f.binding.controller.admittedState().pending!!.mutation
                val end = f.host.channelNativeEnd(execution)!!
                assertTrue(f.host.retainsChannelEnd(execution, end))
                if (receiverSeek) assertTrue(f.host.dispatchControl(PlaybackControl.Seek(200), origin = PlaybackInputOrigin.Receiver))
                else f.events.activity()
                runCurrent()
                assertSame(execution, f.host.context)
                assertEquals(launch, f.host.launchId)
                assertEquals(generation, f.host.nativeGeneration)
                assertEquals(input, f.host.localMutationSequence)
                assertFalse(f.host.retainsChannelEnd(execution, end))
                reply.complete(Unit); runCurrent()
                assertEquals("the acknowledged old EOF cannot prepare over the resumed segment", 1, f.preparations)
                assertNull(f.binding.controller.admittedState().pending)
                assertTrue(f.store.records.isEmpty())
                assertEquals(1, f.transport.mutations.count { it.operationId == original.operationId })
                assertTrue(f.acknowledgements.any { it.operationId == original.operationId })
            } finally { reply.complete(Unit); f.close(); runCurrent() }
        }
    }

    @Test fun invalidCheckpointAndEofReceiptsReleaseAdmissionForRetryDiscardAndExit() = runTest(dispatcher) {
        for (discard in listOf(false, true)) {
            val f = Fixture(this, StandardTestDispatcher(testScheduler))
            try {
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
                f.transport.answer = { mutation -> f.transport.acknowledge(mutation, receiptId = CH_SOURCE) }
                advanceTimeBy(10_001); runCurrent()
                assertNull(f.binding.controller.admittedState().pending) // invalid checkpoints are droppable too
                f.events.ended(); runCurrent(); advanceTimeBy(7_001); runCurrent()
                assertFalse(f.binding.controller.admittedState().sending)
                assertEquals("channel_response_invalid", f.binding.controller.admittedState().failure!!.code)
                assertEquals(f.transport.mutations.last().operationId, f.binding.controller.settlement.value!!.operationId)
                f.transport.answer = { f.transport.acknowledge(it) }
                assertTrue(if (discard) f.binding.controller.discardAndReload() else f.binding.controller.retryPending()); runCurrent()
                val exit = async { f.binding.exitChannel(CH_CHANNEL, java.util.UUID.randomUUID().toString()) }; runCurrent()
                assertTrue(exit.await() is ApiResult.Success)
                assertTrue(f.kinds().contains("exit")); assertNull(f.host.activeRoute)
                assertFalse(f.binding.controller.admittedState().sending)
            } finally { f.close() }
        }
    }

    @Test fun heldRemoteExitCannotFinishANewerOrdinaryOrSameChannelLaunch() = runTest(dispatcher) {
        for (sameChannel in listOf(false, true)) {
            val f = Fixture(this)
            try {
                f.start(); runCurrent()
                val old = (f.host.context as ChannelExecutionContext).channel
                val reply = CompletableDeferred<Unit>()
                f.transport.answer = { mutation -> if (mutation.commandKind == "exit") reply.await(); f.transport.acknowledge(mutation) }
                val exited = backgroundScope.async { f.binding.exitChannel(CH_CHANNEL, CH_OPERATION) }
                runCurrent(); assertFalse(exited.isCompleted)
                f.binding.cancelRemoteCommand(CH_OPERATION)
                val replacement: PlaybackContext = if (sameChannel) ChannelExecutionContext(old) else object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }
                val route = PlaybackRouteContract("replacement", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "replacement")
                val bound = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
                    override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
                }, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/replacement", 0, 60)) })
                assertTrue(f.host.launchExecution(PlaybackExecution(replacement, route, bound, f.changes))); runCurrent()
                val replacementLaunch = f.host.launchId
                reply.complete(Unit); runCurrent()
                assertTrue(exited.await() is ApiResult.HttpError)
                assertEquals(replacementLaunch, f.host.launchId); assertSame(replacement, f.host.context); assertEquals(route, f.host.activeRoute)
                assertEquals(ApiResult.Success(ChannelCancellationDisposition.Released), f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE))
                assertSame(replacement, f.host.context)
                val sent = f.transport.mutations.size
                assertTrue(f.binding.exitChannel(CH_CHANNEL, CH_OPERATION) is ApiResult.HttpError)
                assertEquals(sent, f.transport.mutations.size)
            } finally { f.close() }
        }
    }

    @Test fun cancelledRemoteExitDuringReadbackNeverPosts() = runTest(dispatcher) {
        val reads = CompletableDeferred<Unit>(); val entered = CompletableDeferred<Unit>()
        var block = false
        val f = Fixture(this, transportPort = { delegate -> object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
                if (block) { entered.complete(Unit); reads.await() }
                return delegate.mode(binding, negotiation)
            }
        } })
        try {
            f.start(); runCurrent(); block = true
            val exited = backgroundScope.async { f.binding.exitChannel(CH_CHANNEL, CH_OPERATION) }
            runCurrent(); assertTrue(entered.isCompleted)
            f.binding.cancelRemoteCommand(CH_OPERATION); reads.complete(Unit); runCurrent()
            assertTrue(exited.await() is ApiResult.HttpError)
            assertFalse(f.kinds().contains("exit")); assertNotNull(f.host.activeRoute)
        } finally { f.close() }
    }

    @Test fun openLineupAdvanceBelongsOnlyToThisPlayerAndCapturesItsActualSample() = runTest(dispatcher) {
        val f = Fixture(this, StandardTestDispatcher(testScheduler), native = terminalControlNative())
        val gate = CompletableDeferred<Unit>()
        var follower = true
        try {
            f.host.queueBinding = PlaybackQueueBinding(f.host, read = {
                f.binding.channelQueueState()?.let { (definition, document) ->
                    channelPlaybackQueue(definition, document, CH_OCCURRENCE, canSkip = false)
                }
            }, start = { _, _, _ -> error("No ordinary launch for a channel") }, follower = { follower })
            f.transport.answer = { mutation ->
                if (mutation.commandKind == "skip_turn") gate.await()
                f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume")
            }
            f.binding.controller.bind(channelBinding()); runCurrent()
            f.binding.controller.open(CH_CHANNEL); runCurrent()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)))
            runCurrent()
            f.host.queueBinding!!.opened()
            val action = requireNotNull(f.host.channelStatus.value?.lineupAction)
            assertEquals(ChannelLineupAction.Kind.NextTurn, action.kind)
            assertFalse(f.host.advanceChannelLineup(action))
            follower = false
            f.host.queueBinding!!.opened()
            assertFalse(f.host.advanceChannelLineup(action.copy(generation = action.generation + 1)))
            assertFalse(f.host.advanceChannelLineup(action.copy(key = CH_OPERATION)))
            assertEquals(listOf("resume"), f.kinds())
            assertTrue(f.host.advanceChannelLineup(action))
            assertFalse(f.host.advanceChannelLineup(action))
            runCurrent()
            assertEquals(listOf("resume", "skip_turn"), f.kinds())
            val request = channelJson.decodeFromString<PersonalCommandRequest>(f.transport.mutations.last().body)
            val command = request.command as PersonalCommand.SkipTurn
            assertEquals(command.ticket, command.observation?.ticket)
            assertEquals(700L, command.observation?.position_ms)
            assertEquals(action.key, command.ticket.ticket.occurrence_id)
            assertEquals(0, f.ordinary)
        } finally { gate.complete(Unit); f.close() }
    }

    @Test fun channelControlsRejectStaleIdentityBeforeNativeOrHttpAndCompleteRealLocalAndReceiverActions() = runTest(dispatcher) {
        var playing = true; var setters = 0
        val available = androidx.media3.common.Player.Commands.Builder().add(androidx.media3.common.Player.COMMAND_PLAY_PAUSE)
            .add(androidx.media3.common.Player.COMMAND_GET_VOLUME).build()
        val native = java.lang.reflect.Proxy.newProxyInstance(androidx.media3.common.Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java)) { _, method, args -> when (method.name) {
                "getApplicationLooper" -> android.os.Looper.getMainLooper()
                "getAvailableCommands" -> available; "isCommandAvailable" -> available.contains(args!![0] as Int)
                "getVolume" -> 1f; "getPlaybackState" -> androidx.media3.common.Player.STATE_READY
                "getCurrentPosition" -> 700L; "getDuration" -> 1000L; "isPlaying", "getPlayWhenReady" -> playing
                "getCurrentMediaItemIndex" -> 0
                "setPlayWhenReady", "pause", "play" -> { setters++; playing = if (method.name == "setPlayWhenReady") args!![0] as Boolean else method.name == "play"; null }
                else -> null
            } } as androidx.media3.common.Player
        val f = Fixture(this, StandardTestDispatcher(testScheduler), native = native)
        f.transport.answer = { mutation ->
            val result = (f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume") as ChannelResult.Success).value as ChannelMutationValue.Command
            if (mutation.commandKind == "resume") {
                val session = (result.value.session as ChannelSessionDocument.Personal).session
                val ticket = session.ticket!!.copy(ticket = session.ticket!!.ticket.copy(directive_id = mutation.operationId))
                ChannelResult.Success(result.copy(value = result.value.copy(session = ChannelSessionDocument.Personal(session.copy(ticket = ticket)), directive = ChannelDirective.Personal(ticket))))
            } else ChannelResult.Success(result)
        }
        try {
            f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            val generation = f.host.nativeGeneration; val before = f.transport.mutations.size
            assertFalse(f.host.dispatchControl(PlaybackControl.SetPlaying(false), generation - 1))
            assertFalse(f.host.dispatchControl(PlaybackControl.SetPlaying(false), generation, stillCurrent = { false }))
            val outcomes = mutableListOf<PlaybackControlResult>(); var admitted = true
            assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false), generation, stillCurrent = { admitted }, completed = outcomes::add))
            admitted = false; runCurrent()
            assertEquals(listOf(PlaybackControlResult.Rejected), outcomes); assertEquals(before, f.transport.mutations.size); assertEquals(0, setters)
            outcomes.clear()
            assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false), generation, completed = outcomes::add)); runCurrent()
            assertEquals(listOf(PlaybackControlResult.Applied), outcomes); assertFalse(playing); assertTrue(f.kinds().contains("pause"))
            var localSelections = 0; f.host.onOrdinarySourceSelection = { localSelections++ }
            outcomes.clear()
            assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true), f.host.nativeGeneration, origin = PlaybackInputOrigin.Receiver, completed = outcomes::add)); runCurrent()
            assertEquals(listOf(PlaybackControlResult.Applied), outcomes); assertEquals(0, localSelections)
            assertFalse(f.host.dispatchControl(PlaybackControl.SetPlaying(false), generation)) // same media, new launch
            val answer = f.transport.answer; val held = CompletableDeferred<Unit>()
            f.transport.answer = { mutation -> if (mutation.commandKind == "resume") held.await(); answer(mutation) }
            outcomes.clear()
            assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true), f.host.nativeGeneration, origin = PlaybackInputOrigin.Receiver, completed = outcomes::add)); runCurrent()
            assertTrue(outcomes.isEmpty())
            val replacement = object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }
            val route = PlaybackRouteContract("ordinary", CH_MEDIA, BrowseMediaType.Episode, 0.0, false, "ordinary")
            val bound = BoundPlaybackSession(null, null, null, object : PlaybackProgressReporter {
                override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double) = ApiResult.Success(Unit)
            }, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/ordinary", 0, 60)) })
            assertTrue(f.host.launchExecution(PlaybackExecution(replacement, route, bound, f.changes))); runCurrent()
            val replacementLaunch = f.host.launchId
            held.complete(Unit); runCurrent()
            assertEquals(listOf(PlaybackControlResult.Rejected), outcomes)
            assertSame(replacement, f.host.context); assertEquals(replacementLaunch, f.host.launchId)
        } finally { f.close() }
    }

    @Test fun finiteAndPersonalNeedsAttentionRetainRecoveryWithoutRenderingPermitAndUseNewTicketForSkipExit() = runTest(dispatcher) {
        for ((personal, single) in listOf(false to false, true to false, true to true)) {
            val oldTicket = finiteTicket()
            val newTicket = oldTicket.copy(directive_id = CH_SOURCE, server_generation = 4)
            val wrapped = personalTicket().copy(ticket = newTicket)
            val entry = FiniteEntry(CH_OCCURRENCE, oldTicket.media_id, "Unavailable next", 1000, 0, oldTicket.media_id)
            val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite recovery", CH_CHANNEL,
                source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
            val definition = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false))
            var finiteSession = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0, true, 700, 1000, FiniteSessionStatus.Playing, oldTicket)
            var advanced = false
            val f = Fixture(this, StandardTestDispatcher(testScheduler), transportPort = { delegate -> object : ChannelTransport by delegate {
                override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = if (personal) delegate.list(binding, negotiation) else ChannelResult.Success(listOf(definition))
                override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = if (personal) delegate.definition(binding, channelId, negotiation) else ChannelResult.Success(definition)
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = if (personal) delegate.mode(binding, negotiation) else ChannelResult.Success(ChannelModeResponse(
                    ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Finite(finiteSession))))
                override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = if (personal) delegate.session(binding, channelId, negotiation) else ChannelResult.Success(ChannelSessionDocument.Finite(finiteSession))
                override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                    if (personal && mutation.commandKind !in setOf("complete_item", "skip_turn", "next_item")) return delegate.mutate(binding, mutation)
                    delegate.mutations += mutation
                    val modeRevision = mutation.expectedModeRevision!! + 1
                    if (mutation.commandKind in setOf("skip_turn", "next_item") || mutation.commandKind == "advance" && advanced)
                        return ChannelResult.Failure(ChannelFailure("channel_retry", 503, ChannelDelivery.Rejected, mutation.operationId))
                    if (personal) {
                        val request = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
                        val session = personalSession(binding, wrapped, request.expected_session_revision!! + 1).copy(status = PersonalSessionStatus.NeedsAttention,
                            future = channelForecast(binding).copy(notices = emptyList()))
                        return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(modeRevision, CH_CHANNEL, CH_DEVICE, 4),
                            ChannelSessionDocument.Personal(session), null, ChannelCommandReceipt(mutation.operationId, modeRevision, session.revision, false, true))))
                    }
                    val request = channelJson.decodeFromString<FiniteCommandRequest>(mutation.body)
                    val exit = request.command is FiniteCommand.Exit
                    if (request.command is FiniteCommand.Advance) advanced = true
                    finiteSession = finiteSession.copy(revision = request.expected_session_revision!! + 1, status = if (exit) FiniteSessionStatus.Paused else if (advanced) FiniteSessionStatus.NeedsAttention else FiniteSessionStatus.Playing,
                        ticket = if (exit) null else if (advanced) newTicket else oldTicket)
                    return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(modeRevision, CH_CHANNEL.takeUnless { exit }, CH_DEVICE.takeUnless { exit }, if (advanced) 4 else 3),
                        ChannelSessionDocument.Finite(finiteSession), if (!advanced && !exit) ChannelDirective.Finite(oldTicket) else null,
                        ChannelCommandReceipt(mutation.operationId, modeRevision, finiteSession.revision, false, true))))
                }
            } })
            try {
                if (single) f.transport.capability = channelCapabilities().copy(item_navigation_version = 1)
                f.binding.controller.bind(channelBinding()); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)) else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL))); runCurrent()
                f.events.ended(); runCurrent()
                assertNotNull(f.host.activeRoute); assertNotNull(f.host.context); assertEquals(1, f.preparations); assertTrue(f.releases > 0)
                assertTrue(f.host.state.value is PlaybackPlayerState.Error); assertFalse(f.host.channelStatus.value!!.problem.isNullOrBlank())
                val shown = requireNotNull(f.host.channelStatus.value)
                val action = requireNotNull(shown.recovery)
                assertEquals(if (personal) ChannelLineupAction.Kind.NextTurn else ChannelLineupAction.Kind.SkipLast, action.skip)
                assertEquals(single, action.canSkipTitle)
                assertEquals(if (personal) "Derek" else "Unavailable next", action.programme)
                assertEquals(700L, action.savedPositionMs)
                // Model a delayed UI delivery before the status flow publishes the replacement ticket.
                val stale = shown.copy(recovery = action.copy(directive = oldTicket.directive_id))
                val before = f.transport.mutations.size
                f.host.channelStatus.value = stale
                f.host.skipFailedTitle(stale)
                f.host.skipChannel(stale)
                runCurrent()
                assertEquals(before, f.transport.mutations.size)
                f.host.channelStatus.value = shown
                f.host.skipFailedTitle(shown)
                if (single) {
                    f.host.skipFailedTitle(shown)
                    runCurrent()
                    val sent = f.transport.mutations.single { it.commandKind == "next_item" }
                    // A transient 503 can redeliver this command. A second tap
                    // must never create a second operation, even for a retry.
                    advanceTimeBy(7_001); runCurrent()
                    val deliveries = f.transport.mutations.filter { it.commandKind == "next_item" }
                    assertTrue(deliveries.size > 1)
                    assertTrue(deliveries.all { it.operationId == sent.operationId && it.body == sent.body })
                    val request = channelJson.decodeFromString<PersonalCommandRequest>(sent.body)
                    assertEquals(PersonalCommand.NextItem(wrapped, observation = null), request.command)
                    assertFalse(f.kinds().contains("skip_turn"))
                    continue
                }
                runCurrent()
                assertEquals(before, f.transport.mutations.size)
                val skipped = backgroundScope.async { f.binding.skipCurrent() }; runCurrent(); advanceTimeBy(7_001); runCurrent()
                assertTrue(skipped.await() is ApiResult.HttpError)
                val skip = if (personal) f.transport.mutations.first { it.commandKind == "skip_turn" } else f.transport.mutations.filter { it.commandKind == "advance" }[1]
                val sentTicket = if (personal) (channelJson.decodeFromString<PersonalCommandRequest>(skip.body).command as PersonalCommand.SkipTurn).ticket.ticket else (channelJson.decodeFromString<FiniteCommandRequest>(skip.body).command as FiniteCommand.Advance).ticket
                assertEquals(newTicket, sentTicket)
                f.host.finish(); runCurrent(); assertTrue(f.kinds().contains("exit")); assertNull(f.host.activeRoute)
            } finally { f.close() }
        }
    }

    @Test fun cancellationCleanupWaitsForOriginalHttpAndAcknowledgedExitAndReusesBothOperations() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            val loadReply = CompletableDeferred<Unit>(); val exitReply = CompletableDeferred<Unit>()
            f.transport.answer = { mutation ->
                if (mutation.commandKind == "resume") loadReply.await()
                if (mutation.commandKind == "exit") exitReply.await()
                f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume")
            }
            val loaded = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) }; runCurrent()
            val cleanup = backgroundScope.async { f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE) }; runCurrent()
            assertFalse(cleanup.isCompleted); assertFalse(f.kinds().contains("exit"))
            loadReply.complete(Unit); runCurrent()
            assertTrue(loaded.await() is ApiResult.HttpError); assertFalse(cleanup.isCompleted)
            assertEquals(1, f.kinds().count { it == "exit" }); assertEquals(0, f.preparations)
            exitReply.complete(Unit); runCurrent()
            assertEquals(ApiResult.Success(ChannelCancellationDisposition.Released), cleanup.await())
            val count = f.transport.mutations.size
            assertEquals(ApiResult.Success(ChannelCancellationDisposition.Released), f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE))
            assertEquals(count, f.transport.mutations.size); assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
        } finally { f.close() }
    }

    @Test fun unknownCancelledResumeCannotBeCalledExitedFromAnUnchangedRead() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            f.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
            assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) is ApiResult.HttpError)
            assertTrue(f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE) is ApiResult.NetworkError)
            assertEquals(1, f.transport.mutations.map { it.operationId }.distinct().size)
            assertEquals(1, f.transport.mutations.map { it.body }.distinct().size)
            assertFalse(f.kinds().contains("exit")); assertNotNull(f.binding.controller.admittedState().pending)
        } finally { f.close() }
    }

    @Test fun cleanupOfCommittedRemoteResumePreservesANewerExplicitLocalChannelTicket() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            f.transport.answer = { mutation ->
                val result = (f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume") as ChannelResult.Success).value as ChannelMutationValue.Command
                if (mutation.commandKind == "resume") {
                    val session = (result.value.session as ChannelSessionDocument.Personal).session
                    val ticket = session.ticket!!.copy(ticket = session.ticket!!.ticket.copy(directive_id = mutation.operationId))
                    ChannelResult.Success(result.copy(value = result.value.copy(session = ChannelSessionDocument.Personal(session.copy(ticket = ticket)), directive = ChannelDirective.Personal(ticket))))
                } else ChannelResult.Success(result)
            }
            assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) is ApiResult.Success); runCurrent()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            val newer = f.host.context; val newerLaunch = f.host.launchId
            assertEquals(ApiResult.Success(ChannelCancellationDisposition.Superseded), f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE)); runCurrent()
            assertFalse(f.kinds().contains("exit")); assertSame(newer, f.host.context); assertEquals(newerLaunch, f.host.launchId)
        } finally { f.close() }
    }

    @Test fun cleanupReadbackCannotExitANewerOwnerInstalledWhileThatReadWasHeld() = runTest(dispatcher) {
        var block = false; val read = CompletableDeferred<Unit>(); val entered = CompletableDeferred<Unit>()
        val f = Fixture(this, transportPort = { delegate -> object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
                if (block) { entered.complete(Unit); read.await() }
                return delegate.mode(binding, negotiation)
            }
        } })
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            var resumes = 0
            f.transport.answer = { mutation ->
                val result = (f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume") as ChannelResult.Success).value as ChannelMutationValue.Command
                if (mutation.commandKind == "resume") {
                    val session = (result.value.session as ChannelSessionDocument.Personal).session
                    val generation = if (++resumes == 1) 3L else 4L
                    val ticket = session.ticket!!.copy(ticket = session.ticket!!.ticket.copy(directive_id = mutation.operationId, server_generation = generation))
                    ChannelResult.Success(result.copy(value = result.value.copy(mode = result.value.mode.copy(generation = generation),
                        session = ChannelSessionDocument.Personal(session.copy(ticket = ticket)), directive = ChannelDirective.Personal(ticket))))
                } else ChannelResult.Success(result)
            }
            assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) is ApiResult.Success); runCurrent()
            val old = (f.host.context as ChannelExecutionContext).channel as ChannelPlaybackContext.Personal
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Checkpoint(PersonalObservation(old.ticket, 7, 1, 701, 1000)))); runCurrent()
            block = true
            val cleanup = backgroundScope.async { f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE) }; runCurrent()
            assertTrue(entered.isCompleted); assertFalse(cleanup.isCompleted)
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            val newer = f.host.context; val launch = f.host.launchId
            read.complete(Unit); runCurrent()
            assertEquals(ApiResult.Success(ChannelCancellationDisposition.Superseded), cleanup.await())
            assertFalse(f.kinds().contains("exit")); assertSame(newer, f.host.context); assertEquals(launch, f.host.launchId)
        } finally { f.close() }
    }

    @Test fun cancellationSurvivesMoreThan64CompletedOperationsWithHeldHttpOrMetadataAndCleanup() = runTest(dispatcher) {
        for (holdHttp in listOf(false, true)) {
            val f = Fixture(this)
            try {
                val metadata = CompletableDeferred<Unit>(); val http = CompletableDeferred<Unit>(); val exit = CompletableDeferred<Unit>()
                f.routeReady = holdHttp
                f.resolveColdRoute = { withContext(NonCancellable) { metadata.await() }; f.routeReady = true; true }
                f.binding.controller.bind(channelBinding()); runCurrent()
                f.transport.answer = { mutation ->
                    if (holdHttp && mutation.commandKind == "resume") http.await()
                    if (mutation.commandKind == "exit") exit.await()
                    f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume")
                }
                val original = backgroundScope.async { f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) }; runCurrent()
                if (!holdHttp) assertTrue(original.await() is ApiResult.Success) else assertFalse(original.isCompleted)
                f.binding.cancelRemoteCommand(CH_OPERATION); runCurrent(); assertEquals(0, f.preparations)
                repeat(70) {
                    val id = java.util.UUID.randomUUID().toString()
                    assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, id) is ApiResult.HttpError)
                    f.binding.cancelRemoteCommand(id)
                }
                if (holdHttp) http.complete(Unit) else metadata.complete(Unit)
                runCurrent()
                if (holdHttp) assertTrue(original.await() is ApiResult.HttpError)
                assertEquals(0, f.preparations); assertNull(f.host.activeRoute)
                assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) is ApiResult.HttpError)
                assertEquals(1, f.kinds().count { it == "resume" })
                exit.complete(Unit); runCurrent()
                assertEquals(ApiResult.Success(ChannelCancellationDisposition.Released), f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE))
            } finally { f.close() }
        }
    }

    @Test fun oldExitReadCannotDeleteANewerSendingResumeOrItsWaiter() = runTest(dispatcher) {
        var block = false; val read = CompletableDeferred<Unit>(); val post = CompletableDeferred<Unit>(); val entered = CompletableDeferred<Unit>()
        val f = Fixture(this, transportPort = { delegate -> object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
                if (block) { entered.complete(Unit); read.await() }
                return delegate.mode(binding, negotiation)
            }
        } })
        try {
            f.start(); runCurrent(); block = true
            val oldExit = backgroundScope.async { f.binding.exitChannel(CH_CHANNEL, CH_SOURCE) }; runCurrent(); assertTrue(entered.isCompleted)
            f.transport.answer = { mutation -> if (mutation.commandKind == "resume") post.await(); f.transport.acknowledge(mutation, directive = mutation.commandKind == "resume") }
            val newId = java.util.UUID.randomUUID().toString()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL), commandId = newId)); runCurrent()
            val pending = f.binding.controller.admittedState().pending!!; val body = pending.mutation.body
            val waiter = backgroundScope.async { f.binding.controller.settlement.first { it?.operationId == newId } }; runCurrent()
            read.complete(Unit); runCurrent()
            assertTrue(oldExit.await() is ApiResult.HttpError); assertFalse(waiter.isCompleted)
            assertTrue(f.binding.controller.admittedState().sending)
            assertEquals(body, f.binding.controller.admittedState().pending!!.mutation.body); assertEquals(pending.copy(hadUncertainDelivery = true), f.store.records.values.single())
            assertFalse(f.kinds().contains("exit"))
            post.complete(Unit); runCurrent()
            assertEquals(newId, waiter.await()!!.operationId); assertNull(f.binding.controller.admittedState().pending)
        } finally { f.close() }
    }

    @Test fun bindingReplacementDuringExitReadPreservesTheNewScopeJournal() = runTest(dispatcher) {
        var block = false; val read = CompletableDeferred<Unit>(); val post = CompletableDeferred<Unit>()
        val f = Fixture(this, transportPort = { delegate -> object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
                if (block && ChannelJournalScope.from(binding) == ChannelJournalScope.from(channelBinding())) read.await()
                return delegate.mode(binding, negotiation)
            }
        } })
        try {
            f.start(); runCurrent(); block = true
            val oldExit = backgroundScope.async { f.binding.exitChannel(CH_CHANNEL, CH_SOURCE) }; runCurrent()
            val next = channelBinding(login = "replacement")
            f.binding.controller.bind(next); runCurrent(); f.binding.controller.open(CH_CHANNEL); runCurrent()
            f.transport.answer = { mutation -> post.await(); f.transport.acknowledge(mutation, directive = true) }
            val id = java.util.UUID.randomUUID().toString()
            assertTrue(f.binding.controller.personal(next, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL), commandId = id)); runCurrent()
            val pending = f.binding.controller.admittedState().pending!!
            read.complete(Unit); runCurrent()
            assertTrue(oldExit.await() is ApiResult.HttpError); assertEquals(pending, f.binding.controller.admittedState().pending)
            assertEquals(pending.copy(hadUncertainDelivery = true), f.store.records.getValue(ChannelJournalScope.from(next)))
            post.complete(Unit); runCurrent(); assertEquals(id, f.binding.controller.settlement.value!!.operationId)
        } finally { f.close() }
    }

    @Test fun unknownOldResumeCannotExitANewerAcknowledgedOwnerWhoseColdPreparationIsHeld() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            f.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
            assertTrue(f.binding.resumeChannel(CH_CHANNEL, true, false, CH_OPERATION) is ApiResult.HttpError)
            assertTrue(f.binding.controller.discardAndReload()); runCurrent()
            val metadata = CompletableDeferred<Unit>(); f.routeReady = false
            f.resolveColdRoute = { metadata.await(); f.routeReady = true; true }
            f.transport.answer = { mutation ->
                val result = (f.transport.acknowledge(mutation, directive = true) as ChannelResult.Success).value as ChannelMutationValue.Command
                val session = (result.value.session as ChannelSessionDocument.Personal).session
                val ticket = session.ticket!!.copy(ticket = session.ticket!!.ticket.copy(directive_id = mutation.operationId, server_generation = 4))
                ChannelResult.Success(result.copy(value = result.value.copy(mode = result.value.mode.copy(generation = 4), session = ChannelSessionDocument.Personal(session.copy(ticket = ticket)), directive = ChannelDirective.Personal(ticket))))
            }
            val id = java.util.UUID.randomUUID().toString()
            assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL), commandId = id)); runCurrent()
            assertNull(f.host.context); assertEquals(0, f.preparations)
            assertEquals(ApiResult.Success(ChannelCancellationDisposition.Superseded), f.binding.cancelAndExitChannel(CH_CHANNEL, CH_OPERATION, CH_SOURCE))
            assertFalse(f.kinds().contains("exit"))
            metadata.complete(Unit); runCurrent()
            assertEquals(1, f.preparations)
            assertEquals(id, ((f.host.context as ChannelExecutionContext).channel as ChannelPlaybackContext.Personal).ticket.ticket.directive_id)
        } finally { f.close() }
    }

    @Test fun receiversNeverSeeAQueueBoundaryOrAFalseFinalSampleForAShortChannelEnd() = runTest(dispatcher) {
        for (personal in listOf(false, true)) {
            var clock = 596_000L
            val f = Fixture(this, native = terminalControlNative(endedAt = { clock }, duration = 600_000L),
                transportPort = { playbackTransport(personal, it) })
            try {
                f.duration = 600_000
                f.position = clock
                f.binding.controller.bind(channelBinding()); runCurrent()
                f.binding.controller.open(CH_CHANNEL); runCurrent()
                assertTrue(if (personal) f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                    else f.binding.controller.finite(channelBinding(), CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
                runCurrent()
                // A confirmed read can win the race with onPlaybackStateChanged.
                val first = f.host.captureNativePlaybackFacts(confirmed = true)
                assertEquals(RuntimeState.Failed, first.state)
                assertEquals(clock, first.position?.positionMs)
                f.events.ended(); runCurrent()
                clock = f.duration
                assertEquals(RuntimeState.Failed, f.host.captureNativePlaybackFacts().state)
                val later = f.host.captureNativePlaybackFacts(confirmed = true)
                assertEquals(first.position, later.position)
                assertEquals(first.generation, later.generation)
                assertEquals(listOf("resume"), f.kinds())

                f.host.retry(f.host.launchId); runCurrent()
                clock = 599_965
                val genuine = f.host.captureNativePlaybackFacts(confirmed = true)
                assertTrue(genuine.generation > first.generation)
                assertEquals(RuntimeState.Ended, genuine.state)
                assertEquals(clock, genuine.position?.positionMs)
            } finally { f.close() }
        }
    }

    @Test fun interruptedExitStopsWhenAnotherLoginOwnsTheControllerDuringDelivery() = runTest(dispatcher) {
        for (hold in listOf("checkpoint", "load_failed")) {
            val waiting = CompletableDeferred<Unit>()
            val f = Fixture(this, transportPort = { delegate ->
                playbackTransport(true, delegate) { mutation ->
                    if (mutation.commandKind == hold) waiting.await()
                    null
                }
            })
            try {
                f.duration = 600_000
                f.position = 596_000
                f.start(); runCurrent()
                f.events.ended(); runCurrent()
                f.host.finish(); runCurrent()
                assertEquals(hold, f.kinds().last())
                val sent = f.transport.mutations.toList()
                val replacement = channelBinding(login = "new-owner")
                f.binding.controller.bind(replacement); runCurrent()
                waiting.complete(Unit); runCurrent()
                advanceTimeBy(60_000); runCurrent()
                assertEquals(replacement, f.binding.controller.admittedState().binding)
                assertEquals(sent, f.transport.mutations)
                assertNull(f.binding.controller.admittedState().pending)
                assertEquals(1, f.preparations)
            } finally { f.close() }
        }
    }

    @Test fun exitingAfterAShortEndPreservesTheLastFrameAndNeverAdvances() = runTest(dispatcher) {
        val f = Fixture(this, transportPort = { playbackTransport(true, it) })
        try {
            f.position = 596_000
            f.duration = 600_000
            f.start(); runCurrent()
            f.events.ended(); runCurrent()
            assertTrue(f.host.state.value is PlaybackPlayerState.Error)
            assertEquals(listOf("resume"), f.kinds())
            // A second notification and a player that snaps to its duration
            // on release must not turn the original failure into EOF.
            f.position = f.duration
            f.events.ended(); runCurrent()
            f.host.finish(); runCurrent()
            assertEquals(listOf("resume", "checkpoint", "load_failed", "exit"), f.kinds())
            val commands = f.transport.mutations.map { channelJson.decodeFromString<PersonalCommandRequest>(it.body).command }
            val last = (commands[1] as PersonalCommand.Checkpoint).observation
            assertEquals(596_000L, last.position_ms)
            assertEquals(600_000L, last.duration_ms)
            assertEquals(last.ticket, (commands[2] as PersonalCommand.LoadFailed).ticket)
            assertNull((commands[3] as PersonalCommand.Exit).observation)
            assertNull(f.binding.controller.admittedState().mode?.active_channel_id)
            assertNull(f.binding.controller.admittedState().pending)
            assertNull(f.host.activeRoute)
            assertEquals(1, f.preparations)
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }

    @Test fun exitingAfterAShortEndDoesNotBypassAnUnconfirmedFailureReceipt() = runTest(dispatcher) {
        val f = Fixture(this, transportPort = { delegate ->
            playbackTransport(true, delegate) { mutation ->
                if (mutation.commandKind == "load_failed") ChannelResult.Failure(
                    ChannelFailure("channel_request_uncertain", 503, ChannelDelivery.Uncertain, mutation.operationId))
                else null
            }
        })
        try {
            f.duration = 600_000
            f.position = 596_000
            f.start(); runCurrent()
            f.events.ended(); runCurrent()
            f.host.finish(); runCurrent()
            advanceTimeBy(60_000); runCurrent()
            val pending = requireNotNull(f.binding.controller.admittedState().pending).mutation
            assertEquals("load_failed", pending.commandKind)
            assertEquals(listOf("resume", "checkpoint", "load_failed"), f.kinds().distinct())
            assertTrue(f.transport.mutations.drop(2).all { it.operationId == pending.operationId && it.body == pending.body })
            assertEquals(1, f.preparations)
            assertEquals(0, f.ordinary)
        } finally { f.close() }
    }

    @Test fun exitingAfterAShortEndAndSuccessfulRetryUsesTheNewPositionNormally() = runTest(dispatcher) {
        val f = Fixture(this, transportPort = { playbackTransport(true, it) })
        try {
            f.duration = 600_000
            f.position = 596_000
            f.start(); runCurrent()
            f.events.ended(); runCurrent()
            f.host.retry(f.host.launchId); runCurrent()
            f.position = 597_000
            f.events.activity(); runCurrent()
            f.host.finish(); runCurrent()
            assertEquals(listOf("resume", "checkpoint", "exit"), f.kinds())
            val request = channelJson.decodeFromString<PersonalCommandRequest>(f.transport.mutations.last().body)
            assertEquals(597_000L, (request.command as PersonalCommand.Exit).observation?.position_ms)
            assertEquals(2, f.preparations)
            assertEquals(0, f.ordinary)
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

    /**
     * A channel that plays from a server which is away for as long as [down] says, and [noticedMs] after the question at the
     * soonest. Every wait takes simulated time.
     */
    private fun TestScope.playingWhile(native: androidx.media3.common.Player? = null, noticedMs: Long = 0, down: () -> Boolean): Fixture {
        val f = Fixture(this, StandardTestDispatcher(testScheduler), native = native, transportPort = { fake ->
            // The gateway in front of the server answers in its place.
            val server = playbackTransport(true, fake, advanceAtEof = true) {
                if (!down()) null else {
                    delay(noticedMs)
                    ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", 502, ChannelDelivery.Uncertain, it.operationId))
                }
            }
            object : ChannelTransport by server {
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) =
                    if (down()) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.ReadOnly))
                    else server.mode(binding, negotiation)
            }
        })
        f.binding.controller.bind(channelBinding()); runCurrent()
        f.binding.controller.open(CH_CHANNEL); runCurrent()
        assertTrue(f.binding.controller.personal(channelBinding(), CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        assertEquals(1, f.preparations)
        return f
    }

    @Test fun anItemThatEndsWhileTheServerRestartsIsFollowedByTheNextOne() = runTest(dispatcher) {
        var down = false
        val f = playingWhile { down }
        try {
            down = true
            f.position = f.duration
            f.events.ended(); runCurrent(); advanceTimeBy(60_000); runCurrent()
            assertTrue("the ended picture stays", f.host.context is ChannelExecutionContext)
            assertTrue(f.host.awaitsServer.value)
            assertNull(f.host.channelStatus.value?.problem)
            assertEquals(1, f.preparations)
            down = false; advanceTimeBy(5_001); runCurrent()
            assertEquals(2, f.preparations)
            assertFalse(f.host.awaitsServer.value)
            val end = f.transport.mutations.filter { it.commandKind == "complete_item" }.map { it.operationId }.distinct().single()
            assertEquals(end, ((f.host.context as ChannelExecutionContext).channel as ChannelPlaybackContext.Personal).ticket.viewing_binding.viewing_id)
        } finally { f.close() }
    }

    /** The last place was just on its way, over a connection that takes long to notice. The end comes only after it. */
    @Test fun anEndBehindAPlaceThatNobodyAnswersIsFollowedByTheNextItemToo() = runTest(dispatcher) {
        var down = false
        val f = playingWhile(noticedMs = 30_000) { down }
        try {
            down = true; advanceTimeBy(10_001); runCurrent()
            assertEquals(listOf("resume", "checkpoint"), f.kinds())
            f.position = f.duration
            f.events.ended(); runCurrent(); advanceTimeBy(29_000); runCurrent()
            assertEquals(listOf("resume", "checkpoint"), f.kinds())
            assertTrue("the ended picture stays", f.host.context is ChannelExecutionContext)
            advanceTimeBy(40_000); runCurrent()
            assertTrue(f.host.context is ChannelExecutionContext)
            assertTrue(f.host.awaitsServer.value)
            assertEquals("complete_item", f.kinds().last())
            down = false; advanceTimeBy(35_001); runCurrent()
            assertEquals(2, f.preparations)
            assertFalse(f.host.awaitsServer.value)
        } finally { f.close() }
    }

    @Test fun anItemThatEndsLeavesTheScreenOnceTheServerStaysAway() = runTest(dispatcher) {
        var down = false
        val f = playingWhile { down }
        try {
            down = true
            f.position = f.duration
            f.events.ended(); runCurrent(); advanceTimeBy(115_000); runCurrent()
            assertTrue(f.host.context is ChannelExecutionContext)
            advanceTimeBy(20_000); runCurrent()
            assertNull(f.host.activeRoute)
            assertFalse(f.host.awaitsServer.value)
            assertNotNull("it can still be sent by hand", f.binding.controller.admittedState().pending)
            assertEquals(1, f.preparations)
        } finally { f.close() }
    }

    /** Nothing plays between two items, so Pause and Play are about the one that comes. */
    @Test fun aPauseBetweenTwoItemsHoldsTheNextOne() = runTest(dispatcher) {
        for (last in listOf("Pause", "no headphones", "Play again")) {
            var down = false
            val wanted = java.util.concurrent.atomic.AtomicBoolean(true)
            val f = playingWhile(terminalControlNative(wanted = wanted)) { down }
            try {
                down = true
                f.position = f.duration
                f.events.ended(); runCurrent(); advanceTimeBy(20_000); runCurrent()
                if (last == "no headphones") { wanted.set(false); f.events.systemPaused() } // the player has stopped by itself
                else assertTrue(last, f.host.dispatchControl(PlaybackControl.SetPlaying(false)))
                if (last == "Play again") assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true)))
                runCurrent()
                assertTrue("the ended picture stays", f.host.context is ChannelExecutionContext)
                assertTrue(f.host.awaitsServer.value)
                down = false; advanceTimeBy(5_001); runCurrent()
                assertEquals(last, 2, f.preparations)
                assertEquals(last, last == "Play again", f.preparedStates.last().playWhenReady)
                assertEquals("the server hears of the end only", setOf("resume", "complete_item"), f.kinds().toSet())
            } finally { f.close() }
        }
    }

    /** Next stops what plays until the server answers. By then the viewer may want silence, or not any more. */
    @Test fun aNextThatWaitsBeginsAsItWasLastWanted() = runTest(dispatcher) {
        for (last in listOf("nothing", "Pause", "no headphones", "Play again")) {
            var down = false
            val wanted = java.util.concurrent.atomic.AtomicBoolean(true)
            val f = playingWhile(terminalControlNative(wanted = wanted)) { down }
            try {
                f.host.hush() // Before that somebody had wanted silence, and then Next.
                down = true
                val playing = (f.host.context as ChannelExecutionContext).channel
                val next = async { f.binding.nextTurn(playing) }; runCurrent(); advanceTimeBy(20_000); runCurrent()
                assertFalse(next.isCompleted)
                assertFalse("what plays stands still for it", wanted.get())
                assertTrue(f.host.awaitsServer.value)
                // The player stands still already, so only the host hears of the headphones.
                if (last == "no headphones") f.host.hush()
                else if (last != "nothing") assertTrue(last, f.host.dispatchControl(PlaybackControl.SetPlaying(false)))
                if (last == "Play again") assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(true)))
                runCurrent()
                down = false; advanceTimeBy(5_001); runCurrent()
                assertTrue(next.await() is ApiResult.Success)
                assertEquals(last, 2, f.preparations)
                assertEquals(last, last == "nothing" || last == "Play again", f.preparedStates.last().playWhenReady)
                assertNull(last, f.host.channelStatus.value?.problem)
                assertEquals("the server hears of Next only", setOf("resume", "skip_turn"), f.kinds().toSet())
            } finally { f.close() }
        }
    }

    /** The server has answered, and the next item still has to be looked up. Headphones can come off then as well. */
    @Test fun anItemThatIsStillLookedUpBeginsAsItWasLastWanted() = runTest(dispatcher) {
        for (gone in listOf(false, true)) {
            val f = playingWhile { false }
            try {
                val details = CompletableDeferred<Unit>()
                f.routeReady = false
                f.resolveColdRoute = { details.await(); f.routeReady = true; true }
                f.position = f.duration
                f.events.ended(); runCurrent()
                assertEquals("resume, complete_item", f.kinds().joinToString())
                assertEquals(1, f.preparations)
                if (gone) f.host.hush()
                details.complete(Unit); runCurrent()
                assertEquals(2, f.preparations)
                assertEquals(!gone, f.preparedStates.last().playWhenReady)
            } finally { f.close() }
        }
    }

    /** The server answers once something wakes the device. Nobody sits in front of it any more, so no sound begins. */
    @Test fun whatFollowsAfterTheDeviceSleptBeginsPaused() = runTest(dispatcher) {
        for (slept in listOf(0L, 3_600_000L)) {
            var down = false
            val f = playingWhile { down }
            try {
                down = true
                f.position = f.duration
                f.events.ended(); runCurrent(); advanceTimeBy(20_000); runCurrent()
                f.slept = slept
                down = false; advanceTimeBy(5_001); runCurrent()
                assertEquals(2, f.preparations)
                assertEquals(slept == 0L, f.preparedStates.last().playWhenReady)
            } finally { f.close() }
        }
    }

    /** Somebody may have gone by then, so the server's return begins nothing. Retry does, and aloud: they just asked for it. */
    @Test fun aNextThatWasGivenUpBeginsOnceSomebodyAsksAgain() = runTest(dispatcher) {
        var down = false
        val f = playingWhile(terminalControlNative(wanted = java.util.concurrent.atomic.AtomicBoolean(true))) { down }
        try {
            down = true
            val playing = (f.host.context as ChannelExecutionContext).channel
            val next = async { f.binding.nextTurn(playing) }; runCurrent(); advanceTimeBy(125_000); runCurrent()
            assertFalse(next.await() is ApiResult.Success)
            f.host.hush()
            down = false; f.binding.controller.restored(); runCurrent(); advanceTimeBy(5_001); runCurrent()
            assertEquals(1, f.preparations)
            val shown = requireNotNull(f.host.channelStatus.value)
            assertNotNull(shown.problem)
            f.host.retryChannel(shown); runCurrent()
            assertEquals(2, f.preparations)
            assertTrue(f.preparedStates.last().playWhenReady)
            assertNull(f.host.channelStatus.value?.problem)
        } finally { f.close() }
    }

    /** Somebody leaves while the server is away. It hears of that, and of the last place, once it is back. */
    @Test fun aChannelLeftDuringARestartIsClosedOnceTheServerIsBack() = runTest(dispatcher) {
        var down = false
        val f = playingWhile { down }
        try {
            down = true; f.position = 800
            f.host.finish(); runCurrent(); advanceTimeBy(60_000); runCurrent()
            assertNull(f.host.context)
            assertFalse(f.kinds().contains("exit"))
            assertFalse("nothing here waits to play", f.host.awaitsServer.value)
            down = false; advanceTimeBy(5_001); runCurrent()
            assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
            val exits = f.transport.mutations.filter { it.commandKind == "exit" }
            val exit = channelJson.decodeFromString<PersonalCommandRequest>(exits.single().body).command as PersonalCommand.Exit
            assertEquals(800L, exit.observation?.position_ms)
            advanceTimeBy(60_000); runCurrent()
            assertEquals(1, f.kinds().count { it == "exit" })
        } finally { f.close() }
    }

    /** Films and episodes on the same screen. [begun] hears of each one that is about to begin, and nothing more comes of it. */
    private fun TestScope.titles(f: Fixture, begun: () -> Unit): AndroidOrdinaryPlaybackRoot {
        val content = channelBinding()
        val endpoint = rxEndpoint().copy(serverOrigin = content.origin, serverId = WireUuid(content.route.identity.serverId),
            accountId = WireUuid(content.route.identity.accountId), clientDeviceId = WireUuid(content.deviceId))
        val device = AuthenticatedDeviceIdentity(content.origin, endpoint.accountId.value, "login", content.route.sessionKey,
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
        val authority = OrdinaryRootAuthority(device, content, OrdinaryHttpBinding(endpoint, { true }) { error("Nothing is sent") }, endpoint)
        return AndroidOrdinaryPlaybackRoot(f.host, f.binding.controller, f.owner, f.changes,
            OrdinaryViewingFileStore({ begun(); error("Nothing is kept") }, StandardTestDispatcher(testScheduler)),
            okhttp3.OkHttpClient(), { authority }, { true }, { _, _, _ -> true }, { _, _, _ -> error("Nothing is prepared") }, {},
            { PlaybackAdmission.Ready(Unit) })
    }
    private fun film(id: Int) = PlaybackRouteContract(rxId(id).value, rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")

    /** The server hears of the channel's end first. While it is away, both wait for it. */
    @Test fun aFilmChosenInAChannelBeginsOnceTheServerIsBack() = runTest(dispatcher) {
        for (back in listOf(true, false)) {
            var down = false; var begun = 0
            val f = playingWhile { down }
            try {
                val titles = titles(f) { begun++ }
                val heard = mutableListOf<OrdinaryLaunchResult>()
                down = true
                assertTrue(titles.request(film(221), callerCurrent = { true }) { heard += it })
                runCurrent(); assertNull("the channel has left the screen", f.host.context)
                advanceTimeBy(2_900); runCurrent()
                assertFalse("an answer may take this long", f.host.awaitsServer.value)
                assertFalse(titles.request(film(222), callerCurrent = { true }) { fail("The first one is about to begin") })
                advanceTimeBy(57_000); runCurrent()
                assertTrue(f.host.awaitsServer.value)
                if (back) {
                    down = false; advanceTimeBy(5_001); runCurrent()
                    assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
                    assertEquals(1, f.kinds().count { it == "exit" })
                } else {
                    advanceTimeBy(60_000); runCurrent(); assertTrue(heard.isEmpty())
                    advanceTimeBy(1_200); runCurrent()
                    assertEquals(listOf(OrdinaryLaunchResult.Unavailable(admission = AdmissionFailure.ChannelExitUnconfirmed)), heard)
                }
                assertEquals(if (back) 1 else 0, begun)
                assertFalse(f.host.awaitsServer.value)
            } finally { f.close() }
        }
    }

    /** Nobody is shown that a film waits which they do not want any more. The channel closes all the same. */
    @Test fun aFilmThatNobodyWantsAnyMoreWaitsNoLongerForTheChannelToClose() = runTest(dispatcher) {
        var down = false; var begun = 0; var wanted = true
        val f = playingWhile { down }
        try {
            val titles = titles(f) { begun++ }
            down = true
            assertTrue(titles.request(film(221), callerCurrent = { wanted }) { fail("Nobody is there to hear it") })
            runCurrent(); advanceTimeBy(10_000); runCurrent()
            assertTrue(f.host.awaitsServer.value)
            wanted = false; advanceTimeBy(1_001); runCurrent()
            assertFalse(f.host.awaitsServer.value)
            down = false; advanceTimeBy(5_001); runCurrent()
            assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
            assertEquals(0, begun)
        } finally { f.close() }
    }

    /** As with any other start that waits: the last choice counts. */
    @Test fun anotherChoiceReplacesTheFilmThatWaitsForTheChannelToClose() = runTest(dispatcher) {
        var down = false; var begun = 0
        val f = playingWhile { down }
        try {
            val titles = titles(f) { begun++ }
            down = true
            assertTrue(titles.request(film(221), callerCurrent = { true }) { fail("Nobody waits for this one any more") })
            runCurrent(); advanceTimeBy(10_000); runCurrent()
            assertTrue(f.host.awaitsServer.value); assertEquals(0, begun)
            val heard = mutableListOf<OrdinaryLaunchResult>()
            assertTrue(titles.request(film(222), callerCurrent = { true }) { heard += it })
            runCurrent()
            assertEquals(1, begun); assertEquals(1, heard.size)
            assertFalse(f.host.awaitsServer.value)
            down = false; advanceTimeBy(5_001); runCurrent()
            assertEquals("the server hears of the channel's end all the same", 1, f.kinds().count { it == "exit" })
            assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
            assertEquals(1, begun)
        } finally { f.close() }
    }

    /** A place that could not be saved leads to a read that fails as well. The picture goes on, so nothing is said. */
    @Test fun whatPlaysOnThroughARestartReportsNoProblem() = runTest(dispatcher) {
        var down = false
        val f = playingWhile { down }
        try {
            down = true; advanceTimeBy(10_001); runCurrent()
            assertTrue("the board could not be read", f.binding.controller.admittedState().failure!!.isAbsence)
            assertNull(f.host.channelStatus.value?.problem)
            assertFalse(f.host.awaitsServer.value)
            down = false; f.binding.controller.restored(); runCurrent()
            assertNull(f.binding.controller.admittedState().failure)
            assertNull(f.host.channelStatus.value?.problem)
            assertEquals(1, f.preparations)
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
