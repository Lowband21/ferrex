package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Controlled HTTP/store fixtures; no physical closure, allocation, decoder or SDK effects claimed. */
class QueueBoundaryClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = "2026-10-14T02:00:00Z"
    private val until = "2026-10-14T02:00:30Z"
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private val actions = listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)
    private val contexts = listOf(ContextKind.Ordinary, ContextKind.FiniteChannel, ContextKind.PersonalChannel)
    private fun cap() = ConnectedServiceCapabilities(1, contexts, actions, true, true, true, false, 64, 64, 30, 15)
    private fun receiver() = ReceiverKey(wireId(91).value, wireId(22).value)
    private fun boundary(n: Int): SubmitQueueBoundary {
        val context = ordinary().copy(binding = ordinary().binding.copy(viewingId = wireId(300 + n), deliveryId = wireId(400 + n)))
        val source = snapshot().copy(context = context, state = RuntimeState.Ended, capabilities = ReceiverCapabilities(contexts, actions))
        return SubmitQueueBoundary(1, id(n), at, until, 2, source.expected(), source,
        buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject {
            put("command_id", wireId(500 + n).value); put("binding", connectedJson.encodeToJsonElement(context.binding))
            put("local_engine_generation", 81); put("event_sequence", 403)
            put("position_ms", 30_000); put("duration_ms", 100_000); put("terminal", "eof"); put("expected_viewing_revision", 13)
        }) }, RetiredExecutorQuiescence(id(60 + n), wireId(77), 4, 4))
    }
    private fun runtime() = snapshot().copy(fence = snapshot().fence.copy(localGeneration = 5), sequence = 6,
        context = null, state = RuntimeState.Idle, position = null, capabilities = ReceiverCapabilities(contexts, actions))
    private fun receipt(original: SubmitQueueBoundary, choice: QueueBoundaryChoice) = QueueBoundaryReceipt(1, original.operationId, 1, at, until,
        original.expected, 2, choice, if (choice == QueueBoundaryChoice.AdvanceNormally) QueueBoundaryState.NormalAdvanceSelected else QueueBoundaryState.Selected,
        choice != QueueBoundaryChoice.AdvanceNormally, null, null, null)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun client(server: MockWebServer, root: java.io.File, live: AtomicBoolean = AtomicBoolean(true), session: WireUuid = wireId(90)): ConnectedCompanionClient {
        val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", session.value,
            wireId(91).value, ordinary().binding.deviceId.value)
        return ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", live::get), OkHttpClient(), CompanionCommandJournal(root))
    }
    private suspend fun negotiate(server: MockWebServer, client: ConnectedCompanionClient) {
        server.enqueue(reply(cap())); assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
    }

    @Test fun canonicalEofAndFirstPreparedLoadPreserveExactBodiesOriginalExpectationAndActualStartedWhileColdFactsNeverLoad() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, root); negotiate(server, client)
            val original = boundary(1)
            val entry = QueueEntry(wireId(40), wireId(41), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val choice = QueueBoundaryChoice.StartEntry(entry)
            server.enqueue(reply(QueueSnapshot(1, 2, listOf(entry), emptyList(), ContextKind.FiniteChannel, false)))
            assertTrue(client.ownQueue(receiver()) is CompanionHttpResult.Success)
            assertEquals("/api/v1/companion/connected/receivers/${receiver().incarnation}/queue", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            val captured = (client.prepareQueueBoundary(receiver(), original) as CompanionHttpResult.Success).value
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AwaitRuntime(receipt(original, choice))))
            val decision = ((client.submitQueueBoundary(captured) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AwaitRuntime).decision
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/receivers/${receiver().incarnation}/queue/eof", sent.path)
            assertArrayEquals(captured.originalBytes(), sent.body.readByteArray())
            assertEquals(CompanionHttpFailure.AlreadyConsumed, (client.submitQueueBoundary(captured) as CompanionHttpResult.Failure).reason)
            assertNull(decision.takeForNormalOwner { true }); assertNotNull(decision.takeForRuntime { true }); assertNull(decision.takeForRuntime { true })
            val packet = PrepareQueueBoundary(1, id(30), at, runtime())
            val body = " \n" + connectedJson.encodeToString(packet) + "\n " // Caller-owned exact bytes survive I/O and cold storage.
            val prepared = PreparedPlayback.Ordinary(ordinary().binding, 13, 1000)
            val permit = QueueBoundaryPermit(wireId(50), original.operationId, until, packet.runtime.expected(), prepared)
            val authorized = receipt(original, choice).copy(sequence = 2, queueRevision = 3, state = QueueBoundaryState.LoadAuthorized, executionId = permit.executionId)
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.Prepare(authorized, permit)))
            val result = ((client.prepareQueueBoundaryRuntime(decision, body) as CompanionHttpResult.Success).value as QueueBoundaryPreparationResult.Prepared).authorization
            val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queue-boundaries/${original.operationId.value}/prepare", posted.path)
            assertEquals(body, posted.body.readUtf8())
            assertEquals(original.expected, result.originalExpected); assertEquals(runtime().expected(), result.permit.expected)
            assertNotEquals(result.originalExpected, result.permit.expected)
            assertNull(result.takeForExecutor { false }); assertNotNull(result.takeForExecutor { true }); assertNull(result.takeForExecutor { true })
            val recovered = (client(server, root).recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            assertArrayEquals(captured.originalBytes(), recovered.originalBytes()); assertArrayEquals(body.toByteArray(), recovered.preparationBytes())
            assertEquals(packet, recovered.preparation)
            server.enqueue(reply(authorized))
            assertEquals(authorized, (client.queueBoundaryFacts(recovered) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val count = server.requestCount
            assertEquals(CompanionHttpFailure.BindingChanged, (client(server, root, session = wireId(99)).queueBoundaryFacts(recovered) as CompanionHttpResult.Failure).reason)
            assertEquals(count, server.requestCount)
            val context = prepared.boundaryContext()
            val actual = runtime().copy(sequence = 7, state = RuntimeState.Paused, context = context, position = null)
            val observed = ObservedCommand(permit.executionId, null, ObservedEffect.Started(context, null), actual)
            val observedBytes = connectedJson.encodeToString(observed)
            server.enqueue(reply(authorized.copy(sequence = 3, state = QueueBoundaryState.Started, observed = observed.effect)))
            val done = (client.observeQueueBoundary(recovered, permit, observedBytes) as CompanionHttpResult.Success).value
            assertEquals(QueueBoundaryState.Started, done.state)
            assertEquals(observedBytes, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            assertNull((done.observed as ObservedEffect.Started).firstPosition) // Resume1000 is never a made-up actual sample.
            val facts = (client(server, root).recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            assertEquals(done, facts.lastReceipt)
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") })
        } finally { server.shutdown() }
    }

    @Test fun normalDelegationIsFirstOnlyAndFactsOrChangedPublicationNeverCreateAnotherSdkOrLoadHandoff() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val live = AtomicBoolean(true); val client = client(server, root, live); negotiate(server, client)
            val original = boundary(2); val captured = (client.prepareQueueBoundary(receiver(), original) as CompanionHttpResult.Success).value
            val normal = receipt(original, QueueBoundaryChoice.AdvanceNormally)
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AdvanceNormally(normal)))
            val first = ((client.submitQueueBoundary(captured) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AdvanceNormally).decision
            server.takeRequest(1, TimeUnit.SECONDS)
            assertFalse(first.receipt.eofAccepted); assertNull(first.takeForRuntime { true })
            assertNotNull(first.takeForNormalOwner { true }); assertNull(first.takeForNormalOwner { true })
            val recovered = (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            server.enqueue(reply(normal)); assertEquals(normal, (client.queueBoundaryFacts(recovered) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val another = boundary(3); val prepared = (client.prepareQueueBoundary(receiver(), another) as CompanionHttpResult.Success).value
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.Facts(receipt(another, QueueBoundaryChoice.AdvanceNormally))))
            assertTrue((client.submitQueueBoundary(prepared) as CompanionHttpResult.Success).value is QueueBoundaryDecisionResult.Facts)
            server.takeRequest(1, TimeUnit.SECONDS)
            val third = boundary(4); val originalThird = (client.prepareQueueBoundary(receiver(), third) as CompanionHttpResult.Success).value
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AdvanceNormally(receipt(third, QueueBoundaryChoice.AdvanceNormally))))
            val revoked = ((client.submitQueueBoundary(originalThird) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AdvanceNormally).decision
            server.takeRequest(1, TimeUnit.SECONDS); live.set(false)
            assertNull(revoked.takeForNormalOwner { true })
            assertEquals(CompanionHttpFailure.BindingChanged, (client.prepareQueueBoundaryRuntime(revoked, connectedJson.encodeToString(PrepareQueueBoundary(1, id(31), at, runtime()))) as CompanionHttpResult.Failure).reason)
        } finally { server.shutdown() }
    }

    @Test fun preparationFactsAndRefusedInputCannotCreateLoadAuthorityOrEraseAcceptedEof() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, root); negotiate(server, client)
            val original = boundary(10)
            val before = server.requestCount
            assertEquals(CompanionHttpFailure.InvalidRequest, (client.prepareQueueBoundary(receiver(), original.copy(closedExecutor = null)) as CompanionHttpResult.Failure).reason)
            assertEquals(CompanionHttpFailure.InvalidRequest, (client.prepareQueueBoundary(receiver(), original.copy(closedExecutor = original.closedExecutor!!.copy(drainedThrough = 3))) as CompanionHttpResult.Failure).reason)
            assertEquals(before, server.requestCount)
            val choice = QueueBoundaryChoice.ResumeContinuation(ContextKind.FiniteChannel)
            val first = receipt(original, choice)
            val captured = (client.prepareQueueBoundary(receiver(), original) as CompanionHttpResult.Success).value
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AwaitRuntime(first)))
            val decision = ((client.submitQueueBoundary(captured) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AwaitRuntime).decision
            server.takeRequest(1, TimeUnit.SECONDS); assertNotNull(decision.takeForRuntime { true })
            val packet = PrepareQueueBoundary(1, id(35), at, runtime())
            val count = server.requestCount
            val wrong = packet.copy(runtime = packet.runtime.copy(fence = packet.runtime.fence.copy(controlEpoch = 4)))
            assertEquals(CompanionHttpFailure.InvalidRequest, (client.prepareQueueBoundaryRuntime(decision, connectedJson.encodeToString(wrong)) as CompanionHttpResult.Failure).reason)
            assertEquals(count, server.requestCount)
            val facts = first.copy(sequence = 2, state = QueueBoundaryState.LoadUnknown, executionId = wireId(80))
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.Facts(facts)))
            val result = (client.prepareQueueBoundaryRuntime(decision, connectedJson.encodeToString(packet)) as CompanionHttpResult.Success).value
            assertEquals(QueueBoundaryPreparationResult.Facts(facts), result)
            assertEquals("POST", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            assertEquals(CompanionHttpFailure.AlreadyConsumed, (client.prepareQueueBoundaryRuntime(decision, connectedJson.encodeToString(packet)) as CompanionHttpResult.Failure).reason)
            val cold = (client(server, root).recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            assertTrue(cold.lastReceipt!!.eofAccepted); assertEquals(facts, cold.lastReceipt)
            assertEquals(packet, cold.preparation)
            assertNull(cold.lastReceipt.observed)
        } finally { server.shutdown() }
    }
}
