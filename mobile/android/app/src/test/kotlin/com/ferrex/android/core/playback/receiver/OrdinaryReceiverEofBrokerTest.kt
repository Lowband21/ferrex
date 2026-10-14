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
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import java.nio.channels.FileChannel
import java.nio.file.*
import java.time.Instant

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class OrdinaryReceiverEofBrokerTest {
    @Test fun actualBrokerClosesTheOriginalSdkEofBeforeLoadingAndPublishingTheSameReceiverSuccessor() = exercise(false)
    @Test fun failedCanonicalWatchClosureCannotLoadAndExplicitRetryConfirmsTheOriginalBeforeContinuation() = exercise(true)
    private fun exercise(failClosure: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "eof-capture-")
        val server = MockWebServer().also { it.start() }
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
        val endpoint = rxEndpoint().copy(serverOrigin = server.url("/").toString().trimEnd('/'))
        val receiverScope = ReceiverExecutionScope(endpoint, rxId(8), 4)
        val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
        val view = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding
        val viewingDisk = OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined)
        var failClosedWrite = failClosure
        val viewingStore = object : OrdinaryViewingStore {
            override suspend fun read(scope: ReceiverEndpointIdentity, id: WireUuid) = viewingDisk.read(scope, id)
            override suspend fun write(record: OrdinaryViewingRecord) {
                if (record.serviceEofFactJson != null && failClosedWrite) {
                    failClosedWrite = false; throw java.io.IOException("Controlled unconfirmed canonical EOF closure")
                }
                viewingDisk.write(record)
            }
        }
        var sdkObservations = 0
        val viewingTransport = object : OrdinaryViewingTransport {
            override val scope = endpoint
            override fun current() = true
            override suspend fun begin(body: String) = OrdinaryHttpResult.Success(view)
            override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                sdkObservations++; error("Canonical queued EOF must never post ordinary SDK EOF")
            }
        }
        val ordinary = OrdinaryPlaybackOwner(host, endpoint, viewingTransport, viewingStore, backgroundScope, changes,
            { true }, { _, _ -> true }, { issued, hint -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route,
                "https://example.test/unused", hint ?: 0, 60)) }, { 60000 }, {}, {})
        val nativeStore = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined)
        val presence = ReceiverPresence(receiverScope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T12:00:30Z", PresenceState.Fresh)
        val enrollment = ReceiverEnrollment(1, presence, 4, 3, null, "2026-10-14T12:00:00Z")
        lateinit var supervisor: ReceiverAuthoritySupervisor
        lateinit var current: ServiceReceiverSession
        val sessions = mutableListOf<ServiceReceiverSession>()
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, facts ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, facts, nativeStore, backgroundScope, { true }, { 100 }, ordinary, { route },
                idleOrdinaryStartAvailable = { true }, endedPredecessor = supervisor.endedSourcePredecessor(scope), eofBoundaryAvailable = { true })
                .also(sessions::add)
            current.executor
        }
        val authority = CompanionAuthority(endpoint.serverOrigin, endpoint.accountId.value, "login", "publication", endpoint.serverAuthSessionId.value,
            endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
        val client = ConnectedCompanionClient(CompanionHttpBinding(authority, endpoint.serverOrigin, "fixture", { true }), OkHttpClient(),
            CompanionCommandJournal(root.resolve("companion").toFile()))
        val requests = mutableListOf<String>()
        var eofRequest: SubmitQueueBoundary? = null
        var authorization: QueueBoundaryPermit? = null
        var receipt: QueueBoundaryReceipt? = null
        var watchClosedBeforePreparation = false
        lateinit var issued: IssuedOrdinaryPlayback
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                synchronized(requests) { requests += request.method + " " + request.path }
                val path = request.path!!
                return when {
                    path.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1,
                        listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove), true, true, true, false, 64, 64, 30, 15)))
                    path.endsWith("/queue") -> response(connectedJson.encodeToJsonElement(QueueSnapshot(1, 7, emptyList(), emptyList(), ContextKind.Ordinary, false)))
                    path.endsWith("/queue/eof") -> {
                        val body = connectedJson.decodeFromString<SubmitQueueBoundary>(request.body.readUtf8()); eofRequest = body
                        assertEquals(48000L, body.snapshot.position!!.positionMs)
                        assertEquals(body.snapshot.position!!.positionMs, body.eof.jsonObject.getValue("request").jsonObject.getValue("position_ms").jsonPrimitive.long)
                        assertEquals(0L, body.closedExecutor!!.dispatchBarrier)
                        val first = QueueBoundaryReceipt(1, body.operationId, 1, body.issuedAt, body.expiresAt, body.expected, 7,
                            QueueBoundaryChoice.ResumeContinuation(ContextKind.Ordinary), QueueBoundaryState.Selected, true, null, null, null)
                        receipt = first
                        response(connectedJson.encodeToJsonElement<QueueBoundaryReply>(QueueBoundaryReply.AwaitRuntime(first)))
                    }
                    path.endsWith("/enrollment") -> response(connectedJson.encodeToJsonElement(enrollment))
                    path.endsWith("/prepare") -> {
                        val body = connectedJson.decodeFromString<PrepareQueueBoundary>(request.body.readUtf8())
                        val fact = runBlocking { ordinary.recoverFacts(issued.operationId) }!!
                        watchClosedBeforePreparation = fact.phase == OrdinaryJournalPhase.Closed && fact.serviceEofFactJson != null
                        assertTrue(watchClosedBeforePreparation)
                        assertNull(body.runtime.context); assertEquals(RuntimeState.Idle, body.runtime.state)
                        val target = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(view.copy(viewingId = rxId(31), deliveryId = rxId(32)), 17, 60000)
                        val permit = QueueBoundaryPermit(rxId(33), eofRequest!!.operationId, "2026-10-14T12:00:15Z", body.runtime.expected(), target)
                        authorization = permit
                        val next = receipt!!.copy(sequence = 2, state = QueueBoundaryState.LoadAuthorized, executionId = permit.executionId)
                        receipt = next
                        response(connectedJson.encodeToJsonElement<QueueBoundaryReply>(QueueBoundaryReply.Prepare(next, permit)))
                    }
                    path.endsWith("/observed") -> {
                        val packet = connectedJson.decodeFromString<ObservedCommand>(request.body.readUtf8())
                        assertEquals(authorization!!.executionId, packet.executionId)
                        assertEquals(48000L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
                        val next = receipt!!.copy(sequence = 3, state = QueueBoundaryState.Started, observed = packet.effect)
                        receipt = next; response(connectedJson.encodeToJsonElement(next))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        try {
            issued = (ordinary.begin(route) as OrdinaryStartResult.Issued).playback
            assertTrue(ordinary.launch(issued)); runCurrent()
            supervisor.publish(endpoint); assertTrue(supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, enrollment))); runCurrent()
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            val broker = OrdinaryReceiverEofBroker(endpoint, client, supervisor, { current },
                CompanionServiceClock.capture(enrollment.serverTime, 100), { 100 })
            assertTrue(ordinary.installServiceEofOwner(issued.operationId, issued.context, broker))
            nativeState = Player.STATE_ENDED; events.changed(); events.ended(); runCurrent()
            if (failClosure) {
                withContext(Dispatchers.Default) { withTimeout(10000) { while (ordinary.state.value?.serviceEofFactJson == null) delay(10) } }
                assertEquals(QueueBoundaryState.Selected, broker.lastReceipt!!.state)
                assertEquals(1, queues.size); assertEquals(1, loads)
                assertNull(viewingDisk.read(endpoint, issued.operationId)!!.serviceEofFactJson)
                assertTrue(synchronized(requests) { requests.none { it.endsWith("/prepare") } })
                assertTrue(ordinary.retryObservation(issued.operationId) is ApiResult.Success)
            }
            withContext(Dispatchers.Default) {
                withTimeout(10000) { while (broker.lastReceipt?.state != QueueBoundaryState.Started && broker.lastFailure == null) delay(10) }
            }
            assertNull(broker.lastFailure)
            assertTrue(watchClosedBeforePreparation)
            val record = broker.lastNativeRecord!!
            assertEquals(ReceiverExecutionStage.Observed, record.stage)
            assertEquals(ReceiverAuthorizationKind.QueueBoundary, record.authorizationKind)
            assertEquals(2, queues.size); assertEquals(2, loads); assertEquals(0, sdkObservations)
            assertEquals(receipt, current.executor.factualRecord(record.executionId)!!.boundaryFacts!!.receipt)
            assertEquals((receipt!!.observed as ObservedEffect.Started).context, current.publicationSnapshot()!!.context)
            assertEquals(listOf("GET /api/v1/companion/connected/capabilities", "GET /api/v1/companion/connected/receivers/${receiverScope.incarnation.value}/queue",
                "POST /api/v1/companion/connected/receivers/${receiverScope.incarnation.value}/queue/eof", "GET /api/v1/companion/connected/receivers/${receiverScope.incarnation.value}/enrollment",
                "POST /api/v1/companion/connected/queue-boundaries/${broker.operationId.value}/prepare",
                "POST /api/v1/companion/connected/queue-boundaries/${broker.operationId.value}/observed"), synchronized(requests) { requests.toList() })
            current.executor.fence(); current.executor.drain()
        } finally { sessions.forEach { it.closePublication() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }; server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
