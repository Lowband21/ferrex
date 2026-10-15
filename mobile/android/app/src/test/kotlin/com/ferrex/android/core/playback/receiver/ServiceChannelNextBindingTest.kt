@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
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
class ServiceChannelNextBindingTest {
    @Test fun finiteNextUsesOriginalCheckpointAndOnlyItsFirstCanonicalIssuedTarget() = exercise(false)
    @Test fun personalNextUsesOriginalSkipAndCommitsWaitingWithoutCompletionOrTargetLoad() = exercise(true)

    private fun exercise(personal: Boolean) = runTest {
        val noLoad = personal
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "channel-source-")
        val server = MockWebServer().also { it.start() }
        val queues = mutableListOf<ExoPlayer>()
        val changes = MutableStateFlow(0)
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
                    if (loads > 0) assertEquals(60000L, playback.startPositionMs)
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
        val nextMedia = MediaId(MediaId.Kind.Episode, rxId(44))
        val nextRoute = PlaybackRouteContract("file", nextMedia.id.value, BrowseMediaType.Episode, 0.0, false, "next")
        val sourceKind = if (personal) ContextKind.PersonalChannel else ContextKind.FiniteChannel
        val delegate = FakeChannelTransport()
        fun finiteSession(ticket: FinitePlaybackTicket = finiteTicket(), revision: Long = 7) = FiniteChannelSession(CH_SESSION, CH_CHANNEL, revision,
            ChannelLineup(CH_TURN, 1, "hash", listOf(FiniteEntry(ticket.occurrence_id, ticket.media_id, "Fixture", 100000, 700, ticket.media_id))),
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
                if (record.source?.phase == ChannelSourcePhase.Captured) captureForces++
                memory.write(record); forced += record
            }
        }
        val channels = ChannelRuntimeControllerBinding(host, transport, pendingStore, backgroundScope, { true }, changes,
            { 60000 }, { context ->
                val media = when (context) { is ChannelPlaybackContext.Finite -> context.ticket.media_id; is ChannelPlaybackContext.Personal -> context.ticket.ticket.media_id }
                if (media.id == nextMedia.id.value) nextRoute else route
            }, { _, resolved, hint ->
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(resolved, "https://example.test/unused", hint ?: 700, 60))
            }, { _, _, value -> if (value is ChannelMutationValue.Command) facts = ChannelModeResponse(value.value.mode, listOfNotNull(value.value.session)) }, {}, {}, { 100 })
        var firstNormalReturned = false
        delegate.answer = { mutation ->
            val command = channelJson.parseToJsonElement(mutation.body).jsonObject.getValue("command").jsonObject.getValue("kind").jsonPrimitive.content
            assertTrue("Only normal Resume/Checkpoint uses SDK transport", command == "resume" || command == "checkpoint")
            val revision = if (command == "resume") 8L else 9L
            val generation = 3L
            val ticket = finiteTicket()
            val session = if (personal) ChannelSessionDocument.Personal(personalSession(binding, revision = revision))
                else ChannelSessionDocument.Finite(finiteSession(ticket, revision))
            ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(revision, CH_CHANNEL, CH_DEVICE, generation), session,
                if (command == "checkpoint") null else if (personal) ChannelDirective.Personal(personalTicket()) else ChannelDirective.Finite(ticket),
                ChannelCommandReceipt(mutation.operationId, revision, revision, false, true))))
        }
        var routeReady = false
        val nativeStore = ReceiverExecutionFileStore({ root.resolve("native") }, Dispatchers.Unconfined)
        val enrollment = ReceiverEnrollment(1, ReceiverPresence(executionScope.incarnation, endpoint.deviceSessionId, endpoint.clientDeviceId,
            "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
        lateinit var supervisor: ReceiverAuthoritySupervisor
        lateinit var current: ServiceReceiverSession
        val sessions = mutableListOf<ServiceReceiverSession>()
        supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}) { scope, admitted ->
            sessions.lastOrNull()?.closePublication()
            current = ServiceReceiverSession(host, scope, admitted, nativeStore, backgroundScope, { true }, { 100 }, null,
                { media -> nextRoute.takeIf { routeReady && media == nextMedia } }, idleOrdinaryStartAvailable = { false }, channels = channels,
                idleChannelStartAvailable = { it == sourceKind }, channelPredecessor = supervisor.channelSourcePredecessor(scope),
                channelNextAvailable = { it == sourceKind },
                freshNextTargetAvailable = { it == if (personal) Action.NextTurn else Action.NextItem }, prepareOrdinaryTarget = { media ->
                    contentLookups++; assertEquals(nextMedia, media); assertEquals(1, sourceCommits)
                    assertTrue(memory.records.isEmpty()); assertEquals(ChannelSourcePhase.Canonical, forced.last().source!!.phase)
                    val inventory = nativeStore.read(scope)
                    assertTrue(inventory.records.isEmpty()); assertNotNull(inventory.channelReplacements.single().firstResult?.permitJson)
                    assertNotNull(inventory.channelReplacements.single().sourceSettledReceipt)
                    assertEquals(0L, inventory.lastDispatchSequence); assertNull(inventory.executorInstanceId); assertEquals(1, loads)
                    routeReady = true; true
                }).also(sessions::add)
            current.executor
        }
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(binding.origin, endpoint.accountId.value, "login", "publication",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), binding.origin, "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(root.resolve("companion").toFile()))
        val paths = mutableListOf<String>()
        val httpFailure = java.util.concurrent.atomic.AtomicReference<Throwable?>()
        val latest = java.util.concurrent.atomic.AtomicReference<CommandReceipt?>()
        var sourcePermit: ExecutionPermit? = null
        var targetPermit: ExecutionPermit? = null
        var originalPacket: AuthorizeChannelNext? = null
        var sourcePending: ChannelPendingRecord? = null
        var installed = 0
        val nextTicket = finiteTicket().copy(directive_id = rxId(32).value, occurrence_id = rxId(48).value,
            server_generation = 4, media_id = CollectionMediaId("episode", nextMedia.id.value), resume_position_ms = 60000)
        fun response(value: JsonElement) = MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject {
            put("status", "success"); put("data", value); put("error", JsonNull)
        }.toString())
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = try {
                synchronized(paths) { paths += request.method + " " + request.path }
                when {
                    request.path!!.endsWith("/capabilities") -> response(connectedJson.encodeToJsonElement(ConnectedServiceCapabilities(1,
                        listOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel),
                        listOf(ActionKind.NextItem, ActionKind.NextTurn, ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove),
                        true, true, true, false, 64, 64, 30, 15)))
                    request.path!!.endsWith("/queue") -> response(connectedJson.encodeToJsonElement(QueueSnapshot(1, 7, emptyList(), emptyList(), sourceKind, false)))
                    request.path!!.endsWith("/enrollment") -> response(connectedJson.encodeToJsonElement(enrollment))
                    request.path!!.endsWith("/delivered") -> response(connectedJson.encodeToJsonElement(requireNotNull(latest.get())))
                    request.path!!.endsWith("/authorize") -> {
                        val body = connectedJson.decodeFromString<AuthorizeCommand>(request.body.readUtf8())
                        assertFalse(ActionKind.PlaySelected in body.snapshot.capabilities.actions)
                        assertTrue((if (personal) ActionKind.NextTurn else ActionKind.NextItem) in body.snapshot.capabilities.actions)
                        assertEquals(listOf(sourceKind), body.snapshot.capabilities.contexts)
                        assertEquals(0, pauses)
                        sourcePermit = ExecutionPermit(rxId(31), requireNotNull(latest.get()).operationId, "2026-10-14T12:00:15Z",
                            body.snapshot.expected(), requireNotNull(latest.get()).action, null)
                        latest.set(requireNotNull(latest.get()).copy(sequence = 2, execution = Execution.Authorized, executionId = requireNotNull(sourcePermit).executionId))
                        response(connectedJson.encodeToJsonElement(requireNotNull(sourcePermit)))
                    }
                    request.path!!.endsWith("/authorize-channel-next") -> {
                        val body = connectedJson.decodeFromString<AuthorizeChannelNext>(request.body.readUtf8())
                        originalPacket = body
                        assertTrue(body.validFor(requireNotNull(sourcePermit)))
                        assertEquals(1, pauses); assertEquals(1L, body.closedExecutor.dispatchBarrier); assertEquals(1L, body.closedExecutor.drainedThrough)
                        val saved = memory.records.values.single(); sourcePending = saved
                        assertEquals(ChannelSourcePhase.External, saved.source!!.phase)
                        assertEquals(if (personal) ChannelSourcePurpose.SkipTurn else ChannelSourcePurpose.Checkpoint, saved.source!!.purpose)
                        assertEquals(ChannelSourceAction(saved).identifiedObservationJson, body.observation.toString())
                        val sdk = body.observation.jsonObject.getValue("request").jsonObject
                        val command = sdk.getValue("command").jsonObject
                        assertEquals(if (personal) "skip_turn" else "checkpoint", command.getValue("kind").jsonPrimitive.content)
                        assertFalse(command.containsKey("reason")); assertEquals(9L, sdk.getValue("expected_mode_revision").jsonPrimitive.long)
                        assertEquals(9L, sdk.getValue("expected_session_revision").jsonPrimitive.long)
                        val sample = command.getValue("observation").jsonObject
                        assertEquals(48000L, sample.getValue("position_ms").jsonPrimitive.long)
                        assertEquals(2L, sample.getValue("event_sequence").jsonPrimitive.long)
                        assertNotEquals(body.sourceSnapshot.position!!.eventSequence, sample.getValue("event_sequence").jsonPrimitive.long)
                        assertNull(body.runtime.context); assertNull(body.runtime.position); assertEquals(RuntimeState.Idle, body.runtime.state)
                        assertEquals(setOf(if (personal) ActionKind.NextTurn else ActionKind.NextItem), body.runtime.capabilities.actions.toSet().intersect(
                            setOf(ActionKind.NextEpisode, ActionKind.NextItem, ActionKind.NextTurn)))
                        assertTrue(body.runtime.fence.localGeneration > body.sourceSnapshot.fence.localGeneration)
                        val first = requireNotNull(latest.get()).copy(sequence = 3, execution = if (noLoad) Execution.Observed else Execution.Authorized,
                            executionId = if (noLoad) requireNotNull(sourcePermit).executionId else rxId(32), reason = "canonical_channel_next_after_native_closure")
                        latest.set(first)
                        if (noLoad) response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Facts(first, ChannelStartOutcome.Waiting)))
                        else {
                            facts = ChannelModeResponse(ChannelMode(10, CH_CHANNEL, CH_DEVICE, 4), listOf(ChannelSessionDocument.Finite(finiteSession(nextTicket, 10))))
                            targetPermit = ExecutionPermit(rxId(32), first.operationId, "2026-10-14T12:00:15Z", body.runtime.expected(), first.action,
                                com.ferrex.android.core.companion.wire.PreparedPlayback.FiniteChannel(10, 10,
                                    connectedJson.decodeFromString<ChannelPlaybackTicket>(connectedJson.encodeToString(nextTicket)), 17, 60000))
                            response(connectedJson.encodeToJsonElement<ChannelStartReply>(ChannelStartReply.Prepare(first, requireNotNull(targetPermit))))
                        }
                    }
                    request.path!!.endsWith("/observed") -> {
                        val body = connectedJson.decodeFromString<ObservedCommand>(request.body.readUtf8())
                        assertEquals(requireNotNull(targetPermit).executionId, body.executionId)
                        val first = requireNotNull(latest.get()).copy(sequence = 4, execution = Execution.Observed, observed = body.effect)
                        latest.set(first); response(connectedJson.encodeToJsonElement(first))
                    }
                    request.path!!.endsWith("/selected") -> response(connectedJson.encodeToJsonElement<ChannelStartReply>(
                        ChannelStartReply.Facts(requireNotNull(latest.get()), if (noLoad) ChannelStartOutcome.Waiting else null)))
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
                CompanionServiceClock.capture(enrollment.serverTime, 100), { 100 }, { sourceCommits++ })
            channels.installReceiverSourceOwner(sourceOwner)
            assertNotNull(actual { current.refreshPosition() })
            val originalContext = host.context as ChannelExecutionContext
            events.paused(); runCurrent()
            assertNull(channels.controller.admittedState().pending)
            assertEquals(8L, originalContext.channel.modeRevision); assertEquals(9L, originalContext.receiverSourceContext().modeRevision)
            assertNotNull(actual { current.refreshPosition() })
            val snapshot = requireNotNull(current.authorizationSnapshot()).snapshot
            val action = if (personal) Action.NextTurn else Action.NextItem
            val pending = CommandReceipt(1, rxId(47), 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", snapshot.expected(),
                action, Execution.Pending, null, null, null)
            latest.set(pending)
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            val delivery = CommandDelivery(1, pending, "a".repeat(64))
            val consumer = ServiceChannelSourceReplacementBinding(endpoint, client, supervisor, { current },
                CompanionServiceClock.capture(enrollment.serverTime, 100), { 100 }, { installed++; assertEquals(2, loads) })
            actual { consumer.onDelivery(delivery) }
            assertNull("Controlled HTTP assertion", httpFailure.get())
            assertNull("Failure=${consumer.lastFailure}; paths=${synchronized(paths) { paths.toList() }}; journal=${nativeStore.read(current.scope)}", consumer.lastFailure)
            assertNotNull(originalPacket); assertTrue(memory.records.isEmpty()); assertEquals(1, sourceCommits); assertEquals(1, pauses)
            assertEquals(2, delegate.mutations.size) // Only original normal Resume and earlier normal Checkpoint; Next/Skip has no SDK HTTP replay.
            val saved = nativeStore.read(current.scope)
            assertNotNull(saved.channelReplacements.single().sourceSettledReceipt)
            if (noLoad) {
                assertEquals(1, loads); assertEquals(0, contentLookups); assertEquals(0, installed)
                assertEquals(ChannelStartOutcome.Waiting, saved.channelReplacements.single().firstResult!!.noLoadOutcome)
                assertTrue(saved.records.isEmpty()); assertEquals(0L, saved.lastDispatchSequence); assertNull(saved.executorInstanceId)
                assertEquals(RuntimeState.Idle, current.publicationSnapshot()!!.state); assertNull(current.publicationSnapshot()!!.context)
            } else {
                assertEquals(2, loads); assertEquals(1, contentLookups); assertEquals(1, installed)
                val issued = (host.context as ChannelExecutionContext).servicesPrepared!!
                assertEquals(17L, issued.initialViewingRevision); assertEquals(60000L, issued.resumePositionMs)
                assertEquals(nextTicket, (issued.context as ChannelPlaybackContext.Finite).ticket)
                assertEquals(1L, saved.lastDispatchSequence); assertEquals(1, saved.records.size)
                assertEquals(ReceiverAuthorizationKind.ChannelReplacement, saved.records.single().authorizationKind)
                assertEquals(requireNotNull(targetPermit).prepared!!.issuedContext(), current.publicationSnapshot()!!.context)
            }
            val posts = synchronized(paths) { paths.count { it.startsWith("POST") } }
            actual { consumer.onDelivery(delivery) }; actual { consumer.retryOriginalFirstResult(pending.operationId) }
            assertEquals(posts, synchronized(paths) { paths.count { it.startsWith("POST") } })
            assertEquals(if (noLoad) 1 else 2, loads); assertEquals(1, pauses); assertEquals(1, sourceCommits)
            assertTrue(channels.retryReceiverSource(ChannelSourceAction(requireNotNull(sourcePending))) !is ApiResult.Success)
            current.executor.fence(); current.executor.drain()
        } finally {
            sessions.forEach { it.closePublication() }; host.finish(authorized = false); host.close(); queues.forEach { it.release() }
            server.shutdown(); root.toFile().deleteRecursively(); Dispatchers.resetMain()
        }
    }
}
