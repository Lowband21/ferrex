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
    @Test fun originalPreparedIsDurableBeforeTheExistingContentRootPreparesAnUncachedCanonicalTarget() = exercise(false, true)
    @Test fun beforeEnqueueContentLookupKeepsZeroDispatchAndLateMetadataCannotLoadAfterTheOwnFence() = exercise(false, true, true)
    @Test fun failedMetadataPreparationRetainsTheOriginalFirstResponseForExplicitRetryWithoutAnotherPreparePost() = exercise(false, true, false, true)
    @Test fun receivedUnconsumedBoundaryRetiresWithItsOwnZeroDispatchProofAndPreservesTheOriginalTargetFact() = exercise(false, true, false, true, true)
    @Test fun lostBoundaryPreparationRetiresItsFactualExecutionWithTheOriginalAllocationAndActualUnacceptedTargetJoin() =
        exercise(false, lostMetadataReply = true)
    private fun exercise(failClosure: Boolean, uncachedTarget: Boolean = false, fencePreparation: Boolean = false,
        failMetadataFirst: Boolean = false, retireMetadata: Boolean = false, lostMetadataReply: Boolean = false) = runTest {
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
        val targetView = if (uncachedTarget) view.copy(mediaId = MediaId(MediaId.Kind.Movie, rxId(44)), canonicalMediaKey = CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 100)) else view
        var routeReady = !uncachedTarget
        val enteredPreparation = CompletableDeferred<Unit>()
        val allowPreparation = CompletableDeferred<Unit>()
        var preparationCalls = 0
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
        var failNativeForce = false
        val nativeStore = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined) { path ->
            if (failNativeForce) throw java.io.IOException("Controlled original boundary retirement force failure")
            FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        val presence = ReceiverPresence(receiverScope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T12:00:30Z", PresenceState.Fresh)
        val enrollment = ReceiverEnrollment(1, presence, 4, 3, null, "2026-10-14T12:00:00Z")
        lateinit var supervisor: ReceiverAuthoritySupervisor
        lateinit var current: ServiceReceiverSession
        val sessions = mutableListOf<ServiceReceiverSession>()
        lateinit var issued: IssuedOrdinaryPlayback
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, facts ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, facts, nativeStore, backgroundScope, { true }, { 100 }, ordinary,
                { media -> if (routeReady && media == targetView.mediaId) route.copy(logicalMediaId = media.id.value) else null },
                idleOrdinaryStartAvailable = { true }, endedPredecessor = supervisor.endedSourcePredecessor(scope), eofBoundaryAvailable = { true },
                prepareOrdinaryTarget = { media ->
                    if (uncachedTarget) {
                        preparationCalls++; assertEquals(targetView.mediaId, media)
                        assertNotNull(viewingDisk.read(endpoint, issued.operationId)!!.serviceEofFactJson)
                        val inventory = nativeStore.read(scope)
                        assertTrue(inventory.records.isEmpty()); assertNull(inventory.executorInstanceId); assertEquals(0L, inventory.lastDispatchSequence)
                        assertNotNull(inventory.queueBoundaries.single().firstPrepared)
                        assertEquals(1, loads); assertNull(current.publicationSnapshot())
                        enteredPreparation.complete(Unit); allowPreparation.await()
                        if (failMetadataFirst && preparationCalls == 1) return@ServiceReceiverSession false
                        routeReady = true
                    }
                    true
                })
                .also(sessions::add)
            current.executor
        }
        val authority = CompanionAuthority(endpoint.serverOrigin, endpoint.accountId.value, "login", "publication", endpoint.serverAuthSessionId.value,
            endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
        val companionJournal = CompanionCommandJournal(root.resolve("companion").toFile())
        val client = ConnectedCompanionClient(CompanionHttpBinding(authority, endpoint.serverOrigin, "fixture", { true }), OkHttpClient(), companionJournal)
        val requests = mutableListOf<String>()
        var eofRequest: SubmitQueueBoundary? = null
        var authorization: QueueBoundaryPermit? = null
        var receipt: QueueBoundaryReceipt? = null
        var watchClosedBeforePreparation = false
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
                        val target = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(targetView.copy(viewingId = rxId(31), deliveryId = rxId(32)), 17, 60000)
                        val permit = QueueBoundaryPermit(rxId(33), eofRequest!!.operationId, "2026-10-14T12:00:15Z", body.runtime.expected(), target)
                        authorization = permit
                        val next = receipt!!.copy(sequence = 2, state = QueueBoundaryState.LoadAuthorized, executionId = permit.executionId)
                        receipt = next
                        if (lostMetadataReply) MockResponse().setResponseCode(503)
                        else response(connectedJson.encodeToJsonElement<QueueBoundaryReply>(QueueBoundaryReply.Prepare(next, permit)))
                    }
                    path.endsWith("/observed") -> {
                        val packet = connectedJson.decodeFromString<ObservedCommand>(request.body.readUtf8())
                        assertEquals(authorization!!.executionId, packet.executionId)
                        assertEquals(48000L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
                        val next = receipt!!.copy(sequence = 3, state = QueueBoundaryState.Started, observed = packet.effect)
                        receipt = next; response(connectedJson.encodeToJsonElement(next))
                    }
                    path.endsWith("/retire") -> {
                        assertEquals("Bearer retirement", request.getHeader("Authorization"))
                        val raw = request.body.readUtf8(); val body = connectedJson.decodeFromString<RetireQueueBoundary>(raw)
                        assertEquals(raw, runBlocking { nativeStore.read(current.scope) }.queueBoundaries.single().retirementJson)
                        assertEquals(authorization!!.executionId, body.executionId); assertEquals(authorization!!.expected.fence, body.expected)
                        assertEquals(0L, body.quiescence.dispatchBarrier); assertEquals(0L, body.quiescence.drainedThrough)
                        val next = receipt!!.copy(sequence = 3, state = QueueBoundaryState.LoadFailedBeforeEffect,
                            targetFailedBeforeEffect = ReplacementTargetBeforeEffect(body.executionId!!, body.expected))
                        receipt = next
                        response(connectedJson.encodeToJsonElement(RetiredQueueBoundaryFacts(1, endpoint.serverAuthSessionId, true, true, next,
                            QueueSnapshot(1, 7, emptyList(), emptyList(), ContextKind.Ordinary, false), false, body.requestId, body.quiescence.witnessId)))
                    }
                    request.method == "GET" && path.contains("/queue-boundaries/") -> response(connectedJson.encodeToJsonElement(receipt!!))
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
            if (lostMetadataReply) {
                withContext(Dispatchers.Default) { withTimeout(10000) { while (broker.lastFailure == null) delay(10) } }
                assertEquals(CompanionDelivery.Uncertain, broker.lastFailure!!.delivery)
                val executor = current.executor
                val original = nativeStore.read(current.scope).queueBoundaries.single()
                assertNotNull(original.preparationJson); assertNull(original.firstPrepared)
                assertEquals(1, loads); assertNull(broker.lastNativeRecord); assertEquals(0, sdkObservations)
                assertEquals(OrdinaryJournalPhase.Closed, viewingDisk.read(endpoint, issued.operationId)!!.phase)
                val recovered = (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
                val reading = backgroundScope.async { client.queueBoundaryFacts(recovered) }; runCurrent()
                val known = withContext(Dispatchers.Default) { withTimeout(10000) { reading.await() } }
                val fact = (known as CompanionHttpResult.Success).value
                val recovery = (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
                assertNotNull(fact.executionId); assertEquals(QueueBoundaryState.LoadAuthorized, fact.state)
                val closing = backgroundScope.async { executor.drain() }; runCurrent()
                val closed = withContext(Dispatchers.Default) { withTimeout(10000) { closing.await() } }
                val target = connectedJson.decodeFromString<PrepareQueueBoundary>(original.preparationJson!!).runtime
                val stamp = CompanionRequestIdentity.issue(CompanionServiceClock.capture(enrollment.serverTime, 100), 100)
                val request = RetireQueueBoundary(1, WireUuid(stamp.id), stamp.issuedAt, endpoint.serverAuthSessionId, fact.executionId,
                    target.fence, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0))
                assertNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, fact,
                    connectedJson.encodeToString(request.copy(quiescence = original.original().closedExecutor!!))))
                assertNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, fact,
                    connectedJson.encodeToString(request.copy(expected = original.original().snapshot.fence))))
                val body = "  " + connectedJson.encodeToString(request) + "  "
                assertNull(executor.captureBoundaryMetadataRetirement(closed.copy(witnessId = rxId(77)), broker.operationId, fact, body))
                failNativeForce = true
                assertNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, fact, body))
                assertEquals(body, nativeStore.read(current.scope).queueBoundaries.single().retirementJson)
                failNativeForce = false
                assertNotNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, fact, body))
                val newer = ConnectedCompanionClient(CompanionHttpBinding(authority.copy(serverAuthSessionId = rxId(55).value), endpoint.serverOrigin,
                    "retirement", { true }), OkHttpClient(), companionJournal)
                val posting = backgroundScope.async { newer.retireQueueBoundaryMetadata(recovery, body) }; runCurrent()
                val response = withContext(Dispatchers.Default) { withTimeout(10000) { posting.await() } }
                assertTrue("Lost response metadata retirement: $response", response is CompanionHttpResult.Success)
                val retired = (response as CompanionHttpResult.Success).value
                failNativeForce = true
                assertNull(executor.mergeRetiredBoundaryMetadataFacts(broker.operationId, retired))
                failNativeForce = false
                val merged = executor.mergeRetiredBoundaryMetadataFacts(broker.operationId, retired)!!
                assertNull(merged.firstPrepared); assertNotNull(merged.retiredFacts!!.lastReceipt.targetFailedBeforeEffect)
                assertFalse(merged.retiredFacts.loadEffectUnknown)
                assertEquals(retired, executor.mergeRetiredBoundaryMetadataFacts(broker.operationId,
                    retired.copy(lastReceipt = fact.copy(sequence = retired.lastReceipt.sequence + 1), loadEffectUnknown = true))!!.retiredFacts?.copy(lastReceipt = retired.lastReceipt))
                val inventory = nativeStore.read(current.scope)
                assertTrue(inventory.records.isEmpty()); assertNull(inventory.executorInstanceId); assertEquals(0L, inventory.lastDispatchSequence)
                assertEquals(1, loads); assertEquals(0, sdkObservations); assertFalse(broker.retryOriginalPreparedTarget())
                assertEquals(1, synchronized(requests) { requests.count { it.endsWith("/prepare") } })
                return@runTest
            }
            if (uncachedTarget) {
                withContext(Dispatchers.Default) { withTimeout(10000) { enteredPreparation.await() } }
                assertFalse(routeReady); assertEquals(1, loads); assertEquals(1, preparationCalls)
                if (fencePreparation) {
                    val closing = backgroundScope.async { current.executor.drain() }; runCurrent()
                    val closed = withContext(Dispatchers.Default) { withTimeout(10000) { closing.await() } }
                    assertEquals(0L, closed.dispatchBarrier); assertEquals(0L, closed.drainedThrough); assertTrue(closed.records.isEmpty())
                    allowPreparation.complete(Unit)
                    withContext(Dispatchers.Default) { withTimeout(10000) { while (broker.lastFailure == null) delay(10) } }
                    assertNull(broker.lastNativeRecord)
                    assertEquals("receiver_eof_target_metadata_unconfirmed", broker.lastFailure!!.code)
                    val inventory = nativeStore.read(current.scope)
                    assertTrue(inventory.records.isEmpty()); assertNull(inventory.executorInstanceId); assertEquals(0L, inventory.lastDispatchSequence)
                    assertNotNull(inventory.queueBoundaries.single().firstPrepared)
                    assertEquals(1, loads); assertEquals(2, queues.size); assertEquals(0, sdkObservations)
                    assertTrue(synchronized(requests) { requests.none { it.endsWith("/observed") } })
                    assertEquals(OrdinaryJournalPhase.Closed, viewingDisk.read(endpoint, issued.operationId)!!.phase)
                    return@runTest
                }
                allowPreparation.complete(Unit)
                if (failMetadataFirst) {
                    withContext(Dispatchers.Default) { withTimeout(10000) { while (broker.lastFailure == null) delay(10) } }
                    assertEquals("receiver_eof_target_metadata_unconfirmed", broker.lastFailure!!.code)
                    val first = nativeStore.read(current.scope).queueBoundaries.single().firstPrepared!!
                    if (retireMetadata) {
                        val executor = current.executor
                        val closing = backgroundScope.async { executor.drain() }; runCurrent()
                        val closed = withContext(Dispatchers.Default) { withTimeout(10000) { closing.await() } }
                        val received = connectedJson.decodeFromString<QueueBoundaryPermit>(first.permitJson)
                        val original = nativeStore.read(current.scope).queueBoundaries.single()
                        val stamp = CompanionRequestIdentity.issue(CompanionServiceClock.capture(enrollment.serverTime, 100), 100)
                        val request = RetireQueueBoundary(1, WireUuid(stamp.id), stamp.issuedAt, endpoint.serverAuthSessionId, received.executionId,
                            received.expected.fence, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0))
                        assertNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, receipt!!,
                            connectedJson.encodeToString(request.copy(quiescence = original.original().closedExecutor!!))))
                        val body = "  " + connectedJson.encodeToString(request) + "  "
                        assertNull(executor.captureBoundaryMetadataRetirement(closed.copy(witnessId = rxId(77)), broker.operationId, receipt!!, body))
                        failNativeForce = true
                        assertNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, receipt!!, body))
                        assertEquals(body, nativeStore.read(current.scope).queueBoundaries.single().retirementJson)
                        failNativeForce = false
                        assertNotNull(executor.captureBoundaryMetadataRetirement(closed, broker.operationId, receipt!!, body))
                        val recovery = (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single { it.operationId == broker.operationId }
                        val newer = ConnectedCompanionClient(CompanionHttpBinding(authority.copy(serverAuthSessionId = rxId(55).value), endpoint.serverOrigin,
                            "retirement", { true }), OkHttpClient(), companionJournal)
                        val posting = backgroundScope.async { newer.retireQueueBoundary(recovery, received, body) }; runCurrent()
                        val response = withContext(Dispatchers.Default) { withTimeout(10000) { posting.await() } }
                        assertTrue("Original boundary retirement response: $response", response is CompanionHttpResult.Success)
                        val facts = (response as CompanionHttpResult.Success).value
                        failNativeForce = true
                        assertNull(executor.mergeRetiredBoundaryMetadataFacts(broker.operationId, facts))
                        assertNull(executor.mergeRetiredBoundaryMetadataFacts(broker.operationId, facts))
                        failNativeForce = false
                        val merged = executor.mergeRetiredBoundaryMetadataFacts(broker.operationId, facts)!!
                        assertEquals(first, merged.firstPrepared); assertFalse(merged.retiredFacts!!.loadEffectUnknown)
                        assertEquals(received.expected.fence, merged.retiredFacts.lastReceipt.targetFailedBeforeEffect!!.expected)
                        val older = facts.copy(lastReceipt = connectedJson.decodeFromString(first.receiptJson), loadEffectUnknown = true)
                        assertEquals(facts, executor.mergeRetiredBoundaryMetadataFacts(broker.operationId, older)!!.retiredFacts)
                        val inventory = nativeStore.read(current.scope)
                        assertTrue(inventory.records.isEmpty()); assertNull(inventory.executorInstanceId); assertEquals(0L, inventory.lastDispatchSequence)
                        assertEquals(1, loads); assertEquals(0, sdkObservations); assertNull(broker.lastNativeRecord)
                        assertFalse(broker.retryOriginalPreparedTarget()); assertEquals(1, loads)
                        assertEquals(1, synchronized(requests) { requests.count { it.endsWith("/prepare") } })
                        return@runTest
                    }
                    val retry = backgroundScope.async { broker.retryOriginalPreparedTarget() }; runCurrent()
                    assertTrue(withContext(Dispatchers.Default) { withTimeout(10000) { retry.await() } })
                    assertEquals(first, nativeStore.read(current.scope).queueBoundaries.single().firstPrepared)
                    assertEquals(2, preparationCalls)
                    assertEquals(1, synchronized(requests) { requests.count { it.endsWith("/prepare") } })
                    assertFalse(broker.retryOriginalPreparedTarget())
                }
            }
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
