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
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.nio.file.*
import java.util.concurrent.atomic.AtomicReference

/** Actual service/producer/client and Media3 queue joins; native queried state is controlled, no decoder/device claim. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ServiceOrdinaryNextEpisodeBindingTest {
    @Test fun onlyTheServerCapturedEpisodeLoadsAfterTheOriginalActualStopAndRepeatedDeliveryStaysFactual() = exercise(false)
    @Test fun lostStartedReplyRetainsActualNativeFactsAndOnlyOriginalObservationRepairOpensPublication() = exercise(true)
    @Test fun originalFirstPreparedSurvivesSourceWatchForceFailureWithoutAnotherAuthorizationOrColdNativeAdoption() = exercise(false, true)
    @Test fun unconsumedOriginalPreparedRetiresOnlyAgainstItsOwnActualZeroDispatchClosureAndKeepsTheIndependentTargetFact() = exercise(false, true, true)

    private fun exercise(loseFirstStarted: Boolean, failSourceClosure: Boolean = false, retireUnused: Boolean = false) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "next-episode-")
        val server = MockWebServer().also { it.start() }
        val origin = server.url("/").toString().trimEnd('/')
        val issuedAt = "2026-10-14T12:00:00Z"
        val endpoint = rxEndpoint().copy(serverOrigin = origin)
        val sourceBinding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(
            mediaId = MediaId(MediaId.Kind.Episode, rxId(10)), canonicalMediaKey = CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 99, 2, 4))
        val targetBinding = sourceBinding.copy(viewingId = rxId(31), mediaId = MediaId(MediaId.Kind.Episode, rxId(32)), deliveryId = rxId(33),
            canonicalMediaKey = CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 99, 2, 5), revision = 6)
        val route = PlaybackRouteContract("file", sourceBinding.mediaId.id.value, BrowseMediaType.Episode, 0.0, false, "S02 E04")
        val targetRoute = route.copy(logicalMediaId = targetBinding.mediaId.id.value, sourceDetailRoute = "S02 E05")
        var sourceLoads = 0; var targetLoads = 0; var sourcePauses = 0; var sdkObservations = 0; var begins = 0
        val queues = mutableListOf<ExoPlayer>()
        val changes = MutableStateFlow(0)
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes, {
            val source = queues.isEmpty()
            val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build().also(queues::add)
            var ready = false
            lateinit var events: SessionPlayer.Events
            val position = if (source) 48000L else 730L
            val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
            val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
                "getApplicationLooper" -> queue.applicationLooper
                "getPlaybackLooper" -> queue.playbackLooper
                "createMessage" -> queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
                "getAvailableCommands" -> commands
                "isCommandAvailable" -> commands.contains(args!![0] as Int)
                "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
                "getCurrentPosition" -> position
                "getDuration" -> 100000L
                "getVolume" -> 0.6f
                "getPlayWhenReady", "isPlaying" -> false
                "getPlayerError" -> null
                "pause" -> { if (source) sourcePauses++; events.changed(); events.paused(); null }
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            } } as ExoPlayer
            object : SessionPlayer {
                override val media3 = native
                override val positionMs = position
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) {
                    if (source) sourceLoads++ else { targetLoads++; assertEquals(711L, playback.startPositionMs) }
                    ready = true; events.changed()
                }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        val normal = object : OrdinaryViewingTransport {
            override val scope = endpoint
            override fun current() = true
            override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> { begins++; return OrdinaryHttpResult.Success(sourceBinding) }
            override suspend fun observe(id: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                sdkObservations++; error("Original Stop belongs to the coupled transaction")
            }
        }
        val watchFile = OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined)
        var watchForceFailures = if (failSourceClosure) 1 else 0
        val watchStore = object : OrdinaryViewingStore by watchFile {
            override suspend fun write(record: OrdinaryViewingRecord) {
                if (record.replacementSourceFact != null && watchForceFailures-- > 0) throw java.io.IOException("Controlled original Stop closure force failure")
                watchFile.write(record)
            }
        }
        val owner = OrdinaryPlaybackOwner(host, endpoint, normal, watchStore,
            backgroundScope, changes, { true }, { _, _ -> true }, { playback, hint ->
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(playback.route, "https://example.test/unused",
                    hint ?: playback.route.initialStartPositionMs, 60))
            }, { 60000 }, {}, {})
        var failNativeForce = false
        val store = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined) { path ->
            if (failNativeForce) throw java.io.IOException("Controlled native retirement directory force failure")
            java.nio.channels.FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        val sourceScope = ReceiverExecutionScope(endpoint, rxId(8), 4)
        val presence = ReceiverPresence(sourceScope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T12:00:30Z", PresenceState.Fresh)
        val enrollment = ReceiverEnrollment(1, presence, 4, 3, null, issuedAt)
        val sessions = mutableListOf<ServiceReceiverSession>()
        lateinit var current: ServiceReceiverSession
        lateinit var supervisor: ReceiverAuthoritySupervisor
        val resolved = mutableListOf<MediaId>()
        val preparedTargets = mutableListOf<MediaId>()
        var installedCallbacks = 0
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, facts ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, facts, store, backgroundScope, { true }, { 100 }, owner, { media ->
                resolved += media
                if (media == targetBinding.mediaId) targetRoute else null
            }, idleOrdinaryStartAvailable = { true }, predecessor = supervisor.ordinarySourcePredecessor(scope), nextEpisodeAvailable = {
                    host.context is ServiceIssuedPlaybackContext && owner.state.value?.let {
                        it.phase == OrdinaryJournalPhase.Installed && it.pending == null && it.terminalIntent == null
                    } == true
                }, freshNextTargetAvailable = { it == Action.NextEpisode },
                prepareOrdinaryTarget = { media ->
                    preparedTargets += media; assertEquals(targetBinding.mediaId, media); assertEquals(0, targetLoads)
                    assertEquals(ReceiverExecutionStage.DispatchIntent, store.read(scope).records.single().stage)
                    true
                }).also(sessions::add)
            current.executor
        }
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, endpoint.accountId.value, "login", "publication",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), origin, "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(root.resolve("companion").toFile()))
        val latest = AtomicReference<CommandReceipt?>()
        val sourcePermit = AtomicReference<ExecutionPermit?>()
        val targetPermit = AtomicReference<ExecutionPermit?>()
        val serverError = AtomicReference<Throwable?>()
        var observedPosts = 0
        val paths = mutableListOf<String>()
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = try {
                val path = request.path!!
                synchronized(paths) { paths += request.method + " " + path }
                when {
                    path.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary),
                        listOf(ActionKind.PlaySelected, ActionKind.NextEpisode), true, true, false, false, 64, 64, 30, 15)))
                    path.endsWith("/delivered") -> response(connectedJson.encodeToJsonElement(latest.get()!!))
                    path.endsWith("/authorize") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<AuthorizeCommand>(raw)
                        val saved = runBlocking { store.read(sourceScope) }
                        assertEquals(raw, saved.sourceAuthorizations.single().body); assertEquals(0L, saved.lastDispatchSequence); assertNull(saved.executorInstanceId)
                        assertTrue(ActionKind.NextEpisode in packet.snapshot.capabilities.actions)
                        val permit = ExecutionPermit(rxId(41), latest.get()!!.operationId, "2026-10-14T12:00:15Z", packet.snapshot.expected(), Action.NextEpisode, null)
                        sourcePermit.set(permit); latest.set(latest.get()!!.copy(sequence = 2, execution = Execution.Authorized, executionId = permit.executionId))
                        response(connectedJson.encodeToJsonElement(permit))
                    }
                    path.endsWith("/enrollment") -> {
                        assertEquals(1, sourcePauses); assertEquals(0, targetLoads)
                        assertTrue(supervisor.state.value is ReceiverAuthorityState.EnrollmentRequired)
                        response(connectedJson.encodeToJsonElement(enrollment))
                    }
                    path.endsWith("/authorize-ordinary-replacement") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(raw)
                        assertEquals(raw, runBlocking { store.read(current.scope) }.replacementRequests.single().body)
                        assertEquals(1L, packet.closedExecutor.dispatchBarrier); assertEquals(1L, packet.closedExecutor.drainedThrough)
                        assertEquals(sourcePermit.get()!!.executionId, packet.sourceExecutionId)
                        val stop = connectedJson.decodeFromJsonElement<OrdinaryViewingObservationRequest>(packet.stopped.jsonObject.getValue("request"))
                        assertEquals(OrdinaryTerminal.Stop, stop.terminal); assertEquals(48000L, stop.positionMs); assertEquals(100000L, stop.durationMs)
                        assertNotEquals(stop.localEngineGeneration, packet.sourceSnapshot.fence.localGeneration)
                        assertNotEquals(stop.eventSequence, packet.sourceSnapshot.position!!.eventSequence)
                        assertTrue(packet.runtime.fence.localGeneration > packet.sourceSnapshot.fence.localGeneration)
                        assertEquals(RuntimeState.Idle, packet.runtime.state); assertNull(packet.runtime.context); assertNull(current.publicationSnapshot())
                        assertEquals(setOf(ActionKind.NextEpisode), packet.runtime.capabilities.actions.toSet().intersect(
                            setOf(ActionKind.NextEpisode, ActionKind.NextItem, ActionKind.NextTurn)))
                        assertFalse(host.context is ServiceIssuedPlaybackContext) // Strict source readiness is false on this empty target.
                        assertNull(packet.runtime.position); assertEquals(listOf(ContextKind.Ordinary), packet.runtime.capabilities.contexts)
                        assertEquals(2, queues.size); assertEquals(0, targetLoads)
                        val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(targetBinding, 17, 711)
                        val permit = ExecutionPermit(rxId(42), latest.get()!!.operationId, "2026-10-14T12:00:15Z", packet.runtime.expected(), Action.NextEpisode, prepared)
                        targetPermit.set(permit)
                        val receipt = latest.get()!!.copy(sequence = 3, executionId = permit.executionId, reason = "replacement_source_closed_before_load")
                        latest.set(receipt)
                        response(connectedJson.encodeToJsonElement<OrdinaryReplacementReply>(OrdinaryReplacementReply.Prepare(receipt, permit)))
                    }
                    path.endsWith("/observed") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<ObservedCommand>(raw)
                        val saved = runBlocking { store.read(current.scope) }.records.single()
                        assertEquals(raw, saved.observedPacketJson); assertEquals(ReceiverAuthorizationKind.OrdinaryReplacement, saved.authorizationKind)
                        assertEquals(ReceiverExecutionStage.Observed, saved.stage); assertEquals(latest.get()!!.expected, saved.originalExpected)
                        assertNotEquals(saved.originalExpected, targetPermit.get()!!.expected)
                        assertEquals(730L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
                        assertEquals(targetPermit.get()!!.expected.fence, packet.snapshot.fence)
                        assertEquals(targetBinding, (packet.snapshot.context as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding)
                        val receipt = latest.get()!!.copy(sequence = 4, execution = Execution.Observed, observed = packet.effect)
                        latest.set(receipt); observedPosts++
                        if (loseFirstStarted && observedPosts == 1) MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
                        else response(connectedJson.encodeToJsonElement(receipt))
                    }
                    path.endsWith("/retire-receiver") -> {
                        assertEquals("Bearer retirement", request.getHeader("Authorization"))
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<RetireReceiverCommand>(raw)
                        assertEquals(raw, runBlocking { store.read(current.scope) }.replacementRequests.single().retirement!!.body)
                        assertEquals(targetPermit.get()!!.executionId, packet.executionId)
                        assertEquals(targetPermit.get()!!.expected.fence, packet.expected)
                        assertEquals(0L, packet.quiescence.dispatchBarrier); assertEquals(0L, packet.quiescence.drainedThrough)
                        val receipt = latest.get()!!.copy(sequence = 4, execution = Execution.Unknown, reason = "replacement_source_closed_load_failed_before_effect")
                        latest.set(receipt)
                        response(connectedJson.encodeToJsonElement(RetiredReceiverFacts(1, receipt.operationId, packet.requestId, packet.quiescence.witnessId,
                            true, true, true, receipt, ReplacementTargetBeforeEffect(packet.executionId, packet.expected))))
                    }
                    request.method == "GET" && path.contains("/commands/") -> response(connectedJson.encodeToJsonElement(latest.get()!!))
                    else -> MockResponse().setResponseCode(404)
                }
            } catch (failure: Throwable) { serverError.set(failure); MockResponse().setResponseCode(500) }
        }
        suspend fun <T> actual(block: suspend () -> T): T {
            val task = backgroundScope.async { block() }; runCurrent()
            return withContext(Dispatchers.Default) { withTimeout(10000) { task.await() } }
        }
        try {
            val source = (owner.begin(route) as OrdinaryStartResult.Issued).playback
            assertTrue(owner.launch(source)); runCurrent()
            supervisor.publish(endpoint); assertTrue(supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, enrollment)))
            actual { current.refreshPosition() }
            val snapshot = current.authorizationSnapshot()!!.snapshot
            latest.set(CommandReceipt(1, rxId(44), 1, issuedAt, "2026-10-14T12:00:30Z", snapshot.expected(), Action.NextEpisode, Execution.Pending, null, null, null))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            val binding = ServiceOrdinaryNextEpisodeBinding(endpoint, client, supervisor, { current }, CompanionServiceClock.capture(issuedAt, 100), { 100 },
                ordinaryInstalled = { installedCallbacks++; assertEquals(1, targetLoads) })
            val delivery = CommandDelivery(1, latest.get()!!, "a".repeat(64))
            var result = actual { binding.onDelivery(delivery) }
            assertNull("Controlled HTTP assertion: ${serverError.get()}", serverError.get())
            if (failSourceClosure) {
                assertEquals("ordinary_next_source_watch_closure_unconfirmed", binding.lastFailure!!.code)
                assertEquals(0, targetLoads)
                val metadata = store.read(current.scope)
                assertEquals(0L, metadata.lastDispatchSequence); assertNull(metadata.executorInstanceId); assertTrue(metadata.records.isEmpty())
                val first = metadata.replacementRequests.single().firstResult!!
                assertEquals(targetPermit.get()!!, connectedJson.decodeFromString<ExecutionPermit>(requireNotNull(first.permitJson)))
                assertEquals(latest.get()!!, connectedJson.decodeFromString<CommandReceipt>(first.receiptJson))
                val cold = ReceiverNativeExecutor(current.scope, store, object : ReceiverNativePort {
                    override fun snapshot(): ReceiverSnapshot? = null
                    override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("Captured Prepared response is factual on cold recovery")
                    override suspend fun joinDispatchBarrier() {}
                }, backgroundScope, { true }, { 100 })
                assertFalse(cold.initialize())
                val before = synchronized(paths) { paths.count { it.endsWith("/authorize-ordinary-replacement") } }
                actual { binding.onDelivery(delivery.copy(receipt = latest.get()!!)) }
                assertEquals(0, targetLoads)
                if (retireUnused) {
                    val executor = current.executor
                    val closed = actual { executor.drain() }
                    assertEquals(0L, closed.dispatchBarrier); assertEquals(0L, closed.drainedThrough); assertTrue(closed.records.isEmpty())
                    val packet = RetireReceiverCommand(1, receiverUuidV7(java.time.Instant.parse(issuedAt).plusSeconds(1).toEpochMilli()),
                        "2026-10-14T12:00:01Z", endpoint.serverAuthSessionId, targetPermit.get()!!.executionId, targetPermit.get()!!.expected.fence,
                        RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0))
                    val original = metadata.replacementRequests.single()
                    assertNull(executor.captureReplacementMetadataRetirement(closed, delivery.receipt.operationId,
                        connectedJson.encodeToString(packet.copy(quiescence = original.request().closedExecutor))))
                    val body = "  " + connectedJson.encodeToString(packet) + "  "
                    assertNull(executor.captureReplacementMetadataRetirement(closed.copy(witnessId = rxId(77)), delivery.receipt.operationId, body))
                    failNativeForce = true
                    assertNull(executor.captureReplacementMetadataRetirement(closed, delivery.receipt.operationId, body))
                    assertEquals(body, store.read(current.scope).replacementRequests.single().retirement!!.body)
                    assertNull(executor.captureReplacementMetadataRetirement(closed, delivery.receipt.operationId, body))
                    failNativeForce = false
                    val submission = executor.captureReplacementMetadataRetirement(closed, delivery.receipt.operationId, body)!!
                    assertTrue(submission.nativeBeforeEffect); assertEquals(targetPermit.get()!!, submission.permit)
                    val newer = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, endpoint.accountId.value, "login-new", "publication-new",
                        rxId(55).value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), origin, "retirement", { true }),
                        OkHttpClient(), CompanionCommandJournal(root.resolve("new-companion").toFile()))
                    val response = actual { newer.retireReceiver(origin, submission.permit.operationId, submission.originalExpected, submission.permit, submission.body) }
                    assertNull("Controlled retirement HTTP assertion: ${serverError.get()}", serverError.get())
                    assertTrue("Original retirement result: $response", response is CompanionHttpResult.Success)
                    val facts = (response as CompanionHttpResult.Success).value
                    failNativeForce = true
                    assertNull(executor.mergeRetiredReplacementMetadataFacts(delivery.receipt.operationId, facts))
                    assertNull(executor.mergeRetiredReplacementMetadataFacts(delivery.receipt.operationId, facts))
                    failNativeForce = false
                    val merged = executor.mergeRetiredReplacementMetadataFacts(delivery.receipt.operationId, facts)!!
                    assertEquals(Execution.Unknown, merged.retirement!!.facts!!.receipt.execution)
                    assertEquals(targetPermit.get()!!.executionId, merged.retirement.facts!!.targetFailedBeforeEffect!!.executionId)
                    val older = facts.copy(receipt = connectedJson.decodeFromString<CommandReceipt>(first.receiptJson), targetFailedBeforeEffect = null)
                    assertEquals(facts, executor.mergeRetiredReplacementMetadataFacts(delivery.receipt.operationId, older)!!.retirement!!.facts)
                    assertEquals(first, merged.firstResult)
                    val final = store.read(current.scope)
                    assertTrue(final.records.isEmpty()); assertNull(final.executorInstanceId); assertEquals(0L, final.lastDispatchSequence)
                    assertNull(owner.recoverFacts(delivery.receipt.operationId)); assertEquals(OrdinaryJournalPhase.Closed, owner.recoverFacts(source.operationId)!!.phase)
                    actual { binding.retryOriginalPreparedExecution(delivery.receipt.operationId) }
                    assertEquals(0, targetLoads); assertEquals(0, installedCallbacks); assertTrue(preparedTargets.isEmpty())
                    assertEquals(before, synchronized(paths) { paths.count { it.endsWith("/authorize-ordinary-replacement") } })
                    assertEquals(0, sdkObservations); assertEquals(1, sourcePauses)
                    return@runTest
                }
                result = actual { binding.retryOriginalPreparedExecution(delivery.receipt.operationId) }
                assertEquals(before, synchronized(paths) { paths.count { it.endsWith("/authorize-ordinary-replacement") } })
                assertEquals(first, store.read(current.scope).replacementRequests.single().firstResult)
                assertNull(actual { binding.retryOriginalPreparedExecution(delivery.receipt.operationId) })
            }
            if (loseFirstStarted) {
                assertEquals(CompanionDelivery.Uncertain, binding.lastFailure!!.delivery)
                assertNull(current.publicationSnapshot())
                val retained = store.read(current.scope).records.single()
                assertEquals(ReceiverExecutionStage.Observed, retained.stage)
                assertEquals(Execution.Observed, actual { binding.onDelivery(delivery.copy(receipt = latest.get()!!)) }!!.execution)
                assertNull(current.publicationSnapshot()) // GET merges facts only, retaining the original publication hold.
                assertEquals(1, observedPosts)
                result = actual { binding.retryOriginalObservation(delivery.receipt.operationId) }
                assertEquals(2, observedPosts)
                assertEquals(retained.observedPacketJson, store.read(current.scope).records.single().observedPacketJson)
                assertNotNull(current.publicationSnapshot())
            } else if (!failSourceClosure) assertNull("Native phase failure: ${binding.lastFailure}; current=${current.scope}; host=${host.state.value}; native=${store.read(current.scope).records}", binding.lastFailure)
            assertEquals(Execution.Observed, result!!.execution)
            assertEquals(Action.NextEpisode, result.action); assertEquals(listOf(targetBinding.mediaId), resolved)
            assertEquals(listOf(targetBinding.mediaId), preparedTargets); assertEquals(1, installedCallbacks)
            assertNull(binding.lastFailure)
            assertEquals(1, begins); assertEquals(0, sdkObservations); assertEquals(1, sourcePauses); assertEquals(1, sourceLoads); assertEquals(1, targetLoads)
            val oldWatch = owner.recoverFacts(source.operationId)!!
            assertEquals(OrdinaryJournalPhase.Closed, oldWatch.phase); assertNull(oldWatch.pending); assertNull(oldWatch.lastReceipt)
            assertNotNull(oldWatch.replacementSourceFact); assertEquals(OrdinaryTerminal.Stop, oldWatch.terminalIntent!!.terminal)
            val targetWatch = owner.recoverFacts(delivery.receipt.operationId)!!
            assertEquals(17L, targetWatch.reporterRevision); assertEquals(targetBinding, targetWatch.binding)
            assertEquals(targetBinding, (current.publicationSnapshot()!!.context as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding)
            val nativeSource = store.read(sourceScope)
            assertEquals(1L, nativeSource.lastDispatchSequence); assertEquals(delivery.payloadDigest, nativeSource.records.single().payloadDigest)
            val cold = ReceiverNativeExecutor(sourceScope, store, object : ReceiverNativePort {
                override fun snapshot(): ReceiverSnapshot? = null
                override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("Cold facts cannot dispatch")
                override suspend fun joinDispatchBarrier() {}
            }, backgroundScope, { true }, { 100 })
            assertFalse(cold.initialize())
            val before = synchronized(paths) { paths.count { it.startsWith("POST") } }
            assertEquals(Execution.Observed, actual { binding.onDelivery(delivery.copy(receipt = latest.get()!!)) }!!.execution)
            assertEquals(Execution.Observed, actual { binding.retryOriginalObservation(delivery.receipt.operationId) }!!.execution)
            assertEquals(before, synchronized(paths) { paths.count { it.startsWith("POST") } })
            assertEquals(1, sourcePauses); assertEquals(1, targetLoads); assertEquals(0, sdkObservations)
            assertNull(actual { binding.onDelivery(delivery.copy(receipt = delivery.receipt.copy(expected = snapshot.expected().copy(context = rxContext())))) })
            assertEquals(before, synchronized(paths) { paths.count { it.startsWith("POST") } })
            current.executor.fence(); current.executor.drain()
        } finally {
            sessions.forEach { it.closePublication() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }
            server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
