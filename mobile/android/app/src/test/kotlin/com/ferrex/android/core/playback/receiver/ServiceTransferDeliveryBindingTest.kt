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
import java.time.Instant
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ServiceTransferDeliveryBindingTest {
    @Test fun originalPairedDeliveriesMoveTheActualServiceOwnershipOnceAndRepeatedEventsStayFactual() = exercise(false)
    @Test fun committedOwnershipWithFailedSourceWatchForceExplicitlyRetriesOriginalCleanupWithoutAnotherPostOrPause() = exercise(true)
    @Test fun localAndRemoteInputsWaitForCancelledTransferAndOriginalHeartbeatBeforeResuming() = exercise(false, cancelForInput = true)
    @Test fun cancelledTransferRetriesOriginalHeartbeatBeforeAnotherInputCanResume() = exercise(false, cancelForInput = true, failCancelHeartbeat = true)
    @Test fun retiredMoveRejoinsOnlyTheOriginalPausedSourceWithoutAnotherLoadPauseOrPlay() = exercise(false, retireForInput = true)
    @Test fun uncertainRetirementAdviceCannotReleaseTheHeldSourceReporter() = exercise(false, retireForInput = true, retirementProof = false)
    private fun exercise(failSourceClosure: Boolean, cancelForInput: Boolean = false, failCancelHeartbeat: Boolean = false,
        retireForInput: Boolean = false, retirementProof: Boolean = true) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "paired-driver-")
        val server = MockWebServer().also { it.start() }
        val origin = server.url("/").toString().trimEnd('/')
        val issuedAt = "2026-10-14T12:00:00Z"
        val endpoint = rxEndpoint().copy(serverOrigin = origin)
        val destinationEndpoint = endpoint.copy(deviceSessionId = rxId(17), clientDeviceId = rxId(18), serverAuthSessionId = rxId(20), nativeOwnerId = rxId(19))
        val sourceScope = ReceiverExecutionScope(endpoint, rxId(8), 4)
        val destinationScope = ReceiverExecutionScope(destinationEndpoint, rxId(21), 6)
        val queues = mutableListOf<ExoPlayer>()
        val hosts = mutableListOf<PlaybackSessionHost>()
        val sessions = mutableListOf<ServiceReceiverSession>()
        val requestPaths = mutableListOf<String>()
        val currentReceipt = AtomicReference<TransferReceipt?>()
        val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
        var sourceLoads = 0; var destinationLoads = 0; var sourcePauses = 0; var sdkWrites = 0
        var sourceClosureWrites = 0; var sourcePlays = 0
        val sdkCommands = mutableListOf<WireUuid>()
        var failOriginalClosure = failSourceClosure
        fun host(source: Boolean): PlaybackSessionHost {
            val changes = MutableStateFlow(0)
            return PlaybackSessionHost({ error("No legacy writer") }, changes, {
                val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build().also(queues::add)
                var ready = false
                lateinit var events: SessionPlayer.Events
                val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()
                val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
                    "getApplicationLooper" -> queue.applicationLooper
                    "getPlaybackLooper" -> queue.playbackLooper
                    "createMessage" -> queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
                    "getAvailableCommands" -> commands
                    "isCommandAvailable" -> commands.contains(args!![0] as Int)
                    "getPlaybackState" -> if (ready) Player.STATE_READY else Player.STATE_IDLE
                    "getCurrentPosition" -> 48000L
                    "getDuration" -> 100000L
                    "getVolume" -> 0.6f
                    "getPlayWhenReady", "isPlaying" -> false
                    "getPlayerError" -> null
                    "play" -> { if (source) sourcePlays++; null }
                    "pause" -> { if (source) sourcePauses++; events.changed(); events.paused(); null }
                    "hashCode" -> System.identityHashCode(self)
                    "equals" -> self === args?.get(0)
                    else -> null
                } } as ExoPlayer
                object : SessionPlayer {
                    override val media3 = native
                    override val positionMs = 48000L
                    override val durationMs = 100000L
                    override val playing = false
                    override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) {
                        if (source) sourceLoads++ else { destinationLoads++; assertEquals(60000L, playback.startPositionMs) }
                        ready = true; events.changed()
                    }
                    override fun listen(value: SessionPlayer.Events) { events = value }
                    override fun release() {}
                }
            }, ownerScope = backgroundScope).also(hosts::add)
        }
        val sourceHost = host(true); val destinationHost = host(false)
        fun ordinary(nativeHost: PlaybackSessionHost, owner: ReceiverEndpointIdentity, prefix: String): OrdinaryPlaybackOwner {
            val transport = object : OrdinaryViewingTransport {
                override val scope = owner
                override fun current() = true
                override suspend fun begin(body: String) = OrdinaryHttpResult.Success((rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding)
                override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                    sdkWrites++
                    check(cancelForInput && currentReceipt.get()?.state == TransferState.Cancelled || retireForInput && currentReceipt.get()?.state == TransferState.Expired)
                    val request = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(body)
                    sdkCommands += request.commandId
                    if (failCancelHeartbeat && sdkWrites == 1) return OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain)
                    return OrdinaryHttpResult.Success(OrdinaryViewingReceipt(request.commandId, viewingId, request.eventSequence,
                        request.expectedViewingRevision + 1, 1, 1, false, false))
                }
            }
            val file = OrdinaryViewingFileStore({ root.resolve(prefix).resolve("watch") }, Dispatchers.Unconfined)
            val watch = object : OrdinaryViewingStore by file {
                override suspend fun write(record: OrdinaryViewingRecord) {
                    if (prefix == "source" && record.transferOwnershipFact != null) {
                        sourceClosureWrites++
                        if (failOriginalClosure) { failOriginalClosure = false; throw java.io.IOException("Controlled original source ownership closure force failure") }
                    }
                    file.write(record)
                }
            }
            return OrdinaryPlaybackOwner(nativeHost, owner, transport, watch,
                backgroundScope, MutableStateFlow(0), { true }, { _, _ -> true }, { playback, hint ->
                    ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(playback.route, "https://example.test/unused", hint ?: playback.route.initialStartPositionMs, 60))
                }, { 60000 }, {}, {})
        }
        val sourceOwner = ordinary(sourceHost, endpoint, "source"); val destinationOwner = ordinary(destinationHost, destinationEndpoint, "destination")
        val sourceStore = ReceiverExecutionFileStore({ root.resolve("source/native") }, Dispatchers.Unconfined)
        val destinationStore = ReceiverExecutionFileStore({ root.resolve("destination/native") }, Dispatchers.Unconfined)
        fun enrollment(scope: ReceiverExecutionScope) = ReceiverEnrollmentFacts(scope.endpoint,
            ReceiverPresence(scope.incarnation, scope.endpoint.deviceSessionId, scope.endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), scope.controlEpoch, 3, null, issuedAt)
        val sourceFacts = enrollment(sourceScope); val destinationFacts = enrollment(destinationScope)
        lateinit var sourceSupervisor: ReceiverAuthoritySupervisor
        lateinit var sourceSession: ServiceReceiverSession
        sourceSupervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, facts ->
            sessions.filter { it.scope.endpoint == endpoint }.forEach { it.closePublication() }
            sourceSession = ServiceReceiverSession(sourceHost, scope, facts, sourceStore, backgroundScope, { true }, { 100 }, sourceOwner, { route },
                idleOrdinaryStartAvailable = { true }, transferAvailable = { true }, quiescedPredecessor = sourceSupervisor.transferSourcePredecessor(scope)).also(sessions::add)
            sourceSession.executor
        }
        lateinit var destinationSession: ServiceReceiverSession
        val destinationSupervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, facts ->
            destinationSession = ServiceReceiverSession(destinationHost, scope, facts, destinationStore, backgroundScope, { true }, { 100 }, destinationOwner, { route },
                idleOrdinaryStartAvailable = { true }, transferAvailable = { true }).also(sessions::add)
            destinationSession.executor
        }
        fun client(owner: ReceiverEndpointIdentity, name: String) = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin,
            owner.accountId.value, "login", "publication", owner.serverAuthSessionId.value, owner.deviceSessionId.value, owner.clientDeviceId.value),
            origin, name, { true }), OkHttpClient(), CompanionCommandJournal(root.resolve("$name/companion").toFile()))
        val sourceClient = client(endpoint, "source"); val destinationClient = client(destinationEndpoint, "destination")
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.path!!
                synchronized(requestPaths) { requestPaths += request.method + " " + path }
                return when {
                    path.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary),
                        listOf(ActionKind.Transfer, ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove), true, true, true, true, 64, 64, 30, 15)))
                    path.endsWith("/delivered") -> response(connectedJson.encodeToJsonElement(currentReceipt.get()!!))
                    path.endsWith("/authorize-source") -> {
                        assertEquals("Bearer source", request.getHeader("Authorization"))
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<AuthorizeTransferSource>(raw)
                        assertEquals(raw, runBlocking { sourceStore.read(sourceScope) }.transfers.single().authorizationJson)
                        assertEquals(0L, runBlocking { sourceStore.read(sourceScope) }.lastDispatchSequence)
                        val prior = currentReceipt.get()!!
                        val next = prior.copy(sequence = 2, state = TransferState.SourcePauseAuthorized, sourceExecutionId = rxId(25))
                        currentReceipt.set(next)
                        response(connectedJson.encodeToJsonElement<TransferReply>(TransferReply.Quiesce(next,
                            TransferQuiescePermit(prior.operationId, rxId(25), "2026-10-14T12:00:15Z", packet.snapshot.expected()))))
                    }
                    path.endsWith("/queue") -> response(connectedJson.encodeToJsonElement(QueueSnapshot(1, 7, emptyList(), emptyList(), null, false)))
                    path.endsWith("/source-quiesced") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<QuiescedTransferSource>(raw)
                        assertEquals(raw, runBlocking { sourceStore.read(sourceScope) }.transfers.single().sourceProofJson)
                        val heartbeat = connectedJson.decodeFromJsonElement<OrdinaryViewingObservationRequest>(packet.heartbeat.jsonObject.getValue("request"))
                        assertEquals(OrdinaryTerminal.Heartbeat, heartbeat.terminal); assertEquals(48000L, heartbeat.positionMs)
                        assertNotEquals(heartbeat.localEngineGeneration, packet.snapshot.fence.localGeneration)
                        assertNotEquals(heartbeat.eventSequence, packet.snapshot.position!!.eventSequence)
                        assertEquals(1L, packet.closedExecutor.dispatchBarrier); assertEquals(1L, packet.closedExecutor.drainedThrough)
                        val next = currentReceipt.get()!!.copy(sequence = 3, state = TransferState.SourcePausedObserved)
                        currentReceipt.set(next); response(connectedJson.encodeToJsonElement(next))
                    }
                    path.endsWith("/cancel") -> {
                        check(cancelForInput)
                        val packet = connectedJson.decodeFromString<CancelCommand>(request.body.readUtf8())
                        assertEquals(currentReceipt.get()!!.sequence, packet.expectedSequence)
                        val cancelled = currentReceipt.get()!!.copy(sequence = packet.expectedSequence + 1, state = TransferState.Cancelled, sourceOwnershipVerifiedAtClose = true)
                        currentReceipt.set(cancelled); response(connectedJson.encodeToJsonElement(cancelled))
                    }
                    path.endsWith("/prepare-destination") -> {
                        assertEquals("Bearer destination", request.getHeader("Authorization"))
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<PrepareTransferDestination>(raw)
                        assertEquals(raw, runBlocking { destinationStore.read(destinationScope) }.transfers.single().authorizationJson)
                        assertNull(destinationSession.publicationSnapshot()); assertEquals(0, destinationLoads)
                        val old = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding
                        val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(old.copy(deviceId = destinationEndpoint.clientDeviceId,
                            deliveryId = rxId(31), serverGeneration = old.serverGeneration + 1, revision = 6), 17, 60000)
                        val prior = currentReceipt.get()!!
                        val next = prior.copy(sequence = 4, state = TransferState.DestinationStartAuthorized, ownershipCommitted = true,
                            destinationExecutionId = rxId(32), sourceQueueRevision = 8, destinationQueueRevision = 12)
                        currentReceipt.set(next)
                        response(connectedJson.encodeToJsonElement<TransferReply>(TransferReply.Prepare(next,
                            TransferDestinationPermit(prior.operationId, prior.destinationOperationId, rxId(32), "2026-10-14T12:00:15Z", packet.runtime.expected(), prepared))))
                    }
                    path.endsWith("/observed") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<ObservedCommand>(raw)
                        val saved = runBlocking { destinationStore.read(destinationScope) }.records.single()
                        assertEquals(raw, saved.observedPacketJson); assertEquals(ReceiverExecutionStage.Observed, saved.stage)
                        assertEquals(48000L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
                        val next = currentReceipt.get()!!.copy(sequence = 5, state = TransferState.DestinationStarted, observed = packet.effect)
                        currentReceipt.set(next); response(connectedJson.encodeToJsonElement(next))
                    }
                    request.method == "GET" && path.contains("/transfers/") -> response(connectedJson.encodeToJsonElement(currentReceipt.get()!!))
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        suspend fun <T> actual(block: suspend () -> T): T {
            val pending = backgroundScope.async { block() }; runCurrent()
            val until = System.nanoTime() + 10_000_000_000L
            while (!pending.isCompleted && System.nanoTime() < until) { runCurrent(); Thread.sleep(5) }
            check(pending.isCompleted) { "Native/HTTP fixture did not settle" }
            return pending.await()
        }
        try {
            val sourcePlayback = (sourceOwner.begin(route) as OrdinaryStartResult.Issued).playback
            assertTrue(sourceOwner.launch(sourcePlayback)); runCurrent()
            sourceSupervisor.publish(endpoint); assertTrue(sourceSupervisor.enroll(sourceFacts))
            destinationSupervisor.publish(destinationEndpoint); assertTrue(destinationSupervisor.enroll(destinationFacts)); runCurrent()
            assertNotNull(actual { sourceSession.refreshPosition() })
            val sourceSnapshot = sourceSession.authorizationSnapshot()!!.snapshot
            val destinationSnapshot = destinationSession.authorizationSnapshot()!!.snapshot
            val operation = receiverUuidV7(Instant.parse(issuedAt).toEpochMilli())
            val original = SubmitTransfer(if (retireForInput) 2 else 1, operation, issuedAt, "2026-10-14T12:00:30Z", TransferEndpoint(rxId(22), 2, sourceSnapshot.expected(), 7),
                TransferEndpoint(rxId(23), 3, destinationSnapshot.expected(), 11), Placement.Now)
            val accepted = TransferReceipt(1, operation, rxId(24), 1, issuedAt, original.expiresAt, sourceScope.incarnation, destinationScope.incarnation,
                7, 11, TransferState.Accepted, false, false, null, null, null, null, null, null,
                if (retireForInput) ReliableTransferFacts(PlaybackSession(rxId(100), 1, endpoint.clientDeviceId, sourceScope.incarnation,
                    sourceSnapshot.context!!, 7), true, RuntimeState.Paused, SemanticTrackPreferences(null, null, true), TransferRecovery.None) else null)
            currentReceipt.set(accepted)
            assertTrue(sourceClient.capabilities() is CompanionHttpResult.Success); assertTrue(destinationClient.capabilities() is CompanionHttpResult.Success)
            val clock = CompanionServiceClock.capture(issuedAt, 100)
            val sourceBinding = ServiceTransferDeliveryBinding(endpoint, sourceClient, sourceSupervisor, { sourceSession }, clock, { 100 })
            val destinationBinding = ServiceTransferDeliveryBinding(destinationEndpoint, destinationClient, destinationSupervisor, { destinationSession }, clock, { 100 })
            val sourceDelivery = TransferDelivery(operation, "a".repeat(64), original, accepted)
            assertEquals(TransferState.SourcePausedObserved, actual { sourceBinding.onDelivery(sourceDelivery) }!!.state)
            assertNull(sourceBinding.lastFailure)
            assertEquals(0, sourcePauses); assertEquals(1, sourceLoads); assertEquals(0, destinationLoads); assertEquals(0, sdkWrites)
            assertTrue(sourceSupervisor.enroll(sourceFacts)); runCurrent()
            assertNotNull(sourceSession.scope.predecessorClosureWitness)
            assertNull(sourceSession.publicationSnapshot()) // Paused predecessor is not published before ownership is settled.
            if (retireForInput) {
                val prior = currentReceipt.get()!!
                val expired = prior.copy(sequence = 4, state = TransferState.Expired, reliable = prior.reliable!!.copy(
                    recovery = if (retirementProof) TransferRecovery.ChooseFreshPlayback else TransferRecovery.WaitForSourceClosure))
                currentReceipt.set(expired)
                assertEquals(expired, actual { sourceBinding.onDelivery(sourceDelivery.copy(receipt = expired)) })
                val watch = sourceOwner.recoverFacts(sourcePlayback.operationId)!!
                assertEquals(!retirementProof, sourceBinding.hasTransferringSource())
                assertEquals(retirementProof, sourceOwner.hasInstalledContext(sourcePlayback.context.issued))
                assertEquals(0, sourcePlays); assertEquals(0, sourcePauses); assertEquals(1, sourceLoads); assertEquals(0, destinationLoads)
                assertEquals(if (retirementProof) 1 else 0, sdkWrites)
                if (retirementProof) {
                    assertNull(watch.transferSourceExecutionId); assertNull(watch.pending)
                    assertEquals(expired, watch.retiredTransfers.single().receipt)
                    assertEquals(expired, sourceStore.read(sourceScope).records.single().transferFacts)
                    assertTrue(watch.cancelledTransfers.isEmpty()); assertNull(watch.transferOwnershipFact)
                    assertFalse(expired.sourceOwnershipVerifiedAtClose); assertNotNull(expired.sourceExecutionId)
                    assertEquals(RuntimeState.Paused, sourceSession.publicationSnapshot()!!.state)
                    val posts = synchronized(requestPaths) { requestPaths.count { it.startsWith("POST") } }
                    actual { sourceBinding.onDelivery(sourceDelivery.copy(receipt = expired)) }
                    assertEquals(1, sdkWrites); assertEquals(0, sourcePauses); assertEquals(0, sourcePlays)
                    assertEquals(posts, synchronized(requestPaths) { requestPaths.count { it.startsWith("POST") } })
                } else {
                    assertNotNull(watch.pending); assertNotNull(watch.transferSourceExecutionId)
                    assertTrue(watch.retiredTransfers.isEmpty()); assertNull(sourceSession.publicationSnapshot())
                }
                return@runTest
            }
            if (cancelForInput) {
                sourceHost.transferResolutionRequired = sourceBinding::hasTransferringSource
                sourceHost.resolveTransferForInput = sourceBinding::resolveSourceInput
                val remote = CompletableDeferred<Boolean>()
                assertTrue(sourceHost.dispatchOrdinary(completed = { remote.complete(it) }) { sourceHost.player!!.play() })
                assertEquals(0, sourcePlays); assertEquals(0, sourcePauses)
                val applied = actual { remote.await() }
                if (failCancelHeartbeat) {
                    assertFalse(applied)
                    assertTrue(sourceBinding.hasTransferringSource())
                    assertEquals(0, sourcePlays); assertEquals(0, sourcePauses)
                    val retried = CompletableDeferred<Boolean>()
                    assertTrue(sourceHost.dispatchOrdinary(completed = { retried.complete(it) }) { sourceHost.player!!.play() })
                        assertTrue(actual { retried.await() })
                    assertEquals(sdkCommands[0], sdkCommands[1])
                }
                else assertTrue("failure=${sourceBinding.lastFailure}; receipt=${currentReceipt.get()}; writes=$sdkWrites; watch=${sourceOwner.recoverFacts(sourcePlayback.operationId)}", applied)
                assertEquals(1, sourcePlays); assertEquals(0, sourcePauses)
                assertEquals(if (failCancelHeartbeat) 2 else 1, sdkWrites); assertEquals(1, sdkCommands.toSet().size); assertEquals(0, destinationLoads)
                assertEquals(TransferState.Cancelled, currentReceipt.get()!!.state)
                assertEquals(RuntimeState.Paused, sourceSession.publicationSnapshot()!!.state)
                val watch = sourceOwner.recoverFacts(sourcePlayback.operationId)!!
                assertEquals(OrdinaryJournalPhase.Installed, watch.phase)
                assertNull(watch.pending); assertNull(watch.transferSourceExecutionId)
                assertEquals(1, watch.cancelledTransfers.size)
                return@runTest
            }
            val destinationDelivery = TransferDelivery(accepted.destinationOperationId, "b".repeat(64), original, currentReceipt.get()!!)
            val destinationResult = actual { destinationBinding.onDelivery(destinationDelivery) }
            assertNull("Destination driver failure: ${destinationBinding.lastFailure}; loads=$destinationLoads; state=${destinationHost.state.value}; generation=${destinationHost.nativeGeneration}; context=${destinationHost.context}; native=${destinationHost.player?.playbackState}; accepts=${destinationHost.context?.let { destinationHost.acceptsExecution(destinationHost.launchId, it) }}; record=${destinationStore.read(destinationScope).records.singleOrNull()}", destinationBinding.lastFailure)
            assertEquals(TransferState.DestinationStarted, destinationResult!!.state)
            assertNull(destinationBinding.lastFailure)
            assertEquals(1, destinationLoads); assertEquals(2, queues.size)
            assertEquals((currentReceipt.get()!!.observed as ObservedEffect.Started).context, destinationSession.publicationSnapshot()!!.context)
            if (failSourceClosure) {
                val posts = synchronized(requestPaths) { requestPaths.count { it.startsWith("POST") } }
                assertNull(actual { sourceBinding.onDelivery(sourceDelivery.copy(receipt = currentReceipt.get()!!)) })
                assertEquals("transfer_source_release_unconfirmed", sourceBinding.lastFailure!!.code)
                val held = sourceOwner.recoverFacts(sourcePlayback.operationId)!!
                assertEquals(OrdinaryJournalPhase.Installed, held.phase); assertNotNull(held.pending); assertNull(held.transferOwnershipFact)
                assertNotNull(sourceHost.context); assertNull(sourceSession.publicationSnapshot()); assertEquals(1, sourceClosureWrites)
                assertEquals(TransferState.DestinationStarted, actual { sourceBinding.retryOriginalObservation(original.operationId) }!!.state)
                assertNull(sourceBinding.lastFailure); assertEquals(2, sourceClosureWrites)
                assertEquals(posts, synchronized(requestPaths) { requestPaths.count { it.startsWith("POST") } })
                assertEquals(0, sourcePauses); assertEquals(1, sourceLoads); assertEquals(1, destinationLoads); assertEquals(0, sdkWrites)
                actual { sourceBinding.retryOriginalObservation(original.operationId) }
                assertEquals(2, sourceClosureWrites)
            } else assertEquals(TransferState.DestinationStarted, actual { sourceBinding.onDelivery(sourceDelivery.copy(receipt = currentReceipt.get()!!)) }!!.state)
            runCurrent()
            assertNull(sourceBinding.lastFailure); assertNull(sourceHost.context)
            assertEquals(RuntimeState.Idle, sourceSession.publicationSnapshot()!!.state)
            val watch = sourceOwner.recoverFacts(sourcePlayback.operationId)!!
            assertEquals(OrdinaryJournalPhase.Closed, watch.phase); assertNull(watch.lastReceipt); assertNotNull(watch.transferOwnershipFact)
            val targetWatch = destinationOwner.recoverFacts(accepted.destinationOperationId)!!
            assertEquals(17L, targetWatch.reporterRevision); assertEquals(watch.binding!!.viewingId, targetWatch.binding!!.viewingId)
            assertNotEquals(watch.binding!!.deliveryId, targetWatch.binding!!.deliveryId)
            val effectsBefore = synchronized(requestPaths) { requestPaths.count { it.startsWith("POST") } }
            actual { destinationBinding.onDelivery(destinationDelivery.copy(receipt = currentReceipt.get()!!)) }
            actual { sourceBinding.onDelivery(sourceDelivery.copy(receipt = currentReceipt.get()!!)) }
            actual { destinationBinding.retryOriginalObservation(accepted.destinationOperationId) }
            assertEquals(effectsBefore, synchronized(requestPaths) { requestPaths.count { it.startsWith("POST") } })
            assertEquals(0, sourcePauses); assertEquals(1, sourceLoads); assertEquals(1, destinationLoads); assertEquals(0, sdkWrites)
            assertEquals(1L, sourceStore.read(sourceScope).lastDispatchSequence)
            assertEquals(1L, destinationStore.read(destinationScope).lastDispatchSequence)
            sourceSession.executor.fence(); sourceSession.executor.drain(); destinationSession.executor.fence(); destinationSession.executor.drain()
        } finally { sessions.forEach { it.closePublication() }; hosts.forEach { it.finish(authorized = false); it.close() }; queues.forEach { it.release() }; server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
