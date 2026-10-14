package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class QueueHeadResumeClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun explicitIdleHeadUsesExactAcceptedTargetAndIntentWithoutSkippingOrClearingReturnAndColdReadsCannotLoad() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val at = request().issuedAt; val until = request().expiresAt
            fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
            val root = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
            val actions = listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)
            server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, actions, true, true, true, false, 64, 64, 30, 15)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val idle = snapshot().copy(context = null, position = null, state = RuntimeState.Idle, capabilities = ReceiverCapabilities(ContextKind.entries, actions))
            val first = QueueEntry(wireId(30), wireId(31), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val second = QueueEntry(wireId(32), wireId(33), StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(34)), StartIntent.Resume))
            val queue = QueueSnapshot(1, 4, listOf(first, second), emptyList(), ContextKind.FiniteChannel, false)
            val command = SubmitCommand(1, id(1), at, until, wireId(21), 2, idle.expected(), Action.PlaySelected(first.target, Placement.Now))
            val intent = SubmitQueueReturnResume(command, 4)
            val receiver = ReceiverKey(wireId(91).value, wireId(22).value)
            val count = server.requestCount
            assertTrue(client.prepareQueueReturnResume(intent, receiver, queue) is CompanionHttpResult.Failure)
            for ((bad, q) in listOf(intent.copy(command = command.copy(action = Action.PlaySelected(second.target, Placement.Now))) to queue,
                intent.copy(expectedQueueRevision = 3) to queue, intent to queue.copy(unavailableEntryIds = listOf(first.entryId)), intent to queue.copy(boundaryPending = true)))
                assertTrue(client.prepareQueuePlaybackResume(bad, receiver, q) is CompanionHttpResult.Failure)
            assertEquals(count, server.requestCount)
            assertFalse(connectedJson.encodeToJsonElement(intent).jsonObject.containsKey("retired_queue"))
            val captured = (client.prepareQueuePlaybackResume(intent, receiver, queue) as CompanionHttpResult.Success).value
            val pending = CommandReceipt(1, command.operationId, 1, at, until, command.expected, command.action, Execution.Pending, null, null, null)
            server.enqueue(reply(pending)); assertEquals(pending, (client.submitQueueReturnResume(captured) as CompanionHttpResult.Success).value)
            val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queue-playback-resumes", posted.path); assertArrayEquals(captured.originalBytes(), posted.body.readByteArray())
            assertTrue(client.submitQueueReturnResume(captured) is CompanionHttpResult.Failure)
            val cold = (client.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            assertEquals(intent, cold.queueReturnIntent)
            server.enqueue(reply(pending)); assertTrue(client.readback(cold) is CompanionHttpResult.Success)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val actual = idle.copy(fence = idle.fence.copy(localGeneration = 5), sequence = 6)
            val prepared = PreparedPlayback.Ordinary(ordinary().binding.copy(deviceId = wireId(92), viewingId = wireId(60), deliveryId = wireId(61)), 13, 1000)
            val permit = ExecutionPermit(wireId(50), command.operationId, until, actual.expected(), command.action, prepared)
            server.enqueue(reply(permit)); val token = (client.authorizeOrdinaryPlayNow(CommandDelivery(1, pending, "a".repeat(64)), actual) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS); assertEquals(ReceiverAuthorizationPurpose.IdleOrdinaryLoad, token.purpose); assertNotNull(token.takeForExecutor()); assertNull(token.takeForExecutor())
            val grant = ConnectedGrant(wireId(21), 2, wireId(20), wireId(22), until, actions)
            val remaining = queue.copy(revision = 5, entries = listOf(second))
            server.enqueue(reply(remaining)); assertEquals(remaining, (client.queue(grant) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            assertEquals(ContextKind.FiniteChannel, remaining.continuation); assertEquals(second, remaining.entries.single())
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") || it.readText().contains("\"eof\"") || it.readText().contains("continuation_id") })
        } finally { server.shutdown() }
    }
    @Test fun existingGatewayHeadChoiceUsesActualQueueAndOrderChangeCannotReplayTheOldRow() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val at = request().issuedAt; val until = request().expiresAt
            val first = QueueEntry(wireId(30), wireId(31), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val second = QueueEntry(wireId(32), wireId(33), StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(34)), StartIntent.Resume))
            val queue = java.util.concurrent.atomic.AtomicReference(QueueSnapshot(1, 4, listOf(first, second), emptyList(), ContextKind.FiniteChannel, false))
            val submitted = java.util.concurrent.CopyOnWriteArrayList<SubmitQueueReturnResume>()
            val actions = listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)
            val idle = snapshot().copy(context = null, position = null, state = RuntimeState.Idle, capabilities = ReceiverCapabilities(ContextKind.entries, actions))
            val presence = ReceiverPresence(wireId(22), wireId(60), wireId(63), "TV", ReceiverPlatform.AndroidTv, 1, Instant.parse(at).plusSeconds(300).toString(), PresenceState.Fresh)
            val selected = SelectionGrant(wireId(70), 1, presence, emptyList(), presence.expiresAt, SelectionState.Active)
            val grant = ConnectedGrant(wireId(71), 1, selected.grantId, presence.incarnation, presence.expiresAt, actions)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                    "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, ContextKind.entries, actions, true, true, true, false, 64, 64, 30, 15))
                    "/api/v1/companion/targets" -> reply(listOf(presence))
                    "/api/v1/companion/grants" -> reply(selected)
                    "/api/v1/companion/connected/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(idle)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(queue.get())
                    "/api/v1/companion/connected/queue-playback-resumes" -> {
                        val intent = connectedJson.decodeFromString<SubmitQueueReturnResume>(request.body.readUtf8()); submitted += intent
                        reply(CommandReceipt(1, intent.command.operationId, 1, at, until, intent.command.expected, intent.command.action, Execution.Pending, null, null, null))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            gateway.bind(client); assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(ReceiverKey(wireId(60).value, wireId(22).value)))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 4L) delay(10) }
            val feature = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, { 1000 })
            val frame = CompanionActionFence.capture(gateway.controller.state.value)!!
            val target1 = CompanionStartTarget.Episode(ordinary().binding.mediaId.id.value, CompanionStartIntent.Resume)
            val target2 = CompanionStartTarget.Movie(wireId(34).value, CompanionStartIntent.Resume)
            assertFalse(feature.stageDisplayedQueuePlaybackResume(target2, frame))
            assertTrue(feature.stageDisplayedQueuePlaybackResume(target1, frame)); val old = feature.playChoice.value!!
            queue.set(queue.get().copy(revision = 5, entries = listOf(second, first))); assertTrue(gateway.refresh())
            val count = server.requestCount
            assertNull(feature.choosePlacement(old, com.ferrex.android.core.companion.Placement.Now)); assertEquals(count, server.requestCount)
            assertTrue(feature.stageDisplayedQueuePlaybackResume(target2, CompanionActionFence.capture(gateway.controller.state.value)!!))
            val result = feature.choosePlacement(feature.playChoice.value!!, com.ferrex.android.core.companion.Placement.Now)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            val intent = submitted.single(); assertEquals(5L, intent.expectedQueueRevision); assertEquals(second.target, (intent.command.action as Action.PlaySelected).target)
            assertEquals(listOf(second.entryId.value, first.entryId.value), gateway.controller.state.value.observation!!.oneOffs.map { it.id })
            assertEquals(CompanionContinuation.FiniteChannel, gateway.controller.state.value.observation!!.continuation)
            assertEquals(CompanionPlaybackStatus.Idle, gateway.controller.state.value.observation!!.status)
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }
}
