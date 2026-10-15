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
import java.nio.file.*
import java.util.concurrent.atomic.AtomicReference

/** Actual service/producer/client and Media3 queue joins; native queried state is controlled, no decoder/device claim. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ServiceOrdinaryChannelReplacementBindingTest {
    @Test fun originalOrdinaryStopSettlesBeforeTheFirstPersonalChannelLoadsAndForceRetryKeepsThatPermit() = exercise(false)
    @Test fun finiteCanonicalNeedsAttentionClosesOnlyTheOriginalOrdinaryStopWithoutTargetDispatch() = exercise(true)
    private fun exercise(noLoad: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "next-episode-")
        val server = MockWebServer().also { it.start() }
        val origin = server.url("/").toString().trimEnd('/')
        val issuedAt = "2026-10-14T12:00:00Z"
        val channelAuthority = channelBinding(origin)
        val endpoint = ReceiverEndpointIdentity(origin, WireUuid(channelAuthority.route.identity.serverId), WireUuid(channelAuthority.route.identity.accountId),
            rxId(3), WireUuid(channelAuthority.deviceId), rxId(6), rxId(7))
        val targetKind = if (noLoad) ContextKind.FiniteChannel else ContextKind.PersonalChannel
        val action = Action.PlaySelected(if (noLoad) StartTarget.FiniteChannel(WireUuid(CH_CHANNEL))
            else StartTarget.PersonalChannel(WireUuid(CH_CHANNEL)), Placement.Now)
        val sourceBinding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(
            deviceId = endpoint.clientDeviceId, mediaId = MediaId(MediaId.Kind.Episode, rxId(10)), canonicalMediaKey = com.ferrex.android.core.companion.wire.CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 99, 2, 4))
        val targetBinding = sourceBinding.copy(viewingId = rxId(31), mediaId = MediaId(MediaId.Kind.Episode, WireUuid(CH_MEDIA)), deliveryId = rxId(33),
            canonicalMediaKey = com.ferrex.android.core.companion.wire.CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 99, 2, 5), revision = 6)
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
                    if (source) sourceLoads++ else { targetLoads++; assertEquals(60000L, playback.startPositionMs) }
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
        var watchForceFailures = if (!noLoad) 1 else 0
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
        val nextTicket = personalTicket().copy(ticket = finiteTicket().copy(resume_position_ms = 60000))
        var mode = ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(channelAuthority))))
        val delegate = FakeChannelTransport().apply { answer = { error("No normal channel command belongs to ordinary source replacement") } }
        val channels = ChannelRuntimeControllerBinding(host, object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(mode)
        }, MemoryChannelStore(), backgroundScope, { true }, changes, { 60000 }, { targetRoute }, { _, route, hint ->
            ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", hint ?: 0, 60))
        }, { _, _, _ -> }, {}, {}, { 100 })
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
        var sourceOperation: WireUuid? = null
        var installedCallbacks = 0
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, facts ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, facts, store, backgroundScope, { true }, { 100 }, owner, { media ->
                resolved += media
                if (media == targetBinding.mediaId) targetRoute else null
            }, idleOrdinaryStartAvailable = { true }, predecessor = supervisor.ordinarySourcePredecessor(scope), channels = channels,
                idleChannelStartAvailable = { it == targetKind }, ordinaryChannelNowAvailable = { it == targetKind },
                prepareOrdinaryTarget = { media ->
                    preparedTargets += media; assertEquals(targetBinding.mediaId, media); assertEquals(0, targetLoads)
                    val inventory = store.read(scope)
                    assertTrue(inventory.records.isEmpty()); assertEquals(0L, inventory.lastDispatchSequence); assertNull(inventory.executorInstanceId)
                    assertNotNull(inventory.replacementRequests.single().sourceSettledReceipt)
                    assertEquals(OrdinaryJournalPhase.Closed, owner.recoverFacts(requireNotNull(sourceOperation))!!.phase)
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
                    path.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1,
                        listOf(ContextKind.Ordinary, ContextKind.FiniteChannel, ContextKind.PersonalChannel), listOf(ActionKind.PlaySelected),
                        true, true, true, false, 64, 64, 30, 15)))
                    path.endsWith("/delivered") -> response(connectedJson.encodeToJsonElement(latest.get()!!))
                    path.endsWith("/authorize") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<AuthorizeCommand>(raw)
                        val saved = runBlocking { store.read(sourceScope) }
                        assertEquals(raw, saved.sourceAuthorizations.single().body); assertEquals(0L, saved.lastDispatchSequence)
                        assertTrue(targetKind in packet.snapshot.capabilities.contexts); assertTrue(ContextKind.Ordinary in packet.snapshot.capabilities.contexts)
                        assertEquals(0, sourcePauses)
                        val permit = ExecutionPermit(rxId(41), latest.get()!!.operationId, "2026-10-14T12:00:15Z", packet.snapshot.expected(), action, null)
                        sourcePermit.set(permit); latest.set(latest.get()!!.copy(sequence = 2, execution = Execution.Authorized, executionId = permit.executionId))
                        response(connectedJson.encodeToJsonElement(permit))
                    }
                    path.endsWith("/enrollment") -> {
                        assertEquals(1, sourcePauses); assertEquals(0, targetLoads)
                        response(connectedJson.encodeToJsonElement(enrollment))
                    }
                    path.endsWith("/authorize-channel-replacement") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(raw)
                        assertEquals(raw, runBlocking { store.read(current.scope) }.replacementRequests.single().body)
                        assertEquals(1L, packet.closedExecutor.dispatchBarrier); assertEquals(packet.closedExecutor.dispatchBarrier, packet.closedExecutor.drainedThrough)
                        val stop = connectedJson.decodeFromJsonElement<OrdinaryViewingObservationRequest>(packet.stopped.jsonObject.getValue("request"))
                        assertEquals(OrdinaryTerminal.Stop, stop.terminal); assertEquals(48000L, stop.positionMs); assertEquals(100000L, stop.durationMs)
                        assertNotEquals(stop.localEngineGeneration, packet.sourceSnapshot.fence.localGeneration)
                        assertNotEquals(stop.eventSequence, packet.sourceSnapshot.position!!.eventSequence)
                        assertEquals(sourcePermit.get()!!.executionId, packet.sourceExecutionId); assertTrue(packet.validFor(sourcePermit.get()!!))
                        assertNull(current.publicationSnapshot()); assertEquals(2, queues.size); assertEquals(0, targetLoads)
                        if (noLoad) {
                            val receipt = latest.get()!!.copy(sequence = 3, execution = Execution.Observed, reason = "replacement_source_closed_channel_needs_attention")
                            latest.set(receipt)
                            response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Facts(receipt, ChannelStartOutcome.NeedsAttention)))
                        } else {
                            mode = ChannelModeResponse(ChannelMode(10, CH_CHANNEL, CH_DEVICE, 3),
                                listOf(ChannelSessionDocument.Personal(personalSession(channelAuthority, nextTicket, 10))))
                            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.PersonalChannel(10, 10,
                                connectedJson.decodeFromString<PersonalChannelPlaybackTicket>(channelJson.encodeToString(nextTicket)), 17, 60000)
                            val permit = ExecutionPermit(rxId(42), latest.get()!!.operationId, "2026-10-14T12:00:15Z", packet.runtime.expected(), action, prepared)
                            targetPermit.set(permit)
                            val receipt = latest.get()!!.copy(sequence = 3, executionId = permit.executionId, reason = "replacement_source_closed_before_load")
                            latest.set(receipt)
                            response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Prepare(receipt, permit)))
                        }
                    }
                    path.endsWith("/observed") -> {
                        val raw = request.body.readUtf8(); val packet = connectedJson.decodeFromString<ObservedCommand>(raw)
                        val saved = runBlocking { store.read(current.scope) }.records.single()
                        assertEquals(raw, saved.observedPacketJson); assertEquals(ReceiverAuthorizationKind.OrdinaryReplacement, saved.authorizationKind)
                        assertEquals(730L, (packet.effect as ObservedEffect.Started).firstPosition!!.positionMs)
                        assertEquals(targetPermit.get()!!.prepared!!.issuedContext(), packet.snapshot.context)
                        val receipt = latest.get()!!.copy(sequence = 4, execution = Execution.Observed, observed = packet.effect)
                        latest.set(receipt); observedPosts++
                        response(connectedJson.encodeToJsonElement(receipt))
                    }
                    path.endsWith("/selected") -> response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Facts(latest.get()!!,
                        if (noLoad) ChannelStartOutcome.NeedsAttention else ChannelStartOutcome.Prepared)))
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
            channels.controller.bind(channelAuthority); runCurrent()
            val source = (owner.begin(route) as OrdinaryStartResult.Issued).playback
            sourceOperation = source.operationId
            assertTrue(owner.launch(source)); runCurrent()
            supervisor.publish(endpoint); assertTrue(supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, enrollment)))
            actual { current.refreshPosition() }
            val snapshot = current.authorizationSnapshot()!!.snapshot
            latest.set(CommandReceipt(1, rxId(44), 1, issuedAt, "2026-10-14T12:00:30Z", snapshot.expected(), action, Execution.Pending, null, null, null))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            val binding = ServiceOrdinaryNextEpisodeBinding(endpoint, client, supervisor, { current }, CompanionServiceClock.capture(issuedAt, 100), { 100 },
                ordinaryInstalled = { installedCallbacks++ })
            val delivery = CommandDelivery(1, latest.get()!!, "a".repeat(64))
            var result = actual { binding.onDelivery(delivery) }
            assertNull("Controlled HTTP assertion: ${serverError.get()}", serverError.get())
            if (!noLoad) {
                assertEquals("ordinary_next_source_watch_closure_unconfirmed", binding.lastFailure?.code)
                assertEquals(0, targetLoads); assertTrue(preparedTargets.isEmpty()); assertNull(current.publicationSnapshot())
                val metadata = store.read(current.scope)
                assertTrue(metadata.records.isEmpty()); assertNotNull(metadata.replacementRequests.single().firstResult?.permitJson)
                val cold = ReceiverNativeExecutor(current.scope, store, object : ReceiverNativePort {
                    override fun snapshot(): ReceiverSnapshot? = null
                    override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("Cold response is factual")
                    override suspend fun joinDispatchBarrier() {}
                }, backgroundScope, { true }, { 100 })
                assertFalse(cold.initialize())
                result = actual { binding.retryOriginalPreparedExecution(delivery.receipt.operationId) }
                assertEquals(1, targetLoads); assertEquals(1, installedCallbacks); assertEquals(1, observedPosts)
                assertEquals(listOf(targetBinding.mediaId), preparedTargets)
                assertEquals(targetPermit.get()!!.prepared!!.issuedContext(), current.publicationSnapshot()!!.context)
                assertNull(owner.recoverFacts(delivery.receipt.operationId))
            } else {
                assertEquals(0, targetLoads); assertEquals(0, observedPosts); assertEquals(0, installedCallbacks); assertTrue(preparedTargets.isEmpty())
                val metadata = store.read(current.scope)
                assertTrue(metadata.records.isEmpty()); assertNull(metadata.executorInstanceId); assertEquals(0L, metadata.lastDispatchSequence)
                assertEquals(ChannelStartOutcome.NeedsAttention, metadata.replacementRequests.single().firstResult?.noLoadOutcome)
                assertNotNull(metadata.replacementRequests.single().sourceSettledReceipt)
                assertEquals(RuntimeState.Idle, current.publicationSnapshot()!!.state)
            }
            assertNull("Native phase: ${binding.lastFailure}", binding.lastFailure)
            assertEquals(Execution.Observed, result!!.execution); assertEquals(action, result.action)
            val watch = owner.recoverFacts(source.operationId)!!
            assertEquals(OrdinaryJournalPhase.Closed, watch.phase); assertNull(watch.pending)
            assertEquals(OrdinaryTerminal.Stop, watch.terminalIntent!!.terminal)
            assertEquals(if (noLoad) ChannelStartOutcome.NeedsAttention else null, watch.replacementSourceFact!!.noLoadOutcome)
            assertEquals(1, begins); assertEquals(0, sdkObservations); assertEquals(1, sourcePauses); assertEquals(1, sourceLoads)
            val before = synchronized(paths) { paths.count { it.startsWith("POST") } }
            actual { binding.onDelivery(delivery.copy(receipt = latest.get()!!)) }
            actual { binding.retryOriginalPreparedExecution(delivery.receipt.operationId) }
            assertEquals(before, synchronized(paths) { paths.count { it.startsWith("POST") } })
            assertEquals(1, synchronized(paths) { paths.count { it.endsWith("/authorize-channel-replacement") } })
            assertEquals(0, synchronized(paths) { paths.count { it.endsWith("/authorize-ordinary-replacement") } })
            current.executor.fence(); val closed = actual { current.executor.drain() }
            if (noLoad) {
                val original = store.read(current.scope).replacementRequests.single()
                val id = CompanionRequestIdentity.issue(CompanionServiceClock.capture(issuedAt, 100), 100)
                val retirement = RetireReceiverCommand(1, WireUuid(id.id), id.issuedAt, endpoint.serverAuthSessionId,
                    sourcePermit.get()!!.executionId, original.request().runtime.fence,
                    RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
                assertNull(current.executor.captureOrdinaryReplacementTargetMetadataRetirement(closed, delivery.receipt.operationId,
                    connectedJson.encodeToString(retirement), latest.get()))
                assertNull(store.read(current.scope).replacementRequests.single().retirement)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/retire-receiver") } })
            }
        } finally {
            sessions.forEach { it.closePublication() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }
            server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
