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
class ServiceChannelSourceReplacementBindingTest {
    @Test fun busyPersonalNowRetainsOriginalCheckpointAcrossQueueCasAndLocalForceRepairBeforeOneUncachedLoad() = exercise(false)
    @Test fun finiteNowCommitsCanonicalNoLoadWithoutNativeStartedOrAnotherSdkMutation() = exercise(true)

    @Test fun visibleTargetSettlementAfterFailedDirectoryForceRetriesTheOriginalReceiptBeforeOneLoad() = exercise(false, true)

    @Test fun retiredLostNoLoadForcesReceiptAndOutcomeTogetherBeforeOnlyItsOriginalSdkSourceCanSettle() = exercise(true, false, true)

    @Test fun lostFirstTargetReplyUsesItsOwnJoinedUnacceptedInventoryAndKnownFactsWithoutReconstructingAPermit() = exercise(false, false, false, true)

    @Test fun originalCapturedForceFailureRejoinsOnlyItsPausedSampleWithoutAnotherSourceDispatch() = exercise(true, failCaptureForce = true)

    @Test fun failedTargetQueueReadContinuesTheOriginalClosedSourceWithoutAnotherPauseOrSourcePost() = exercise(true, failQueueRead = true)

    private fun exercise(noLoad: Boolean, failSettlementForce: Boolean = false, lostNoLoad: Boolean = false, lostTarget: Boolean = false, failCaptureForce: Boolean = false,
        failQueueRead: Boolean = false) = runTest {
        val personal = !noLoad
        val priorCheckpoint = personal && !failSettlementForce && !lostTarget
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "channel-source-")
        val server = MockWebServer().also { it.start() }
        val queues = mutableListOf<ExoPlayer>()
        val changes = MutableStateFlow(0)
        var consumerCallback: ServiceChannelSourceReplacementBinding? = null
        var nativeState = Player.STATE_IDLE; var loads = 0; var contentLookups = 0; var sourceCommits = 0; var pauses = 0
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
                "pause" -> { pauses++; events.changed(); events.paused(); null }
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
                if (record.source?.phase == ChannelSourcePhase.Captured) {
                    captureForces++
                    if (failCaptureForce && captureForces == 1) throw java.io.IOException("Controlled original Captured force failure")
                }
                if (record.source?.phase == ChannelSourcePhase.Canonical && ++canonicalForces == 1 && personal && !failSettlementForce && !lostTarget)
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
            assertTrue("Only normal Resume/Checkpoint uses SDK transport", command == "resume" || personal && command == "checkpoint")
            val revision = if (command == "resume") 8L else 9L
            val generation = 3L
            val ticket = finiteTicket().copy(directive_id = if (command == "resume") CH_OPERATION else CH_SOURCE, server_generation = generation)
            val session = if (personal) ChannelSessionDocument.Personal(personalSession(binding, revision = revision))
                else ChannelSessionDocument.Finite(finiteSession(ticket, revision))
            ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(revision, CH_CHANNEL, CH_DEVICE, generation), session,
                if (command == "checkpoint") null else if (personal) ChannelDirective.Personal(personalTicket()) else ChannelDirective.Finite(ticket),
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
        var injectedCaptureCompletionFailure = false
        var injectedSettlementFailure = false
        var confirmedSettlementForces = 0
        var injectedRetiredFactFailure = false
        var injectedTargetRetirementFailure = false
        val nativeStore = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined) { directory ->
            val sourceCompleted = Files.list(directory).use { files -> files.filter { it.fileName.toString().endsWith(".json") }.anyMatch { file ->
                connectedJson.decodeFromString<ReceiverJournalSnapshot>(Files.readAllBytes(file).toString(Charsets.UTF_8)).records.any {
                    it.authorizationKind == ReceiverAuthorizationKind.ChannelSource && it.sourceClosureJson != null && it.channelSourceFact == null
                }
            } }
            if (failCaptureForce && sourceCompleted && !injectedCaptureCompletionFailure) {
                injectedCaptureCompletionFailure = true
                throw java.io.IOException("Controlled warm completion directory force failure after rename")
            }
            val settled = Files.list(directory).use { files -> files.filter { it.fileName.toString().endsWith(".json") }.anyMatch { file ->
                connectedJson.decodeFromString<ReceiverJournalSnapshot>(Files.readAllBytes(file).toString(Charsets.UTF_8)).let { journal ->
                    journal.records.isEmpty() && journal.channelReplacements.any { it.sourceSettledReceipt != null }
                }
            } }
            val retired = Files.list(directory).use { files -> files.filter { it.fileName.toString().endsWith(".json") }.anyMatch { file ->
                connectedJson.decodeFromString<ReceiverJournalSnapshot>(Files.readAllBytes(file).toString(Charsets.UTF_8)).channelReplacements.any { it.retiredFacts != null }
            } }
            val retiring = Files.list(directory).use { files -> files.filter { it.fileName.toString().endsWith(".json") }.anyMatch { file ->
                connectedJson.decodeFromString<ReceiverJournalSnapshot>(Files.readAllBytes(file).toString(Charsets.UTF_8)).channelReplacements.any { it.retirement != null && it.retirement.facts == null }
            } }
            if (lostTarget && retiring && !injectedTargetRetirementFailure) {
                injectedTargetRetirementFailure = true
                throw java.io.IOException("Controlled known target retirement directory force failure after rename")
            }
            if (lostNoLoad && retired && !injectedRetiredFactFailure) {
                injectedRetiredFactFailure = true
                throw java.io.IOException("Controlled retired receipt+outcome directory force failure after rename")
            }
            if (failSettlementForce && settled && !injectedSettlementFailure) {
                injectedSettlementFailure = true
                throw java.io.IOException("Controlled target settlement directory force failure after rename")
            }
            java.nio.channels.FileChannel.open(directory, java.nio.file.StandardOpenOption.READ).use { it.force(true) }
            if (failSettlementForce && settled) confirmedSettlementForces++
        }
        val enrollment = ReceiverEnrollment(1, ReceiverPresence(executionScope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId,
            "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
        lateinit var supervisor: ReceiverAuthoritySupervisor
        lateinit var current: ServiceReceiverSession
        val sessions = mutableListOf<ServiceReceiverSession>()
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, admitted ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, admitted, nativeStore, backgroundScope, { true }, { 100 }, ordinary,
                { media -> targetRoute.takeIf { routeReady && media == targetView.mediaId } }, idleOrdinaryStartAvailable = { true }, channels = channels,
                idleChannelStartAvailable = { true }, channelPredecessor = supervisor.channelSourcePredecessor(scope),
                channelSourceNowAvailable = { it == if (noLoad) ContextKind.FiniteChannel else ContextKind.Ordinary }, prepareOrdinaryTarget = { media ->
                    contentLookups++; assertEquals(targetView.mediaId, media); assertEquals(1, sourceCommits)
                    assertTrue(memory.records.isEmpty()); assertEquals(ChannelSourcePhase.Canonical, forced.last().source!!.phase)
                    val inventory = nativeStore.read(scope)
                    assertTrue(inventory.records.isEmpty()); assertNotNull(inventory.channelReplacements.single().firstResult?.permitJson)
                    assertNotNull(inventory.channelReplacements.single().sourceSettledReceipt)
                    assertEquals(0L, inventory.lastDispatchSequence); assertNull(inventory.executorInstanceId); assertEquals(1, loads)
                    routeReady = failSettlementForce || contentLookups > 1; routeReady
                }).also(sessions::add)
            current.executor
        }
        var originalClientCurrent = true
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(binding.origin, endpoint.accountId.value, "login", "publication",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), binding.origin, "fixture", { originalClientCurrent }),
            OkHttpClient(), CompanionCommandJournal(root.resolve("companion").toFile()))
        val paths = mutableListOf<String>()
        val httpFailure = java.util.concurrent.atomic.AtomicReference<Throwable?>()
        val latest = java.util.concurrent.atomic.AtomicReference<CommandReceipt?>()
        var sourcePermit: ExecutionPermit? = null
        var targetPermit: ExecutionPermit? = null
        var firstPacket: AuthorizeChannelSourceReplacement? = null
        var replacementPosts = 0
        var queueReads = 0
        var legacyRetiredOutcome = true
        var returnedTargetProof: ReplacementTargetBeforeEffect? = null
        var ownTargetProof: RetiredExecutorQuiescence? = null
        var installed = 0
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = try {
                synchronized(paths) { paths += request.method + " " + request.path }
                when {
                    request.path!!.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1,
                        listOf(ContextKind.Ordinary, ContextKind.FiniteChannel, ContextKind.PersonalChannel),
                        listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove), true, true, true, false, 64, 64, 30, 15)))
                    request.path!!.endsWith("/queue") -> {
                        queueReads++
                        if (failQueueRead && queueReads == 1) MockResponse().setResponseCode(503)
                        else response(connectedJson.encodeToJsonElement(QueueSnapshot(1,
                            if (replacementPosts == 0) 7 else 8, emptyList(), emptyList(), ContextKind.PersonalChannel, false)))
                    }
                    request.path!!.endsWith("/enrollment") -> response(connectedJson.encodeToJsonElement(enrollment))
                    request.path!!.endsWith("/delivered") -> response(connectedJson.encodeToJsonElement(requireNotNull(latest.get())))
                    request.path!!.endsWith("/authorize") -> {
                        val body = connectedJson.decodeFromString<AuthorizeCommand>(request.body.readUtf8())
                        assertTrue(ActionKind.PlaySelected in body.snapshot.capabilities.actions)
                        assertTrue((if (noLoad) ContextKind.FiniteChannel else ContextKind.Ordinary) in body.snapshot.capabilities.contexts)
                        assertEquals(0, pauses)
                        sourcePermit = ExecutionPermit(rxId(31), requireNotNull(latest.get()).operationId, "2026-10-14T12:00:15Z",
                            body.snapshot.expected(), requireNotNull(latest.get()).action, null)
                        latest.set(requireNotNull(latest.get()).copy(sequence = 2, execution = Execution.Authorized, executionId = requireNotNull(sourcePermit).executionId))
                        response(connectedJson.encodeToJsonElement(requireNotNull(sourcePermit)))
                    }
                    request.path!!.endsWith("/authorize-channel-source-replacement") -> {
                        replacementPosts++
                        val body = connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(request.body.readUtf8())
                        assertTrue(body.validFor(requireNotNull(sourcePermit)))
                        assertEquals(1, pauses); assertEquals(1L, body.closedExecutor.dispatchBarrier)
                        assertEquals(body.closedExecutor.dispatchBarrier, body.closedExecutor.drainedThrough)
                        assertEquals(ChannelSourcePhase.External, memory.records.values.single().source!!.phase)
                        assertEquals(ChannelSourceAction(memory.records.values.single()).identifiedObservationJson, body.checkpoint.toString())
                        assertEquals("checkpoint", body.checkpoint.jsonObject.getValue("request").jsonObject.getValue("command").jsonObject.getValue("kind").jsonPrimitive.content)
                        assertEquals(48000L, body.sourceSnapshot.position!!.positionMs)
                        if (priorCheckpoint) {
                            val rawRequest = body.checkpoint.jsonObject.getValue("request").jsonObject
                            assertEquals(body.sourceSnapshot.context!!.let { (it as com.ferrex.android.core.companion.wire.PlaybackContext.PersonalChannel).modeRevision }, rawRequest.getValue("expected_mode_revision").jsonPrimitive.long)
                            val observation = rawRequest.getValue("command").jsonObject.getValue("observation").jsonObject
                            assertEquals(2L, observation.getValue("event_sequence").jsonPrimitive.long)
                            assertNotEquals(body.sourceSnapshot.position!!.eventSequence, observation.getValue("event_sequence").jsonPrimitive.long)
                        }
                        assertNull(body.runtime.context); assertEquals(RuntimeState.Idle, body.runtime.state)
                        if (!noLoad && replacementPosts == 1) {
                            firstPacket = body; assertEquals(7L, body.expectedQueueRevision)
                            MockResponse().setResponseCode(409).setHeader("Content-Type", "application/json")
                                .setBody("{\"error\":{\"code\":\"queue_changed\",\"delivery\":\"rejected\"}}")
                        } else if (noLoad) {
                            assertEquals(1, replacementPosts); assertEquals(7L, body.expectedQueueRevision)
                            val receipt = requireNotNull(latest.get()).copy(sequence = 3, execution = Execution.Observed,
                                executionId = requireNotNull(sourcePermit).executionId, reason = "channel_source_suspended_target_no_load")
                            latest.set(receipt)
                            if (lostNoLoad) MockResponse().setResponseCode(500) else
                                response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Facts(receipt, ChannelStartOutcome.Waiting)))
                        } else {
                            val old = requireNotNull(firstPacket)
                            assertEquals(2, replacementPosts); assertEquals(8L, body.expectedQueueRevision); assertNotEquals(old.requestId, body.requestId)
                            assertEquals(old.copy(requestId = body.requestId, issuedAt = body.issuedAt, expectedQueueRevision = body.expectedQueueRevision), body)
                            targetPermit = ExecutionPermit(rxId(32), requireNotNull(latest.get()).operationId, "2026-10-14T12:00:15Z", body.runtime.expected(),
                                requireNotNull(latest.get()).action, com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(targetView, 17, 60000))
                            val receipt = requireNotNull(latest.get()).copy(sequence = 3, execution = Execution.Authorized,
                                executionId = requireNotNull(targetPermit).executionId, reason = "channel_source_suspended_before_load")
                            latest.set(receipt)
                            if (lostTarget) MockResponse().setResponseCode(500) else
                                response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Prepare(receipt, requireNotNull(targetPermit))))
                        }
                    }
                    request.path!!.endsWith("/observed") -> {
                        val body = connectedJson.decodeFromString<ObservedCommand>(request.body.readUtf8())
                        assertEquals(requireNotNull(targetPermit).executionId, body.executionId)
                        val receipt = requireNotNull(latest.get()).copy(sequence = 4, execution = Execution.Observed, observed = body.effect)
                        latest.set(receipt); response(connectedJson.encodeToJsonElement(receipt))
                    }
                    request.path!!.contains("/recovery?") -> {
                        assertTrue(request.path!!.contains("channel_start_outcome_version=1"))
                        if (lostTarget && latest.get()!!.execution == Execution.Authorized) latest.set(latest.get()!!.copy(sequence = 5,
                            execution = Execution.Superseded, reason = "retired_authority_effect_unknown"))
                        response(connectedJson.encodeToJsonElement(RetiredCommandOutcomeWire(1, endpoint.serverAuthSessionId,
                            RecoveredEndpoint.Receiver, true, true, requireNotNull(latest.get()), lostTarget, returnedTargetProof,
                            if (lostTarget || legacyRetiredOutcome) null else ChannelStartOutcome.Waiting)))
                    }
                    request.path!!.endsWith("/retire-receiver") -> {
                        val body = connectedJson.decodeFromString<RetireReceiverCommand>(request.body.readUtf8())
                        assertEquals(ownTargetProof, body.quiescence); assertEquals(0L, body.quiescence.dispatchBarrier)
                        assertEquals(requireNotNull(firstPacket).runtime.fence, body.expected)
                        assertNotEquals(requireNotNull(firstPacket).closedExecutor.witnessId, body.quiescence.witnessId)
                        returnedTargetProof = ReplacementTargetBeforeEffect(body.executionId, body.expected)
                        latest.set(latest.get()!!.copy(sequence = 6))
                        response(connectedJson.encodeToJsonElement(RetiredReceiverFacts(1, latest.get()!!.operationId, body.requestId,
                            body.quiescence.witnessId, true, true, true, latest.get()!!, returnedTargetProof)))
                    }
                    request.path!!.endsWith("/selected") -> response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Facts(requireNotNull(latest.get()), if (noLoad) ChannelStartOutcome.Waiting else null)))
                    else -> MockResponse().setResponseCode(404)
                }
            } catch (failure: Throwable) { httpFailure.set(failure); MockResponse().setResponseCode(500) }
        }
        suspend fun <T> actual(block: suspend () -> T): T {
            val work = backgroundScope.async { block() }; runCurrent()
            return withContext(Dispatchers.Default) { withTimeout(10000) { work.await() } }
        }
        try {
            channels.controller.bind(binding); runCurrent()
            assertTrue(if (personal) channels.controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))
                else channels.controller.finite(binding, CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL)))
            runCurrent(); assertEquals(1, loads)
            supervisor.publish(endpoint); assertTrue(supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, enrollment))); runCurrent()
            val sourceOwner = ChannelReceiverSourceBinding(endpoint, client, supervisor, { current }, channels,
                CompanionServiceClock.capture(enrollment.serverTime, 100), { 100 }, { original ->
                    sourceCommits++; backgroundScope.launch { consumerCallback?.onSourceCommitted(original) }
                }, sourceCaptureReady = { original -> consumerCallback?.onSourceCaptureReady(original) == true })
            channels.installReceiverSourceOwner(sourceOwner)
            assertNotNull(actual { current.refreshPosition() })
            if (priorCheckpoint) {
                val issuedContext = host.context as ChannelExecutionContext
                val player = host.player; val generation = host.nativeGeneration; val launch = host.launchId; val localIntent = host.localMutationSequence
                assertEquals(8L, issuedContext.channel.modeRevision)
                events.paused(); runCurrent()
                assertNull(channels.controller.admittedState().pending)
                assertEquals(9L, issuedContext.receiverSourceContext().modeRevision)
                assertEquals(9L, (current.publicationSnapshot()!!.context as com.ferrex.android.core.companion.wire.PlaybackContext.PersonalChannel).modeRevision)
                assertEquals(8L, issuedContext.channel.modeRevision) // Issued context remains historical evidence.
                assertSame(player, host.player); assertEquals(generation, host.nativeGeneration); assertEquals(launch, host.launchId)
                assertEquals(localIntent, host.localMutationSequence); assertEquals(1, loads)
                assertNotNull(actual { current.refreshPosition() })
            }
            val snapshot = requireNotNull(current.authorizationSnapshot()).snapshot
            val selected = Action.PlaySelected(if (noLoad) StartTarget.FiniteChannel(rxId(88)) else StartTarget.OrdinaryMedia(targetView.mediaId, StartIntent.Resume), Placement.Now)
            val pending = CommandReceipt(1, rxId(47), 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", snapshot.expected(),
                selected, Execution.Pending, null, null, null)
            latest.set(pending)
            val delivery = CommandDelivery(1, pending, "a".repeat(64))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            val consumer = ServiceChannelSourceReplacementBinding(endpoint, client, supervisor, { current },
                CompanionServiceClock.capture(enrollment.serverTime, 100), { 100 }, { installed++; assertEquals(2, loads) })
            consumerCallback = consumer
            actual { consumer.onDelivery(delivery) }
            assertNull("Controlled HTTP assertion", httpFailure.get())
            if (failQueueRead) {
                val original = requireNotNull(channels.sourcePort.sourceRecovery())
                assertEquals(ChannelSourcePhase.External, original.source.phase)
                assertEquals(ChannelReplacementRecoveryStage.ContinueTarget, actual { consumer.recoveryStage(original) })
                assertNotNull(nativeStore.read(executionScope).records.single().sourceClosureJson)
                assertEquals(1, pauses); assertEquals(0, replacementPosts); assertEquals(1, loads)
                assertTrue(actual { channels.retryReceiverSource(original) } is ApiResult.NetworkError)
                assertEquals(1, pauses); assertEquals(0, replacementPosts)
                actual { consumer.continueOriginalReplacement(pending.operationId) }
                assertEquals(2, queueReads)
                assertEquals(1, synchronized(paths) { paths.count { it.endsWith("/authorize") } })
                assertEquals(1, replacementPosts); assertEquals(1, pauses)
            }
            if (failCaptureForce) {
                assertEquals("channel_now_source_native_unknown", consumer.lastFailure?.code)
                val original = requireNotNull(channels.sourcePort.sourceRecovery())
                assertEquals(ChannelSourcePhase.Captured, original.source.phase)
                val sourceInventory = nativeStore.read(executionScope)
                assertEquals(1L, sourceInventory.lastDispatchSequence); assertEquals(1, pauses)
                assertNull(sourceInventory.records.single().sourceClosureJson)
                assertEquals(0, replacementPosts); assertEquals(1, loads)
                val passive = requireNotNull(current.authorizationSnapshot()).snapshot
                val copied = sourceInventory.records.single().copy(sourceClosureJson = connectedJson.encodeToString(
                    ReceiverChannelSourceClosure(sourceInventory.records.single().executionId, passive,
                        connectedJson.parseToJsonElement(original.identifiedObservationJson))))
                assertTrue(runCatching { nativeStore.write(copied) }.isFailure)
                assertNull(nativeStore.read(executionScope).records.single().sourceClosureJson)
                val firstRepair = actual { channels.retryReceiverSource(original) }
                assertTrue(firstRepair is ApiResult.NetworkError)
                assertTrue(injectedCaptureCompletionFailure)
                assertNotNull(nativeStore.read(executionScope).records.single().sourceClosureJson)
                assertEquals(0, replacementPosts); assertEquals(1, pauses)
                val completed = nativeStore.read(executionScope).records.single().sourceClosureJson
                val repaired = actual { channels.retryReceiverSource(original) }
                assertEquals(completed, nativeStore.read(executionScope).records.single().sourceClosureJson)
                assertTrue("Repair=$repaired; source=${sourceOwner.lastFailure}; consumer=${consumer.lastFailure}; sdk=${channels.controller.admittedState().failure}; forces=$captureForces; native=${nativeStore.read(executionScope).records.single().sourceClosureJson != null}", repaired is ApiResult.Success)
                assertEquals(1, pauses); assertEquals(1L, nativeStore.read(executionScope).lastDispatchSequence)
                val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(requireNotNull(nativeStore.read(executionScope).records.single().sourceClosureJson))
                assertEquals(connectedJson.parseToJsonElement(original.identifiedObservationJson), closure.checkpoint)
                assertEquals(sourceInventory.records.single().executionId, closure.sourceExecutionId)
                assertEquals(2, captureForces)
            }
            if (lostNoLoad) {
                assertEquals(CompanionDelivery.Uncertain, consumer.lastFailure!!.delivery)
                val originalSource = requireNotNull(channels.sourcePort.sourceRecovery())
                assertEquals(ChannelSourcePhase.External, originalSource.source.phase)
                val before = nativeStore.read(current.scope)
                val meta = before.channelReplacements.single()
                assertNull(meta.firstResult); assertEquals(0L, before.lastDispatchSequence); assertNull(before.executorInstanceId)
                assertEquals(1, loads); assertEquals(0, sourceCommits); assertEquals(0, contentLookups)
                val capture = requireNotNull(meta.factualCapture())
                originalClientCurrent = false
                current.executor.fence(); val closed = current.executor.drain()
                val renewed = ConnectedCompanionClient(CompanionHttpBinding(client.authority.copy(serverAuthSessionId = rxId(99).value,
                    credentialPublication = "renewed"), binding.origin, "renewed-fixture", { true }), OkHttpClient(),
                    CompanionCommandJournal(root.resolve("renewed-companion").toFile()))
                assertTrue(renewed.retiredChannelSourceReplacementFacts(capture) is CompanionHttpResult.Failure)
                assertNull(nativeStore.read(current.scope).channelReplacements.single().retiredFacts)
                assertEquals(ChannelSourcePhase.External, channels.sourcePort.sourceRecovery()!!.source.phase)
                legacyRetiredOutcome = false
                val fact = renewed.retiredChannelSourceReplacementFacts(capture)
                assertTrue("Retired read=$fact; HTTP assertion=${httpFailure.get()}", fact is CompanionHttpResult.Success)
                val reply = (fact as CompanionHttpResult.Success).value
                assertNull(persistRetiredChannelReplacementFacts(nativeStore, current.scope, pending.operationId, reply))
                assertTrue(injectedRetiredFactFailure)
                val visible = nativeStore.read(current.scope).channelReplacements.single()
                assertEquals(ChannelStartOutcome.Waiting, visible.retiredFacts!!.outcome)
                assertEquals(reply.facts.lastReceipt, visible.retiredFacts.facts.lastReceipt)
                assertFalse(visible.retiredSourceSettled); assertTrue(memory.records.isNotEmpty())
                assertNotNull(persistRetiredChannelReplacementFacts(nativeStore, current.scope, pending.operationId, reply))
                val wrong = ChannelSourceAction(originalSource.record.copy(source = originalSource.source.copy(operationId = rxId(98).value)))
                val sequence = nativeStore.read(current.scope).sequence
                assertNull(ReceiverRetiredChannelSourceRecovery.capture(nativeStore, channels.sourcePort, current.scope, pending.operationId, wrong))
                assertEquals(sequence, nativeStore.read(current.scope).sequence)
                val recovery = requireNotNull(ReceiverRetiredChannelSourceRecovery.capture(nativeStore, channels.sourcePort, current.scope, pending.operationId, originalSource))
                assertTrue(recovery.settleOriginal() is ApiResult.Success)
                assertTrue(memory.records.isEmpty()); assertEquals(ChannelSourcePhase.Canonical, forced.last().source!!.phase)
                val saved = nativeStore.read(current.scope)
                assertTrue(saved.channelReplacements.single().retiredSourceSettled)
                assertEquals(ChannelStartOutcome.Waiting, saved.channelReplacements.single().retiredFacts!!.outcome)
                assertNull(saved.channelReplacements.single().firstResult)
                assertTrue(saved.records.isEmpty()); assertEquals(0L, saved.lastDispatchSequence); assertNull(saved.executorInstanceId)
                val source = nativeStore.read(meta.sourceScope).records.single { it.executionId == meta.sourceExecutionId }
                assertNotNull(source.channelRetiredSource); assertEquals(ReceiverExecutionStage.Unknown, source.stage)
                val id = CompanionRequestIdentity.issue(CompanionServiceClock.capture(enrollment.serverTime, 100), 100)
                val body = connectedJson.encodeToString(RetireReceiverCommand(1, WireUuid(id.id), id.issuedAt, endpoint.serverAuthSessionId,
                    meta.sourceExecutionId, meta.request().runtime.fence,
                    RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
                assertNull(current.executor.captureChannelReplacementMetadataRetirement(closed, pending.operationId, body, reply.facts.lastReceipt))
                assertNull(nativeStore.read(current.scope).channelReplacements.single().retirement)
                assertTrue(recovery.settleOriginal() is ApiResult.Success)
                assertEquals(1, loads); assertEquals(0, sourceCommits); assertEquals(0, contentLookups); assertEquals(0, installed)
                assertEquals(1, delegate.mutations.size); assertEquals(1, replacementPosts); assertEquals(1, pauses)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/observed") || it.endsWith("/retire-receiver") } })
                return@runTest
            }
            if (noLoad) {
                assertNull("Failure=${consumer.lastFailure}; paths=${synchronized(paths) { paths.toList() }}", consumer.lastFailure)
                assertEquals(1, loads); assertEquals(1, pauses); assertEquals(1, sourceCommits); assertEquals(0, contentLookups)
                assertEquals(0, installed); assertEquals(1, delegate.mutations.size); assertTrue(memory.records.isEmpty())
                val saved = nativeStore.read(current.scope)
                assertTrue(saved.records.isEmpty()); assertEquals(0L, saved.lastDispatchSequence); assertNull(saved.executorInstanceId)
                assertEquals(ChannelStartOutcome.Waiting, saved.channelReplacements.single().firstResult!!.noLoadOutcome)
                assertNotNull(saved.channelReplacements.single().sourceSettledReceipt)
                assertEquals(RuntimeState.Idle, current.publicationSnapshot()!!.state); assertNull(current.publicationSnapshot()!!.context)
                actual { consumer.onDelivery(delivery) }; actual { consumer.retryOriginalFirstResult(pending.operationId) }
                assertEquals(1, loads); assertEquals(1, replacementPosts); assertEquals(1, pauses)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/observed") } })
                current.executor.fence(); current.executor.drain()
                return@runTest
            }
            assertEquals("Failure=${consumer.lastFailure}; paths=${synchronized(paths) { paths.toList() }}; journal=${nativeStore.read(current.scope)}", "queue_changed", consumer.lastFailure?.code)
            assertEquals(1, loads); assertEquals(1, pauses); assertEquals(0, sourceCommits)
            assertTrue(nativeStore.read(current.scope).channelReplacements.single().queueRejected)
            actual { consumer.onDelivery(delivery) }
            assertEquals(1, replacementPosts) // Delivery/readback cannot refresh CAS or recreate a first response.
            actual { consumer.refreshRejectedQueueCas(delivery.receipt.operationId) }
            assertNull("Controlled HTTP assertion", httpFailure.get())
            if (failSettlementForce) {
                assertTrue(injectedSettlementFailure)
                assertEquals("channel_now_source_settlement_not_forced", consumer.lastFailure?.code)
                val visible = nativeStore.read(current.scope)
                val saved = visible.channelReplacements.single()
                assertNotNull(saved.sourceSettledReceipt); assertNotNull(saved.firstResult?.permitJson)
                assertTrue(visible.records.isEmpty()); assertEquals(0L, visible.lastDispatchSequence); assertNull(visible.executorInstanceId)
                assertEquals(0, confirmedSettlementForces); assertEquals(1, sourceCommits); assertEquals(0, contentLookups); assertEquals(1, loads)
                assertTrue(memory.records.isEmpty())
                actual { consumer.retryOriginalFirstResult(pending.operationId) }
                assertNull("Failure=${consumer.lastFailure}", consumer.lastFailure)
                assertNull("Controlled HTTP assertion", httpFailure.get())
                assertTrue(confirmedSettlementForces > 0)
                val final = nativeStore.read(current.scope)
                assertEquals(saved, final.channelReplacements.single())
                assertEquals(1L, final.lastDispatchSequence); assertEquals(1, final.records.size)
                assertEquals(saved.firstResult!!.permitJson, final.records.single().permitJson)
                assertEquals(2, loads); assertEquals(1, contentLookups); assertEquals(1, pauses); assertEquals(1, installed); assertEquals(1, sourceCommits)
                assertEquals(2, replacementPosts); assertEquals(1, delegate.mutations.size)
                actual { consumer.onDelivery(delivery) }; actual { consumer.retryOriginalFirstResult(pending.operationId) }
                assertEquals(2, loads); assertEquals(1, installed); assertEquals(1, pauses); assertEquals(2, replacementPosts)
                current.executor.fence(); current.executor.drain()
                return@runTest
            }
            if (lostTarget) {
                assertEquals(CompanionDelivery.Uncertain, consumer.lastFailure!!.delivery)
                val originalSource = requireNotNull(channels.sourcePort.sourceRecovery())
                assertEquals(ChannelSourcePhase.External, originalSource.source.phase)
                val meta = nativeStore.read(current.scope).channelReplacements.single()
                assertNull(meta.firstResult); assertEquals(1, loads); assertEquals(0, contentLookups)
                val capture = requireNotNull(meta.factualCapture())
                originalClientCurrent = false
                current.executor.fence(); val closed = current.executor.drain()
                ownTargetProof = RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)
                assertEquals(0L, closed.dispatchBarrier)
                val renewed = ConnectedCompanionClient(CompanionHttpBinding(client.authority.copy(serverAuthSessionId = rxId(99).value,
                    credentialPublication = "renewed"), binding.origin, "renewed-fixture", { true }), OkHttpClient(),
                    CompanionCommandJournal(root.resolve("renewed-companion").toFile()))
                val fetched = renewed.retiredChannelSourceReplacementFacts(capture)
                assertTrue("Retired target=$fetched; HTTP assertion=${httpFailure.get()}", fetched is CompanionHttpResult.Success)
                val reply = (fetched as CompanionHttpResult.Success).value
                assertNull(reply.outcome)
                assertNotNull(persistRetiredChannelReplacementFacts(nativeStore, current.scope, pending.operationId, reply))
                val recovery = requireNotNull(ReceiverRetiredChannelSourceRecovery.capture(nativeStore, channels.sourcePort, current.scope, pending.operationId, originalSource))
                assertTrue(recovery.settleOriginal() is ApiResult.Success); assertTrue(memory.records.isEmpty())
                val identity = CompanionRequestIdentity.issue(CompanionServiceClock.capture(enrollment.serverTime, 100), 100)
                val packet = RetireReceiverCommand(1, WireUuid(identity.id), identity.issuedAt, endpoint.serverAuthSessionId,
                    requireNotNull(reply.facts.lastReceipt.executionId), meta.request().runtime.fence, requireNotNull(ownTargetProof))
                val body = connectedJson.encodeToString(packet)
                val sourceClosed = sessions.first().executor.drain()
                assertNull(current.executor.captureChannelReplacementMetadataRetirement(sourceClosed, pending.operationId, body, reply.facts.lastReceipt))
                assertNull(current.executor.captureChannelReplacementMetadataRetirement(closed.copy(), pending.operationId, body, reply.facts.lastReceipt))
                assertNull(current.executor.captureChannelReplacementMetadataRetirement(closed, pending.operationId,
                    connectedJson.encodeToString(packet.copy(quiescence = meta.request().closedExecutor)), reply.facts.lastReceipt))
                assertNull(nativeStore.read(current.scope).channelReplacements.single().retirement)
                assertNull(current.executor.captureChannelReplacementMetadataRetirement(closed, pending.operationId, body, reply.facts.lastReceipt))
                assertTrue(injectedTargetRetirementFailure)
                assertEquals(body, nativeStore.read(current.scope).channelReplacements.single().retirement!!.body)
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/retire-receiver") } })
                assertNotNull(current.executor.captureChannelReplacementMetadataRetirement(closed, pending.operationId, body, reply.facts.lastReceipt))
                val result = renewed.retireChannelSourceTargetMetadata(capture, reply.facts, body)
                assertTrue("Retirement=$result; HTTP assertion=${httpFailure.get()}", result is CompanionHttpResult.Success)
                val returned = (result as CompanionHttpResult.Success).value
                assertNotNull(current.executor.mergeRetiredChannelReplacementMetadataFacts(pending.operationId, returned))
                val advanced = renewed.retiredChannelSourceReplacementFacts(capture)
                assertTrue(advanced is CompanionHttpResult.Success)
                assertNotNull(persistRetiredChannelReplacementFacts(nativeStore, current.scope, pending.operationId, (advanced as CompanionHttpResult.Success).value))
                val finalInventory = nativeStore.read(current.scope)
                val saved = finalInventory.channelReplacements.single()
                assertNull(saved.firstResult); assertEquals(returnedTargetProof, saved.retirement!!.facts!!.targetFailedBeforeEffect)
                assertEquals(returnedTargetProof, saved.retiredFacts!!.facts.targetFailedBeforeEffect)
                assertTrue(finalInventory.records.isEmpty()); assertEquals(0L, finalInventory.lastDispatchSequence); assertNull(finalInventory.executorInstanceId)
                actual { consumer.onDelivery(delivery) }; actual { consumer.retryOriginalFirstResult(pending.operationId) }
                assertEquals(1, loads); assertEquals(0, contentLookups); assertEquals(0, installed); assertEquals(0, sourceCommits)
                assertEquals(1, pauses); assertEquals(2, replacementPosts); assertEquals(1, delegate.mutations.size)
                assertEquals(1, synchronized(paths) { paths.count { it.endsWith("/retire-receiver") } })
                assertTrue(synchronized(paths) { paths.none { it.endsWith("/observed") } })
                return@runTest
            }
            assertEquals("channel_now_source_checkpoint_not_canonical", consumer.lastFailure?.code)
            assertEquals(2, replacementPosts); assertEquals(1, pauses); assertEquals(1, loads); assertEquals(0, sourceCommits); assertEquals(0, contentLookups)
            assertEquals(ChannelSourcePhase.External, memory.records.values.single().source!!.phase)
            assertNotNull(nativeStore.read(current.scope).channelReplacements.single().firstResult?.permitJson)
            val originalRepair = requireNotNull(channels.sourcePort.sourceRecovery())
            assertEquals(ChannelSourcePhase.Canonical, originalRepair.source.phase)
            assertTrue(actual { channels.retryReceiverSource(originalRepair) } is ApiResult.Success)
            runCurrent()
            assertEquals("channel_now_target_metadata_unavailable", consumer.lastFailure?.code)
            assertEquals(1, contentLookups); assertEquals(1, sourceCommits); assertEquals(1, loads); assertTrue(memory.records.isEmpty())
            assertEquals(0L, nativeStore.read(current.scope).lastDispatchSequence)
            actual { consumer.retryOriginalFirstResult(pending.operationId) }
            assertNull("Controlled HTTP assertion", httpFailure.get())
            assertNull(consumer.lastFailure); assertEquals(2, loads); assertEquals(2, contentLookups); assertEquals(1, sourceCommits); assertEquals(1, installed)
            assertEquals(1, pauses); assertEquals(2, replacementPosts); assertEquals(2, delegate.mutations.size)
            val targetJournal = nativeStore.read(current.scope)
            assertEquals(1L, targetJournal.lastDispatchSequence); assertEquals(1, targetJournal.records.size)
            assertEquals(1, targetJournal.channelReplacements.single().rejectedBodies.size)
            assertEquals(ReceiverAuthorizationKind.ChannelReplacement, targetJournal.records.single().authorizationKind)
            assertEquals(targetView, (current.publicationSnapshot()!!.context as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding)
            actual { consumer.onDelivery(delivery) }; actual { consumer.retryOriginalFirstResult(pending.operationId) }
            assertEquals(2, loads); assertEquals(1, pauses); assertEquals(1, installed); assertEquals(2, replacementPosts)
            current.executor.fence(); current.executor.drain()
        } finally {
            sessions.forEach { it.closePublication() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }
            server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
