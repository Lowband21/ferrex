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
import java.time.Instant
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ChannelTransferDeliveryBindingTest {
    @Test fun originalPersonalCheckpointMovesBetweenTheActualPairedServiceOwnersWithoutNormalSdkHttp() = exercise(false)
    @Test fun cancelledPersonalTransferReturnsOriginalCheckpointToItsOnlyChannelOwnerBeforeInput() = exercise(true)
    private fun exercise(cancelForInput: Boolean) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "channel-transfer-")
        val server = MockWebServer().also { it.start() }
        val origin = server.url("/").toString().trimEnd('/')
        val issuedAt = "2026-10-14T12:00:00Z"
        val sourceChannelBinding = channelBinding(origin)
        val destinationChannelBinding = sourceChannelBinding.copy(deviceId = rxId(18).value)
        val endpoint = ReceiverEndpointIdentity(origin, WireUuid(sourceChannelBinding.route.identity.serverId), WireUuid(sourceChannelBinding.route.identity.accountId),
            rxId(3), WireUuid(sourceChannelBinding.deviceId), rxId(6), rxId(7))
        val destinationEndpoint = endpoint.copy(clientDeviceId = rxId(18), deviceSessionId = rxId(19), serverAuthSessionId = rxId(20))
        val sourceScope = ReceiverExecutionScope(endpoint, rxId(8), 4)
        val destinationScope = ReceiverExecutionScope(destinationEndpoint, rxId(21), 6)
        val queues = mutableListOf<ExoPlayer>(); val hosts = mutableListOf<PlaybackSessionHost>(); val sessions = mutableListOf<ServiceReceiverSession>()
        val paths = mutableListOf<String>(); val receipt = AtomicReference<TransferReceipt?>()
        var sourceLoads = 0; var destinationLoads = 0; var pauses = 0; var plays = 0; var commits = 0
        lateinit var sourceEvents: SessionPlayer.Events
        fun host(source: Boolean): PlaybackSessionHost {
            val changes = MutableStateFlow(0)
            return PlaybackSessionHost({ error("No ordinary fallback") }, changes, {
                val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build().also(queues::add)
                var ready = false
                var nativePlaying = false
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
                    "getPlayWhenReady", "isPlaying" -> nativePlaying
                    "getPlayerError" -> null
                    "pause" -> { if (source) pauses++; nativePlaying = false; events.changed(); events.paused(); null }
                    "play" -> { if (source) plays++; nativePlaying = true; events.changed(); null }
                    "hashCode" -> System.identityHashCode(self)
                    "equals" -> self === args?.get(0)
                    else -> null
                } } as ExoPlayer
                object : SessionPlayer {
                    override val media3 = native
                    override val positionMs = 48000L
                    override val durationMs = 100000L
                    override val playing get() = nativePlaying
                    override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) {
                        if (source) sourceLoads++ else { destinationLoads++; assertEquals(60000L, playback.startPositionMs) }
                        ready = true; events.changed()
                    }
                    override fun listen(value: SessionPlayer.Events) { events = value; if (source) sourceEvents = value }
                    override fun release() {}
                }
            }, ownerScope = backgroundScope).also(hosts::add)
        }
        val sourceHost = host(true); val destinationHost = host(false)
        var sourceMode = ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(sourceChannelBinding, revision = 7))))
        var destinationMode = ChannelModeResponse(ChannelMode(3, null, null, 3), emptyList())
        val sourceSdk = FakeChannelTransport(); val destinationSdk = FakeChannelTransport()
        val sourceMemory = MemoryChannelStore(); val destinationMemory = MemoryChannelStore()
        val forced = mutableListOf<ChannelPendingRecord>()
        fun channels(source: Boolean): ChannelRuntimeControllerBinding {
            val delegate = if (source) sourceSdk else destinationSdk
            val memory = if (source) sourceMemory else destinationMemory
            val transport = object : ChannelTransport by delegate {
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(if (source) sourceMode else destinationMode)
            }
            val pending = object : ChannelPendingStore by memory {
                override suspend fun write(record: ChannelPendingRecord) { memory.write(record); if (source) forced += record }
            }
            return ChannelRuntimeControllerBinding(if (source) sourceHost else destinationHost, transport, pending, backgroundScope, { true }, MutableStateFlow(0),
                { 60000 }, { PlaybackRouteContract("file", CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") },
                { _, route, hint -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", hint ?: 700, 60)) },
                { _, _, value -> if (source && value is ChannelMutationValue.Command) sourceMode = ChannelModeResponse(value.value.mode, listOfNotNull(value.value.session)) }, {}, {}, { 100 })
        }
        val sourceChannels = channels(true); val destinationChannels = channels(false)
        val checkpointGate = CompletableDeferred<Unit>()
        var sdkRevision = 7L
        sourceSdk.answer = { mutation ->
            val body = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
            val checkpoint = body.command is PersonalCommand.Checkpoint
            assertTrue(checkpoint || body.command is PersonalCommand.Resume)
            if (checkpoint) checkpointGate.await()
            val revision = ++sdkRevision
            val session = personalSession(sourceChannelBinding, revision = revision)
            ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(revision, CH_CHANNEL, CH_DEVICE, 3),
                ChannelSessionDocument.Personal(session), if (checkpoint) null else ChannelDirective.Personal(session.ticket!!),
                ChannelCommandReceipt(mutation.operationId, revision, revision, false, true))))
        }
        destinationSdk.answer = { error("Fresh Services destination must not send SDK Start/Resume/Checkpoint") }
        val sourceStore = ReceiverExecutionFileStore({ root.resolve("source/native") }, Dispatchers.Unconfined)
        val destinationStore = ReceiverExecutionFileStore({ root.resolve("destination/native") }, Dispatchers.Unconfined)
        fun facts(scope: ReceiverExecutionScope) = ReceiverEnrollmentFacts(scope.endpoint, ReceiverPresence(scope.incarnation, scope.endpoint.deviceSessionId,
            scope.endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh), scope.controlEpoch, 3, null, issuedAt)
        lateinit var sourceSupervisor: ReceiverAuthoritySupervisor; lateinit var sourceSession: ServiceReceiverSession
        sourceSupervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, admitted ->
            sessions.filter { it.scope.endpoint == endpoint }.forEach { it.closePublication() }
            sourceSession = ServiceReceiverSession(sourceHost, scope, admitted, sourceStore, backgroundScope, { true }, { 100 }, null, { null },
                channels = sourceChannels, idleChannelStartAvailable = { true }, transferAvailable = { true },
                quiescedPredecessor = sourceSupervisor.transferSourcePredecessor(scope)).also(sessions::add)
            sourceSession.executor
        }
        lateinit var destinationSession: ServiceReceiverSession
        val destinationSupervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, admitted ->
            destinationSession = ServiceReceiverSession(destinationHost, scope, admitted, destinationStore, backgroundScope, { true }, { 100 }, null, { null },
                channels = destinationChannels, idleChannelStartAvailable = { true }, transferAvailable = { true }).also(sessions::add)
            destinationSession.executor
        }
        fun client(owner: ReceiverEndpointIdentity, name: String) = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, owner.accountId.value,
            "login", "publication", owner.serverAuthSessionId.value, owner.deviceSessionId.value, owner.clientDeviceId.value), origin, name, { true }),
            OkHttpClient(), CompanionCommandJournal(root.resolve("$name/companion").toFile()))
        val sourceClient = client(endpoint, "source"); val destinationClient = client(destinationEndpoint, "destination")
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.path!!; synchronized(paths) { paths += request.method + " " + path }
                return when {
                    path.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1, listOf(ContextKind.PersonalChannel),
                        listOf(ActionKind.Transfer, ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove), true, true, true, true, 64, 64, 30, 15)))
                    path.endsWith("/delivered") -> response(connectedJson.encodeToJsonElement(receipt.get()!!))
                    path.endsWith("/authorize-source") -> {
                        val raw = request.body.readUtf8(); val body = connectedJson.decodeFromString<AuthorizeTransferSource>(raw)
                        assertEquals(raw, runBlocking { sourceStore.read(sourceScope) }.transfers.single().authorizationJson)
                        val prior = receipt.get()!!; val next = prior.copy(sequence = 2, state = TransferState.SourcePauseAuthorized, sourceExecutionId = rxId(25))
                        receipt.set(next); response(connectedJson.encodeToJsonElement<TransferReply>(TransferReply.Quiesce(next,
                            TransferQuiescePermit(prior.operationId, rxId(25), "2026-10-14T12:00:15Z", body.snapshot.expected()))))
                    }
                    path.endsWith("/queue") -> response(connectedJson.encodeToJsonElement(QueueSnapshot(1, 7, emptyList(), emptyList(), null, false)))
                    path.endsWith("/source-quiesced") -> {
                        val raw = request.body.readUtf8(); val body = connectedJson.decodeFromString<QuiescedTransferSource>(raw)
                        assertEquals(raw, runBlocking { sourceStore.read(sourceScope) }.transfers.single().sourceProofJson)
                        val pending = sourceMemory.records.values.single()
                        assertEquals(ChannelSourcePurpose.Checkpoint, pending.source!!.purpose); assertEquals(ChannelSourcePhase.External, pending.source!!.phase)
                        assertEquals(receipt.get()!!.operationId.value, pending.source!!.operationId)
                        assertEquals(ChannelSourceAction(pending).identifiedObservationJson, body.heartbeat.toString())
                        val sdk = channelJson.decodeFromString<PersonalCommandRequest>(pending.mutation.body)
                        val sample = (sdk.command as PersonalCommand.Checkpoint).observation
                        assertEquals(personalTicket(), sample.ticket); assertEquals(48000L, sample.position_ms)
                        assertEquals(2L, sample.event_sequence)
                        assertNotEquals(sample.local_engine_generation, body.snapshot.fence.localGeneration)
                        assertEquals(1L, body.closedExecutor.dispatchBarrier); assertEquals(1L, body.closedExecutor.drainedThrough)
                        val next = receipt.get()!!.copy(sequence = 3, state = TransferState.SourcePausedObserved)
                        receipt.set(next); response(connectedJson.encodeToJsonElement(next))
                    }
                    path.endsWith("/cancel") -> {
                        check(cancelForInput)
                        val body = connectedJson.decodeFromString<CancelCommand>(request.body.readUtf8())
                        assertEquals(receipt.get()!!.sequence, body.expectedSequence)
                        val cancelled = receipt.get()!!.copy(sequence = body.expectedSequence + 1, state = TransferState.Cancelled, sourceOwnershipVerifiedAtClose = true)
                        receipt.set(cancelled); response(connectedJson.encodeToJsonElement(cancelled))
                    }
                    path.endsWith("/prepare-destination") -> {
                        val raw = request.body.readUtf8(); val body = connectedJson.decodeFromString<PrepareTransferDestination>(raw)
                        assertEquals(raw, runBlocking { destinationStore.read(destinationScope) }.transfers.single().authorizationJson)
                        val ticket = personalTicket().copy(ticket = finiteTicket().copy(directive_id = CH_SOURCE, server_generation = 4))
                        destinationMode = ChannelModeResponse(ChannelMode(9, CH_CHANNEL, destinationChannelBinding.deviceId, 4),
                            listOf(ChannelSessionDocument.Personal(personalSession(destinationChannelBinding, ticket, 9))))
                        val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.PersonalChannel(9, 9,
                            connectedJson.decodeFromString<PersonalChannelPlaybackTicket>(connectedJson.encodeToString(ticket)), 17, 60000)
                        val prior = receipt.get()!!; val next = prior.copy(sequence = 4, state = TransferState.DestinationStartAuthorized,
                            ownershipCommitted = true, destinationExecutionId = rxId(32), sourceQueueRevision = 8, destinationQueueRevision = 12)
                        receipt.set(next); response(connectedJson.encodeToJsonElement<TransferReply>(TransferReply.Prepare(next,
                            TransferDestinationPermit(prior.operationId, prior.destinationOperationId, rxId(32), "2026-10-14T12:00:15Z", body.runtime.expected(), prepared))))
                    }
                    path.endsWith("/observed") -> {
                        val body = connectedJson.decodeFromString<ObservedCommand>(request.body.readUtf8())
                        assertEquals(48000L, (body.effect as ObservedEffect.Started).firstPosition!!.positionMs)
                        val next = receipt.get()!!.copy(sequence = 5, state = TransferState.DestinationStarted, observed = body.effect)
                        receipt.set(next); response(connectedJson.encodeToJsonElement(next))
                    }
                    request.method == "GET" && path.contains("/transfers/") -> response(connectedJson.encodeToJsonElement(receipt.get()!!))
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
            sourceChannels.controller.bind(sourceChannelBinding); destinationChannels.controller.bind(destinationChannelBinding); runCurrent()
            assertTrue(sourceChannels.controller.personal(sourceChannelBinding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
            sourceSupervisor.publish(endpoint); assertTrue(sourceSupervisor.enroll(facts(sourceScope)))
            destinationSupervisor.publish(destinationEndpoint); assertTrue(destinationSupervisor.enroll(facts(destinationScope))); runCurrent()
            assertTrue(actual { sourceClient.capabilities() } is CompanionHttpResult.Success)
            assertTrue(actual { destinationClient.capabilities() } is CompanionHttpResult.Success)
            val clock = CompanionServiceClock.capture(issuedAt, 100)
            sourceChannels.installReceiverSourceOwner(ChannelReceiverSourceBinding(endpoint, sourceClient, sourceSupervisor, { sourceSession }, sourceChannels,
                clock, { 100 }, { commits++ }))
            assertNotNull(actual { sourceSession.refreshPosition() })
            val sourceSnapshot = sourceSession.authorizationSnapshot()!!.snapshot
            assertTrue(ActionKind.Transfer in sourceSnapshot.capabilities.actions)
            assertFalse(ContextKind.Ordinary in sourceSnapshot.capabilities.contexts)
            val original = SubmitTransfer(1, receiverUuidV7(Instant.parse(issuedAt).toEpochMilli()), issuedAt, "2026-10-14T12:00:30Z",
                TransferEndpoint(rxId(22), 2, sourceSnapshot.expected(), 7), TransferEndpoint(rxId(23), 3, destinationSession.authorizationSnapshot()!!.snapshot.expected(), 11), Placement.Now)
            val accepted = TransferReceipt(1, original.operationId, rxId(24), 1, issuedAt, original.expiresAt, sourceScope.incarnation, destinationScope.incarnation,
                7, 11, TransferState.Accepted, false, false, null, null, null, null, null, null)
            receipt.set(accepted)
            val sourceBinding = ServiceTransferDeliveryBinding(endpoint, sourceClient, sourceSupervisor, { sourceSession }, clock, { 100 })
            val destinationBinding = ServiceTransferDeliveryBinding(destinationEndpoint, destinationClient, destinationSupervisor, { destinationSession }, clock, { 100 })
            val sourceDelivery = TransferDelivery(original.operationId, "a".repeat(64), original, accepted)
            sourceEvents.paused(); runCurrent()
            assertNotNull(sourceChannels.controller.admittedState().pending)
            assertEquals(TransferState.Accepted, actual { sourceBinding.onDelivery(sourceDelivery) }?.state)
            assertEquals("transfer_source_not_ready", sourceBinding.lastFailure!!.code)
            assertTrue(sourceStore.read(sourceScope).transfers.isEmpty()); assertEquals(0, pauses)
            assertEquals(0, synchronized(paths) { paths.count { it.endsWith("/authorize-source") } })
            checkpointGate.complete(Unit); runCurrent()
            assertEquals("Source failure: ${sourceBinding.lastFailure}", TransferState.SourcePausedObserved, actual { sourceBinding.onDelivery(sourceDelivery) }?.state)
            assertNull(sourceBinding.lastFailure); assertEquals(1, pauses); assertEquals(1, sourceLoads); assertEquals(0, destinationLoads)
            assertEquals(2, sourceSdk.mutations.size); assertTrue(destinationSdk.mutations.isEmpty())
            assertTrue(sourceSupervisor.enroll(facts(sourceScope))); runCurrent(); assertNull(sourceSession.publicationSnapshot())
            if (cancelForInput) {
                val held = sourceMemory.records.values.single().mutation
                sourceHost.transferResolutionRequired = sourceBinding::hasTransferringSource
                sourceHost.resolveTransferForInput = sourceBinding::resolveSourceInput
                val applied = CompletableDeferred<Boolean>()
                assertTrue(sourceHost.dispatchOrdinary(completed = { applied.complete(it) }) { sourceHost.player!!.play() })
                sourceHost.screenPlayer!!.pause()
                assertTrue("failure=${sourceBinding.lastFailure}; receipt=${receipt.get()}; pending=${sourceChannels.controller.admittedState().pending}; mutations=${sourceSdk.mutations.map { it.body }}; snapshot=${sourceSession.publicationSnapshot()}", actual { applied.await() }); runCurrent()
                assertEquals(1, plays); assertEquals(2, pauses)
                assertEquals(1, sourceLoads); assertEquals(0, destinationLoads); assertEquals(0, commits)
                assertEquals(TransferState.Cancelled, receipt.get()!!.state)
                assertEquals(4, sourceSdk.mutations.size)
                assertEquals(held.body, sourceSdk.mutations[2].body)
                assertEquals(4, sourceSdk.mutations.map { it.operationId }.toSet().size)
                assertTrue(sourceMemory.records.isEmpty()); assertTrue(destinationSdk.mutations.isEmpty())
                assertEquals(RuntimeState.Paused, sourceSession.publicationSnapshot()!!.state)
                assertFalse(sourceBinding.hasTransferringSource())
                return@runTest
            }
            val target = TransferDelivery(accepted.destinationOperationId, "b".repeat(64), original, receipt.get()!!)
            assertEquals(TransferState.DestinationStarted, actual { destinationBinding.onDelivery(target) }?.state)
            assertNull(destinationBinding.lastFailure); assertEquals(1, destinationLoads)
            sourceMode = ChannelModeResponse(ChannelMode(9, null, null, 4), emptyList())
            assertEquals(TransferState.DestinationStarted, actual { sourceBinding.onDelivery(sourceDelivery.copy(receipt = receipt.get()!!)) }?.state)
            runCurrent(); assertNull(sourceBinding.lastFailure); assertEquals(1, commits); assertTrue(sourceMemory.records.isEmpty())
            assertEquals(ChannelSourcePhase.Canonical, forced.last().source!!.phase)
            assertNull(sourceHost.context); assertEquals(RuntimeState.Idle, sourceSession.publicationSnapshot()!!.state)
            val prepared = (destinationHost.context as ChannelExecutionContext).servicesPrepared!!
            assertEquals(17L, prepared.initialViewingRevision); assertEquals(60000L, prepared.resumePositionMs)
            assertEquals(personalTicket().viewing_binding, (prepared.context as ChannelPlaybackContext.Personal).ticket.viewing_binding)
            val posts = synchronized(paths) { paths.count { it.startsWith("POST") } }
            actual { sourceBinding.retryOriginalObservation(original.operationId) }; actual { destinationBinding.onDelivery(target.copy(receipt = receipt.get()!!)) }
            assertEquals(posts, synchronized(paths) { paths.count { it.startsWith("POST") } })
            assertEquals(2, sourceSdk.mutations.size); assertTrue(destinationSdk.mutations.isEmpty())
            assertEquals(1, pauses); assertEquals(1, sourceLoads); assertEquals(1, destinationLoads); assertEquals(1, commits)
            assertEquals(1L, sourceStore.read(sourceScope).lastDispatchSequence); assertEquals(1L, destinationStore.read(destinationScope).lastDispatchSequence)
            sourceSession.executor.fence(); sourceSession.executor.drain(); destinationSession.executor.fence(); destinationSession.executor.drain()
        } finally {
            sessions.forEach { it.closePublication() }; hosts.forEach { it.finish(authorized = false); it.close() }; queues.forEach { it.release() }
            server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
