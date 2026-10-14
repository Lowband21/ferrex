@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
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
class ChannelReceiverSourceBindingTest {
    @Test fun finiteEofDelegatesTheOriginalSdkAdvanceOnceOnlyAfterItsFirstNormalDecision() = exercise(false)
    @Test fun personalEofForcesCanonicalSdkClosureBeforeTheUncachedQueuedTargetCanEnqueue() = exercise(true)

    private fun exercise(personal: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "channel-source-")
        val server = MockWebServer().also { it.start() }
        val queues = mutableListOf<ExoPlayer>()
        val changes = MutableStateFlow(0)
        var nativeState = Player.STATE_IDLE; var loads = 0; var contentLookups = 0; var sourceCommits = 0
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
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) {
                    if (loads > 0) assertEquals(if (personal) 60000L else 700L, playback.startPositionMs)
                    loads++; nativeState = Player.STATE_READY; events.changed()
                }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        val binding = channelBinding(server.url("/").toString().trimEnd('/'))
        val endpoint = ReceiverEndpointIdentity(binding.origin, WireUuid(binding.route.identity.serverId), WireUuid(binding.route.identity.accountId),
            rxId(3), WireUuid(binding.deviceId), rxId(6), rxId(7))
        val executionScope = ReceiverExecutionScope(endpoint, rxId(8), 4)
        val route = PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source")
        val delegate = FakeChannelTransport()
        fun finiteSession(ticket: FinitePlaybackTicket = finiteTicket(), revision: Long = 7) = FiniteChannelSession(CH_SESSION, CH_CHANNEL, revision,
            ChannelLineup(CH_TURN, 1, "hash", listOf(FiniteEntry(CH_OCCURRENCE, ticket.media_id, "Fixture", 100000, 700, ticket.media_id))),
            0, true, 700, 100000, FiniteSessionStatus.Playing, ticket)
        var facts = ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(if (personal)
            ChannelSessionDocument.Personal(personalSession(binding, revision = 7)) else ChannelSessionDocument.Finite(finiteSession())))
        val transport = object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(facts)
        }
        val memory = MemoryChannelStore()
        val forced = mutableListOf<ChannelPendingRecord>()
        var canonicalForces = 0
        var captureForces = 0
        val pendingStore = object : ChannelPendingStore by memory {
            override suspend fun write(record: ChannelPendingRecord) {
                if (record.source?.phase == ChannelSourcePhase.Captured && ++captureForces == 1 && !personal)
                    throw java.io.IOException("Controlled unconfirmed initial channel source force")
                if (record.source?.phase == ChannelSourcePhase.Canonical && ++canonicalForces == 1 && personal)
                    throw java.io.IOException("Controlled unconfirmed canonical channel source force")
                memory.write(record); forced += record
            }
        }
        val channels = ChannelRuntimeControllerBinding(host, transport, pendingStore, backgroundScope, { true }, changes,
            { 60000 }, { route }, { _, resolved, hint ->
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(resolved, "https://example.test/unused", hint ?: 700, 60))
            }, { _, _, value -> if (value is ChannelMutationValue.Command) facts = ChannelModeResponse(value.value.mode, listOfNotNull(value.value.session)) }, {}, {}, { 100 })
        var firstNormalReturned = false
        delegate.answer = { mutation ->
            val command = channelJson.parseToJsonElement(mutation.body).jsonObject.getValue("command").jsonObject.getValue("kind").jsonPrimitive.content
            if (command != "resume") {
                assertFalse(personal); assertEquals("advance", command); assertTrue(firstNormalReturned)
                assertEquals(ChannelSourcePhase.NormalDelegated, memory.records.values.single().source!!.phase)
            }
            val revision = if (command == "resume") 8L else 9L
            val generation = if (command == "resume") 3L else 4L
            val ticket = finiteTicket().copy(directive_id = if (command == "resume") CH_OPERATION else CH_SOURCE, server_generation = generation)
            val session = if (personal) ChannelSessionDocument.Personal(personalSession(binding, revision = revision))
                else ChannelSessionDocument.Finite(finiteSession(ticket, revision))
            ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(revision, CH_CHANNEL, CH_DEVICE, generation), session,
                if (personal) ChannelDirective.Personal(personalTicket()) else ChannelDirective.Finite(ticket),
                ChannelCommandReceipt(mutation.operationId, revision, revision, false, true))))
        }
        val targetView = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(
            deviceId = endpoint.clientDeviceId, mediaId = MediaId(MediaId.Kind.Movie, rxId(44)))
        val queuedTarget = QueueEntry(rxId(45), rxId(46), StartTarget.OrdinaryMedia(targetView.mediaId, StartIntent.Resume))
        var routeReady = false
        val targetRoute = PlaybackRouteContract("file", targetView.mediaId.id.value, BrowseMediaType.Movie, 0.0, false, "queued")
        val ordinary = OrdinaryPlaybackOwner(host, endpoint, object : OrdinaryViewingTransport {
            override val scope = endpoint
            override fun current() = true
            override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> = error("Issued queued target cannot Begin")
            override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> = error("Channel EOF cannot use the ordinary SDK writer")
        }, OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined), backgroundScope, changes, { true }, { _, _ -> true },
            { issued, hint -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/unused", hint ?: issued.route.initialStartPositionMs, 60)) },
            { 60000 }, {}, {})
        val nativeStore = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined)
        val enrollment = ReceiverEnrollment(1, ReceiverPresence(executionScope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId,
            "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
        lateinit var supervisor: ReceiverAuthoritySupervisor
        lateinit var current: ServiceReceiverSession
        val sessions = mutableListOf<ServiceReceiverSession>()
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, admitted ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, admitted, nativeStore, backgroundScope, { true }, { 100 }, ordinary,
                { media -> targetRoute.takeIf { routeReady && media == targetView.mediaId } }, idleOrdinaryStartAvailable = { true }, channels = channels,
                idleChannelStartAvailable = { true }, endedPredecessor = supervisor.endedSourcePredecessor(scope), prepareOrdinaryTarget = { media ->
                    contentLookups++; assertEquals(targetView.mediaId, media); assertEquals(1, sourceCommits)
                    assertTrue(memory.records.isEmpty()); assertEquals(ChannelSourcePhase.Canonical, forced.last().source!!.phase)
                    val inventory = nativeStore.read(scope)
                    assertTrue(inventory.records.isEmpty()); assertNotNull(inventory.queueBoundaries.single().firstPrepared)
                    assertEquals(0L, inventory.lastDispatchSequence); assertNull(inventory.executorInstanceId); assertEquals(1, loads)
                    routeReady = true; true
                }).also(sessions::add)
            current.executor
        }
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(binding.origin, endpoint.accountId.value, "login", "publication",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), binding.origin, "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(root.resolve("companion").toFile()))
        val paths = mutableListOf<String>()
        var receipt: QueueBoundaryReceipt? = null
        var permit: QueueBoundaryPermit? = null
        lateinit var original: SubmitQueueBoundary
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                synchronized(paths) { paths += request.method + " " + request.path }
                return when {
                    request.path!!.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1,
                        listOf(ContextKind.Ordinary, ContextKind.FiniteChannel, ContextKind.PersonalChannel),
                        listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove), true, true, true, false, 64, 64, 30, 15)))
                    request.path!!.endsWith("/queue") -> response(connectedJson.encodeToJsonElement(QueueSnapshot(1, 7, if (personal) listOf(queuedTarget) else emptyList(), emptyList(),
                        if (personal) ContextKind.PersonalChannel else ContextKind.FiniteChannel, false)))
                    request.path!!.endsWith("/queue/eof") -> {
                        original = connectedJson.decodeFromString(request.body.readUtf8())
                        assertFalse(ContextKind.Ordinary in original.snapshot.capabilities.contexts)
                        assertFalse(ActionKind.PlaySelected in original.snapshot.capabilities.actions)
                        val saved = memory.records.values.single()
                        assertEquals(ChannelSourcePhase.External, saved.source!!.phase)
                        assertEquals(saved.source!!.operationId, original.operationId.value)
                        assertEquals(ChannelSourceAction(saved).identifiedObservationJson, original.eof.toString())
                        val command = original.eof.jsonObject.getValue("request").jsonObject.getValue("command").jsonObject
                        assertEquals(if (personal) "complete_item" else "advance", command.getValue("kind").jsonPrimitive.content)
                        assertEquals("eof", command.getValue("reason").jsonPrimitive.content)
                        assertEquals(48000L, command.getValue("observation").jsonObject.getValue("position_ms").jsonPrimitive.long)
                        assertEquals(0L, original.closedExecutor!!.dispatchBarrier)
                        val first = QueueBoundaryReceipt(1, original.operationId, 1, original.issuedAt, original.expiresAt, original.expected, if (personal) 8 else 7,
                            if (personal) QueueBoundaryChoice.StartEntry(queuedTarget) else QueueBoundaryChoice.AdvanceNormally,
                            if (personal) QueueBoundaryState.Selected else QueueBoundaryState.NormalAdvanceSelected, personal, null, null, null)
                        receipt = first; firstNormalReturned = !personal
                        response(connectedJson.encodeToJsonElement<QueueBoundaryReply>(if (personal) QueueBoundaryReply.AwaitRuntime(first) else QueueBoundaryReply.AdvanceNormally(first)))
                    }
                    request.path!!.endsWith("/enrollment") -> response(connectedJson.encodeToJsonElement(enrollment))
                    request.path!!.endsWith("/prepare") -> {
                        assertTrue(memory.records.isEmpty()); assertEquals(ChannelSourcePhase.Canonical, forced.last().source!!.phase)
                        val body = connectedJson.decodeFromString<PrepareQueueBoundary>(request.body.readUtf8())
                        val authorization = QueueBoundaryPermit(rxId(33), original.operationId, "2026-10-14T12:00:15Z", body.runtime.expected(),
                            com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(targetView, 17, 60000))
                        permit = authorization
                        val next = receipt!!.copy(sequence = 2, state = QueueBoundaryState.LoadAuthorized, executionId = authorization.executionId)
                        receipt = next; response(connectedJson.encodeToJsonElement<QueueBoundaryReply>(QueueBoundaryReply.Prepare(next, authorization)))
                    }
                    request.path!!.endsWith("/observed") -> {
                        val body = connectedJson.decodeFromString<ObservedCommand>(request.body.readUtf8())
                        assertEquals(permit!!.executionId, body.executionId)
                        val next = receipt!!.copy(sequence = 3, state = QueueBoundaryState.Started, observed = body.effect)
                        receipt = next; response(connectedJson.encodeToJsonElement(next))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        try {
            channels.controller.bind(binding); runCurrent()
            assertTrue(if (personal) channels.controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                else channels.controller.finite(binding, CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
            runCurrent(); assertEquals(1, loads)
            supervisor.publish(endpoint); assertTrue(supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, enrollment))); runCurrent()
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            val sourceOwner = ChannelReceiverSourceBinding(endpoint, client, supervisor, { current }, channels,
                CompanionServiceClock.capture(enrollment.serverTime, 100), { 100 }, { sourceCommits++ })
            channels.installReceiverSourceOwner(sourceOwner)
            val refresh = backgroundScope.async { current.refreshPosition() }; runCurrent()
            withContext(Dispatchers.Default) { withTimeout(10000) { refresh.await() } }
            val sourceContext = (host.context as ChannelExecutionContext).channel
            assertTrue(channels.receiverEofAvailable(host.context!!.toReceiverWireContext()))
            nativeState = Player.STATE_ENDED; events.changed(); events.ended(); runCurrent()
            if (!personal) {
                val capturedFailure = channels.sourcePort.sourceRecovery()!!
                assertEquals(ChannelSourcePhase.Captured, capturedFailure.source.phase)
                assertTrue(memory.records.isEmpty()); assertEquals(1, loads)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/queue/eof") } })
                val retry = backgroundScope.async { channels.retryReceiverSource(capturedFailure) }; runCurrent()
                val retried = withContext(Dispatchers.Default) { withTimeout(10000) { retry.await() } }
                assertTrue("Original finite retry=$retried; requests=${synchronized(paths) { paths.toList() }}; " +
                    "packet=${sourceOwner.originalEofRequest(capturedFailure)?.let { connectedJson.encodeToString(it) }}; " +
                    "native=${nativeStore.read(current.scope)}", retried is ApiResult.Success)
                assertEquals(capturedFailure.key, forced.first { it.source != null }.let { ChannelSourceAction(it).key })
                assertEquals(capturedFailure.mutation.body, forced.first { it.source != null }.mutation.body)
            }
            if (personal) {
                withContext(Dispatchers.Default) { withTimeout(10000) {
                    while (channels.controller.admittedState().failure == null && sourceOwner.lastFailure == null) delay(10)
                } }
                val originalSource = channels.sourcePort.sourceRecovery()!!
                assertEquals("Source failure=${sourceOwner.lastFailure}; requests=${synchronized(paths) { paths.toList() }}; " +
                    "packet=${sourceOwner.originalEofRequest(originalSource)?.let { connectedJson.encodeToString(it) }}; " +
                    "native=${nativeStore.read(current.scope)}", ChannelSourcePhase.Canonical, originalSource.source.phase)
                assertEquals(ChannelSourcePhase.External, memory.records.values.single().source!!.phase)
                assertEquals(1, loads); assertEquals(0, sourceCommits); assertEquals(0, contentLookups)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/prepare") } })
                assertTrue(channels.retryReceiverSource(originalSource) is ApiResult.Success); runCurrent()
            }
            withContext(Dispatchers.Default) { withTimeout(10000) {
                while (loads != 2 || channels.controller.admittedState().pending != null || personal && current.publicationSnapshot() == null) delay(10)
            } }
            assertEquals(2, loads); assertTrue(memory.records.isEmpty())
            val captured = forced.first { it.source != null }
            assertEquals(if (personal) 1 else 2, delegate.mutations.size)
            assertEquals(if (personal) 1 else 0, sourceCommits); assertEquals(if (personal) 1 else 0, contentLookups)
            assertEquals(if (personal) 2 else 0, canonicalForces)
            assertEquals(if (personal) 1 else 2, captureForces)
            assertTrue(channels.retryReceiverSource(ChannelSourceAction(captured, sourceContext)) !is ApiResult.Success)
            runCurrent(); assertEquals(2, loads)
            assertEquals(1, synchronized(paths) { paths.count { it.endsWith("/queue/eof") } })
            if (personal) {
                assertEquals(QueueBoundaryState.Started, receipt!!.state)
                assertEquals(targetView, (current.publicationSnapshot()!!.context as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding)
                assertEquals(1L, nativeStore.read(current.scope).lastDispatchSequence)
                current.executor.fence(); current.executor.drain()
            } else {
                assertEquals(CH_SOURCE, ((host.context as ChannelExecutionContext).channel as ChannelPlaybackContext.Finite).ticket.directive_id)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/prepare") || it.endsWith("/observed") } })
            }
        } finally {
            sessions.forEach { it.closePublication() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }
            server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
