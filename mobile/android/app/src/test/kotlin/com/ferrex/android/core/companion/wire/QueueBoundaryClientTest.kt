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

    private suspend fun issued(server: MockWebServer, client: ConnectedCompanionClient, n: Int): Pair<RecoveredCompanionBoundary, QueueBoundaryPermit> {
        val original = boundary(n)
        val choice = QueueBoundaryChoice.StartEntry(QueueEntry(wireId(40), wireId(41), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume)))
        val captured = (client.prepareQueueBoundary(receiver(), original) as CompanionHttpResult.Success).value
        server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AwaitRuntime(receipt(original, choice))))
        val decision = ((client.submitQueueBoundary(captured) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AwaitRuntime).decision
        server.takeRequest(1, TimeUnit.SECONDS); assertNotNull(decision.takeForRuntime { true })
        val packet = PrepareQueueBoundary(1, id(30 + n), at, runtime())
        val permit = QueueBoundaryPermit(wireId(50 + n), original.operationId, until, packet.runtime.expected(), PreparedPlayback.Ordinary(ordinary().binding, 13, 1000))
        server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.Prepare(receipt(original, choice).copy(sequence = 2,
            queueRevision = 3, state = QueueBoundaryState.LoadAuthorized, executionId = permit.executionId), permit)))
        assertTrue((client.prepareQueueBoundaryRuntime(decision, connectedJson.encodeToString(packet)) as CompanionHttpResult.Success).value is QueueBoundaryPreparationResult.Prepared)
        server.takeRequest(1, TimeUnit.SECONDS)
        return (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single { it.operationId == original.operationId } to permit
    }

    @Test fun lostFirstPreparationCanRetireOnlyFactualExecutionWithOriginalAllocationAndSeparateJoinedTarget() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val active = client(server, root); negotiate(server, active)
            val original = boundary(12)
            val choice = QueueBoundaryChoice.StartEntry(QueueEntry(wireId(40), wireId(41), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume)))
            val captured = (active.prepareQueueBoundary(receiver(), original) as CompanionHttpResult.Success).value
            val selected = receipt(original, choice)
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AwaitRuntime(selected)))
            val decision = ((active.submitQueueBoundary(captured) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AwaitRuntime).decision
            server.takeRequest(1, TimeUnit.SECONDS)
            assertNotNull(decision.takeForRuntime { true })
            val preparation = PrepareQueueBoundary(1, id(42), at, runtime())
            server.enqueue(MockResponse().setResponseCode(503))
            assertEquals(CompanionDelivery.Uncertain, (active.prepareQueueBoundaryRuntime(decision,
                connectedJson.encodeToString(preparation)) as CompanionHttpResult.Failure).delivery)
            assertEquals(connectedJson.encodeToString(preparation), server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            val saved = (active.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            assertEquals(preparation, saved.preparation)
            val refreshed = client(server, root, session = wireId(99))
            val factual = selected.copy(sequence = 3, queueRevision = 3, state = QueueBoundaryState.Superseded, executionId = wireId(62))
            val oldQueue = QueueSnapshot(1, 3, listOf(choice.entry), emptyList(), null, false)
            val oldFacts = RetiredQueueBoundaryFacts(1, wireId(90), true, true, factual, oldQueue, true)
            server.enqueue(reply(oldFacts)); assertEquals(oldFacts, (refreshed.retiredQueueBoundaryFacts(saved) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val known = (refreshed.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            val targetClosure = RetiredExecutorQuiescence(id(92), wireId(78), 0, 0)
            val retirement = RetireQueueBoundary(1, id(91), at, wireId(90), factual.executionId, preparation.runtime.fence, targetClosure)
            val before = server.requestCount
            assertEquals(CompanionDelivery.NotDispatched, (refreshed.retireQueueBoundary(known, null,
                connectedJson.encodeToString(retirement)) as CompanionHttpResult.Failure).delivery)
            for (bad in listOf(retirement.copy(executionId = wireId(999)), retirement.copy(expected = original.snapshot.fence),
                retirement.copy(quiescence = original.closedExecutor!!), retirement.copy(quiescence = targetClosure.copy(drainedThrough = 1)))) {
                assertEquals(CompanionDelivery.NotDispatched, (refreshed.retireQueueBoundaryMetadata(known,
                    connectedJson.encodeToString(bad)) as CompanionHttpResult.Failure).delivery)
            }
            val withoutAllocation = RecoveredCompanionBoundary(known.operationId, known.authority, known.originalAuthSessionId,
                known.originalClientDeviceId, known.receiver, known.phase, known.original, String(known.originalBytes(), Charsets.UTF_8), known.lastReceipt)
            assertEquals(CompanionDelivery.NotDispatched, (refreshed.retireQueueBoundaryMetadata(withoutAllocation,
                connectedJson.encodeToString(retirement)) as CompanionHttpResult.Failure).delivery)
            assertEquals(before, server.requestCount)
            val retired = oldFacts.copy(lastReceipt = factual.copy(sequence = 4), retirementRequestId = retirement.requestId, witnessId = targetClosure.witnessId)
            server.enqueue(reply(retired))
            val exactBody = "\n " + connectedJson.encodeToString(retirement)
            assertEquals(retired, (refreshed.retireQueueBoundaryMetadata(known, exactBody) as CompanionHttpResult.Success).value)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queue-boundaries/${original.operationId.value}/retire", sent.path)
            assertEquals(exactBody, sent.body.readUtf8()); assertTrue(retired.loadEffectUnknown)
            val count = server.requestCount
            val cold = client(server, root, session = wireId(99))
            assertEquals(retired, (cold.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single().retiredFacts)
            assertEquals(count, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun targetNoDispatchRemainsSeparateFromAcceptedEofAcrossFailureRefreshAndColdRetiredFacts() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val active = client(server, root); negotiate(server, active)
            val (original, permit) = issued(server, active, 8)
            val unknown = original.lastReceipt!!.copy(sequence = 3, state = QueueBoundaryState.LoadUnknown)
            val unknownBody = " \n" + connectedJson.encodeToString(ReportFailure(permit.executionId, FailureKind.Unknown))
            server.enqueue(reply(unknown))
            assertEquals(unknown, (active.reportQueueBoundaryFailure(original, permit, unknownBody) as CompanionHttpResult.Success).value)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queue-boundaries/${original.operationId.value}/failed", sent.path)
            assertEquals(unknownBody, sent.body.readUtf8())
            val positive = unknown.copy(sequence = 4, state = QueueBoundaryState.LoadFailedBeforeEffect,
                targetFailedBeforeEffect = ReplacementTargetBeforeEffect(permit.executionId, permit.expected.fence))
            val positiveBody = connectedJson.encodeToString(ReportFailure(permit.executionId, FailureKind.BeforeEffect))
            server.enqueue(reply(positive)); assertEquals(positive, (active.reportQueueBoundaryFailure(original, permit, positiveBody) as CompanionHttpResult.Success).value)
            assertEquals(positiveBody, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            assertTrue(positive.eofAccepted); assertNull(positive.observed)
            val refreshed = client(server, root, session = wireId(99))
            val oldQueue = QueueSnapshot(1, 3, listOf((positive.choice as QueueBoundaryChoice.StartEntry).entry), emptyList(), ContextKind.FiniteChannel, false)
            // A later aggregate packet cannot erase the separately admitted positive target fact.
            val retiredReceipt = positive.copy(sequence = 5, state = QueueBoundaryState.Superseded, targetFailedBeforeEffect = null)
            server.enqueue(reply(RetiredQueueBoundaryFacts(1, wireId(90), true, true, retiredReceipt, oldQueue, true)))
            val facts = (refreshed.retiredQueueBoundaryFacts(original) as CompanionHttpResult.Success).value
            assertFalse(facts.loadEffectUnknown); assertEquals(positive.targetFailedBeforeEffect, facts.lastReceipt.targetFailedBeforeEffect)
            val get = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("GET", get.method)
            assertEquals("/api/v1/companion/connected/queue-boundaries/${original.operationId.value}/retired?original_auth_session_id=${wireId(90).value}", get.path)
            val cold = (client(server, root, session = wireId(99)).recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            assertEquals(facts, cold.retiredFacts); assertEquals(CompanionJournalPhase.Retired, cold.phase)
            assertEquals(oldQueue.entries, cold.retiredFacts!!.queue.entries)
            val before = server.requestCount
            assertTrue(refreshed.queueBoundaryFacts(cold) is CompanionHttpResult.Failure)
            assertTrue(active.retiredQueueBoundaryFacts(original) is CompanionHttpResult.Failure)
            assertEquals(before, server.requestCount)
            server.enqueue(reply(facts.copy(lastReceipt = facts.lastReceipt.copy(sequence = 6, eofAccepted = false))))
            assertEquals(CompanionHttpFailure.InvalidResponse, (refreshed.retiredQueueBoundaryFacts(original) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(facts, (refreshed.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single().retiredFacts)
        } finally { server.shutdown() }
    }

    @Test fun targetRetirementRejectsSourceProofWhileUnissuedBoundaryRetainsQueueWithoutInventedExecution() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val active = client(server, root); negotiate(server, active)
            val (original, permit) = issued(server, active, 9)
            val refreshed = client(server, root, session = wireId(99))
            val source = original.original.closedExecutor!!
            val actual = RetiredExecutorQuiescence(id(89), wireId(88), 7, 7)
            val packet = RetireQueueBoundary(1, id(90), at, wireId(90), permit.executionId, permit.expected.fence, actual)
            val before = server.requestCount
            for (proof in listOf(actual.copy(witnessId = source.witnessId), actual.copy(executorInstanceId = source.executorInstanceId), actual.copy(drainedThrough = 6)))
                assertEquals(CompanionHttpFailure.InvalidRequest, (refreshed.retireQueueBoundary(original, permit,
                    connectedJson.encodeToString(packet.copy(quiescence = proof))) as CompanionHttpResult.Failure).reason)
            assertEquals(before, server.requestCount)
            val oldQueue = QueueSnapshot(1, 3, listOf((original.lastReceipt!!.choice as QueueBoundaryChoice.StartEntry).entry), emptyList(), ContextKind.PersonalChannel, false)
            val facts = RetiredQueueBoundaryFacts(1, wireId(90), true, true, original.lastReceipt.copy(sequence = 3, state = QueueBoundaryState.Superseded),
                oldQueue, true, packet.requestId, actual.witnessId)
            val bytes = " \n" + connectedJson.encodeToString(packet) + "\n "
            server.enqueue(reply(facts)); assertEquals(facts, (refreshed.retireQueueBoundary(original, permit, bytes) as CompanionHttpResult.Success).value)
            val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queue-boundaries/${original.operationId.value}/retire", posted.path); assertEquals(bytes, posted.body.readUtf8())

            val noTarget = boundary(10)
            val captured = (active.prepareQueueBoundary(receiver(), noTarget) as CompanionHttpResult.Success).value
            val choice = original.lastReceipt.choice
            server.enqueue(reply<QueueBoundaryReply>(QueueBoundaryReply.AwaitRuntime(receipt(noTarget, choice))))
            assertTrue((active.submitQueueBoundary(captured) as CompanionHttpResult.Success).value is QueueBoundaryDecisionResult.AwaitRuntime)
            server.takeRequest(1, TimeUnit.SECONDS)
            val cold = (active.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single { it.operationId == noTarget.operationId }
            val noExecution = packet.copy(requestId = id(91), executionId = null, expected = noTarget.snapshot.fence, quiescence = noTarget.closedExecutor!!)
            val noTargetFacts = RetiredQueueBoundaryFacts(1, wireId(90), true, true, cold.lastReceipt!!.copy(sequence = 2, state = QueueBoundaryState.Superseded),
                oldQueue, false, noExecution.requestId, noExecution.quiescence.witnessId)
            val beforeNoTarget = server.requestCount
            assertTrue(refreshed.retireQueueBoundary(cold, permit, connectedJson.encodeToString(noExecution.copy(executionId = permit.executionId))) is CompanionHttpResult.Failure)
            assertEquals(beforeNoTarget, server.requestCount)
            server.enqueue(reply(noTargetFacts))
            assertEquals(noTargetFacts, (refreshed.retireQueueBoundary(cold, null, connectedJson.encodeToString(noExecution)) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            val saved = (refreshed.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single { it.operationId == noTarget.operationId }
            assertNull(saved.retiredFacts!!.lastReceipt.executionId); assertFalse(saved.retiredFacts.loadEffectUnknown)
            assertEquals(oldQueue, saved.retiredFacts.queue); assertTrue(saved.retiredFacts.lastReceipt.eofAccepted)
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") })
        } finally { server.shutdown() }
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
