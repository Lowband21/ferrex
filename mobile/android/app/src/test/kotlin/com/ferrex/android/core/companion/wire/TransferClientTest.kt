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

/** Controlled paired HTTP/store checks; no physical pause, drain, ownership change or decoder proof. */
class TransferClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt
    private val until = request().expiresAt
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private fun source() = snapshot().copy(capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.Transfer)))
    private fun empty(generation: Long = 4, sequence: Long = 5) = source().copy(fence = ReceiverFence(wireId(23), 3, generation), sequence = sequence,
        context = null, state = RuntimeState.Idle, position = null)
    private fun original(n: Int = 1) = SubmitTransfer(1, id(n), at, until, TransferEndpoint(wireId(21), 2, source().expected(), 2),
        TransferEndpoint(wireId(24), 2, empty().expected(), 1), Placement.Now)
    private fun accepted(request: SubmitTransfer) = TransferReceipt(1, request.operationId, wireId(31), 1, at, until,
        request.source.expected.fence.incarnation, request.destination.expected.fence.incarnation, 2, 1, TransferState.Accepted,
        false, false, null, null, null, null, null, null)
    private fun delivery(request: SubmitTransfer, destination: Boolean, receipt: TransferReceipt = accepted(request)) =
        TransferDelivery(if (destination) receipt.destinationOperationId else request.operationId, "a".repeat(64), request, receipt)
    private fun receiver(destination: Boolean) = ReceiverKey(wireId(91).value, wireId(if (destination) 23 else 22).value)
    private fun client(server: MockWebServer, root: java.io.File = temporary.newFolder(), session: Int = 90,
        live: AtomicBoolean = AtomicBoolean(true)) = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'),
            "account", "login", "pub-$session", wireId(session).value, wireId(91).value, wireId(92).value),
            server.url("/").toString(), "fixture", live::get), OkHttpClient(), CompanionCommandJournal(root))
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private suspend fun negotiated(server: MockWebServer, client: ConnectedCompanionClient) {
        server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.Transfer), true, true, true, true, 64, 64, 30, 15)))
        assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
    }
    private fun targetPrepared() = PreparedPlayback.Ordinary(ordinary().binding.copy(deviceId = wireId(92), deliveryId = wireId(94), serverGeneration = 6, revision = 7), 13, 1000)

    @Test fun submissionRefusalSurvivesRestartWithoutBecomingAnUncertainTransferOrReplaying() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val active = client(server, root); negotiated(server, active)
            for (status in listOf(409, 503)) {
                val request = original(status)
                val prepared = (active.prepareTransfer(request) as CompanionHttpResult.Success).value
                server.enqueue(MockResponse().setResponseCode(status).setBody(
                    """{"error":{"code":"previous_viewing_unresolved","delivery":"${if (status == 409) "rejected" else "uncertain"}"}}"""))
                val result = active.submitTransfer(prepared) as CompanionHttpResult.Failure
                assertEquals(if (status == 409) CompanionDelivery.Rejected else CompanionDelivery.Uncertain, result.delivery)
                assertEquals("previous_viewing_unresolved", result.code)
                server.takeRequest(1, TimeUnit.SECONDS)
                val count = server.requestCount
                val restored = client(server, root)
                val record = (restored.recoverTransfers() as CompanionHttpResult.Success).value.single { it.operationId == request.operationId }
                assertEquals(if (status == 409) CompanionJournalPhase.Settled else CompanionJournalPhase.Uncertain, record.phase)
                assertNull(record.lastReceipt)
                assertTrue(active.submitTransfer(prepared) is CompanionHttpResult.Failure)
                assertEquals(count, server.requestCount)
                if (status == 409) {
                    server.enqueue(reply(accepted(request)))
                    assertEquals(CompanionHttpFailure.InvalidResponse, (restored.transferFacts(record) as CompanionHttpResult.Failure).reason)
                    server.takeRequest(1, TimeUnit.SECONDS)
                    assertEquals(CompanionJournalPhase.Settled, (restored.recoverTransfers() as CompanionHttpResult.Success).value.single { it.operationId == request.operationId }.phase)
                }
            }
        } finally { server.shutdown() }
    }

    @Test fun uncertainStructuredRejectionNeverBecomesSafeToRetryEvenWithAConflictStatus() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val active = client(server); negotiated(server, active)
            val original = original(777)
            val prepared = (active.prepareTransfer(original) as CompanionHttpResult.Success).value
            server.enqueue(MockResponse().setResponseCode(409).setBody(
                """{"error":{"code":"source_pause_unconfirmed","delivery":"uncertain"}}"""))
            val failure = active.submitTransfer(prepared) as CompanionHttpResult.Failure
            assertEquals(CompanionDelivery.Uncertain, failure.delivery)
            assertEquals("source_pause_unconfirmed", failure.code)
            assertEquals(CompanionRecoveryAction.CheckOriginal, failure.playbackProblem(true).recovery)
            assertEquals(CompanionJournalPhase.Uncertain, (active.recoverTransfers() as CompanionHttpResult.Success).value.single().phase)
            assertTrue(active.submitTransfer(prepared) is CompanionHttpResult.Failure)
            assertEquals(2, server.requestCount) // Negotiation plus the original request only.
        } finally { server.shutdown() }
    }

    @Test fun lostAuthorizationMetadataRetiresExactRoleAllocationAndJoinWithoutRecreatingSourceOrDestinationPermit() = runBlocking {
        for (destination in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val client = client(server); negotiated(server, client)
                val original = original(if (destination) 9 else 8)
                val prior = if (destination) accepted(original).copy(sequence = 3, state = TransferState.SourcePausedObserved, sourceExecutionId = wireId(50))
                    else accepted(original)
                val delivered = delivery(original, destination, prior)
                val authorization = if (destination) connectedJson.encodeToString(PrepareTransferDestination(id(20), at, empty(5, 6)))
                    else connectedJson.encodeToString(AuthorizeTransferSource(id(20), at, source()))
                server.enqueue(MockResponse().setResponseCode(503))
                val lost = if (destination) client.prepareTransferDestination(receiver(true), delivered, authorization)
                    else client.authorizeTransferSource(receiver(false), delivered, authorization)
                assertEquals(CompanionDelivery.Uncertain, (lost as CompanionHttpResult.Failure).delivery)
                assertEquals(authorization, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                val renewed = client(server, session = 99)
                val role = if (destination) TransferEndpointRole.Destination else TransferEndpointRole.Source
                val factual = prior.copy(sequence = 4, state = TransferState.Superseded, sourceExecutionId = wireId(50),
                    ownershipCommitted = destination, destinationExecutionId = if (destination) wireId(51) else null)
                val queue = QueueSnapshot(1, 3, emptyList(), emptyList(), null, false)
                val oldFacts = RetiredTransferFacts(1, wireId(90), role, true, true, factual, queue, queue,
                    !destination, destination, null, null)
                server.enqueue(reply(oldFacts))
                assertEquals(oldFacts, (renewed.retiredTransferEndpointFacts(client.authority.serverOrigin, wireId(90), original, role) as CompanionHttpResult.Success).value)
                assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
                val knownDelivery = delivered.copy(receipt = factual)
                val sourceClosure = RetiredExecutorQuiescence(id(25), wireId(77), 4, 4)
                val closed = RetiredExecutorQuiescence(id(26), wireId(78), 0, 0)
                val packet = RetireTransferEndpoint(1, id(27), at, wireId(90), if (destination) factual.destinationExecutionId else factual.sourceExecutionId,
                    if (destination) empty(5, 6).fence else source().fence, closed)
                val before = server.requestCount
                assertEquals(CompanionDelivery.NotDispatched, (renewed.retireTransferEndpoint(client.authority.serverOrigin, wireId(90), knownDelivery,
                    role, null, null, sourceClosure, connectedJson.encodeToString(packet)) as CompanionHttpResult.Failure).delivery)
                for (bad in listOf(packet.copy(executionId = wireId(999)), packet.copy(expected = packet.expected.copy(localGeneration = 1)),
                    packet.copy(quiescence = closed.copy(drainedThrough = 1)))) {
                    assertEquals(CompanionDelivery.NotDispatched, (renewed.retireTransferEndpointMetadata(client.authority.serverOrigin, wireId(90), knownDelivery,
                        role, authorization, sourceClosure, connectedJson.encodeToString(bad)) as CompanionHttpResult.Failure).delivery)
                }
                if (destination) assertEquals(CompanionDelivery.NotDispatched, (renewed.retireTransferEndpointMetadata(client.authority.serverOrigin, wireId(90), knownDelivery,
                    role, authorization, sourceClosure, connectedJson.encodeToString(packet.copy(quiescence = sourceClosure))) as CompanionHttpResult.Failure).delivery)
                assertEquals(CompanionDelivery.NotDispatched, (renewed.retireTransferEndpointMetadata(client.authority.serverOrigin, wireId(90), knownDelivery,
                    TransferEndpointRole.Controller, authorization, sourceClosure, connectedJson.encodeToString(packet)) as CompanionHttpResult.Failure).delivery)
                val wrongAuthorization = if (destination) connectedJson.encodeToString(PrepareTransferDestination(id(20), at, empty()))
                    else connectedJson.encodeToString(AuthorizeTransferSource(id(20), at, source().copy(fence = source().fence.copy(localGeneration = 17))))
                assertEquals(CompanionDelivery.NotDispatched, (renewed.retireTransferEndpointMetadata(client.authority.serverOrigin, wireId(90), knownDelivery,
                    role, wrongAuthorization, sourceClosure, connectedJson.encodeToString(packet)) as CompanionHttpResult.Failure).delivery)
                assertEquals(before, server.requestCount)
                val retired = oldFacts.copy(receipt = factual.copy(sequence = 5), sourceRetirementWitnessId = if (destination) null else closed.witnessId,
                    destinationRetirementWitnessId = if (destination) closed.witnessId else null)
                val wrongReceipt = retired.receipt.copy(sourceExecutionId = if (destination) wireId(50) else wireId(999),
                    destinationExecutionId = if (destination) wireId(999) else null)
                server.enqueue(reply(retired.copy(receipt = wrongReceipt)))
                assertEquals(CompanionHttpFailure.InvalidResponse, (renewed.retireTransferEndpointMetadata(client.authority.serverOrigin, wireId(90), knownDelivery,
                    role, authorization, sourceClosure, connectedJson.encodeToString(packet)) as CompanionHttpResult.Failure).reason)
                server.takeRequest(1, TimeUnit.SECONDS)
                server.enqueue(reply(retired)); val bytes = "\n " + connectedJson.encodeToString(packet)
                assertEquals(retired, (renewed.retireTransferEndpointMetadata(client.authority.serverOrigin, wireId(90), knownDelivery,
                    role, authorization, sourceClosure, bytes) as CompanionHttpResult.Success).value)
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/retire", sent.path); assertEquals(bytes, sent.body.readUtf8())
                assertEquals(!destination, retired.sourcePauseEffectUnknown); assertEquals(destination, retired.destinationLoadEffectUnknown)
                val count = server.requestCount
                assertTrue((renewed.recoverTransfers() as CompanionHttpResult.Success).value.isEmpty()); assertEquals(count, server.requestCount)
            } finally { server.shutdown() }
        }
    }

    @Test fun sourceQuiescenceUsesFirstOnlyPermitAndOriginalHeartbeatWithIndependentReporterCounters() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val live = AtomicBoolean(true); val client = client(server, live = live); negotiated(server, client)
            val original = original(); val delivery = delivery(original, false)
            server.enqueue(reply(TransferEventPage(listOf(TransferEvent(1, delivery)), 1, false)))
            assertTrue(client.transferEvents(receiver(false), 0) is CompanionHttpResult.Success)
            assertEquals("/api/v1/companion/connected/receivers/${wireId(22).value}/transfers?after=0", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            server.enqueue(reply(delivery.receipt)); assertTrue(client.acknowledgeTransferDelivery(receiver(false), delivery) is CompanionHttpResult.Success)
            assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/delivered", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            val packet = AuthorizeTransferSource(id(10), at, source())
            val permit = TransferQuiescePermit(original.operationId, wireId(50), until, packet.snapshot.expected())
            val authorized = delivery.receipt.copy(sequence = 2, state = TransferState.SourcePauseAuthorized, sourceExecutionId = permit.executionId)
            val bytes = " \n" + connectedJson.encodeToString(packet) + "\n "
            server.enqueue(reply<TransferReply>(TransferReply.Quiesce(authorized, permit)))
            val token = ((client.authorizeTransferSource(receiver(false), delivery, bytes) as CompanionHttpResult.Success).value as TransferSourceAuthorizationResult.Quiesce).authorization
            val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/authorize-source", posted.path); assertEquals(bytes, posted.body.readUtf8())
            assertNull(token.takeForExecutor { false }); assertNotNull(token.takeForExecutor { true }); assertNull(token.takeForExecutor { true })
            server.enqueue(reply<TransferReply>(TransferReply.Facts(authorized)))
            assertTrue((client.authorizeTransferSource(receiver(false), delivery, bytes) as CompanionHttpResult.Success).value is TransferSourceAuthorizationResult.Facts)
            server.takeRequest(1, TimeUnit.SECONDS)
            val paused = source().copy(sequence = 6, state = RuntimeState.Paused)
            val heartbeat = buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject {
                put("binding", connectedJson.encodeToJsonElement(ordinary().binding)); put("terminal", "heartbeat")
                put("local_engine_generation", 81); put("event_sequence", 403); put("expected_viewing_revision", 13)
                put("position_ms", 30_000); put("duration_ms", 100_000)
            }) }
            val closed = RetiredExecutorQuiescence(id(11), wireId(77), 4, 4)
            val quiesced = QuiescedTransferSource(id(12), at, permit.executionId, 2, paused, closed, heartbeat)
            val observed = authorized.copy(sequence = 3, state = TransferState.SourcePausedObserved)
            val before = server.requestCount
            assertTrue(client.quiesceTransferSource(receiver(false), delivery, permit,
                connectedJson.encodeToString(quiesced.copy(closedExecutor = closed.copy(drainedThrough = 3)))) is CompanionHttpResult.Failure)
            val wrongHeartbeat = JsonObject(heartbeat.toMutableMap().apply { this["request"] = JsonObject(heartbeat.getValue("request").jsonObject.toMutableMap().apply { this["terminal"] = JsonPrimitive("stop") }) })
            assertTrue(client.quiesceTransferSource(receiver(false), delivery, permit, connectedJson.encodeToString(quiesced.copy(heartbeat = wrongHeartbeat))) is CompanionHttpResult.Failure)
            assertEquals(before, server.requestCount)
            val sourceBytes = "\n " + connectedJson.encodeToString(quiesced)
            server.enqueue(reply(observed)); assertEquals(observed, (client.quiesceTransferSource(receiver(false), delivery, permit, sourceBytes) as CompanionHttpResult.Success).value)
            assertEquals(sourceBytes, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            assertFalse(observed.ownershipCommitted); assertNull(observed.observed)
            server.enqueue(reply(observed)); assertEquals(observed, (client.receiverTransferFacts(client.authority.serverOrigin, wireId(90), delivery) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val beforeWrongSession = server.requestCount
            assertTrue(client.receiverTransferFacts(client.authority.serverOrigin, wireId(99), delivery) is CompanionHttpResult.Failure)
            assertEquals(beforeWrongSession, server.requestCount)
            server.enqueue(reply<TransferReply>(TransferReply.Quiesce(authorized, permit)))
            val revoked = ((client.authorizeTransferSource(receiver(false), delivery, bytes) as CompanionHttpResult.Success).value as TransferSourceAuthorizationResult.Quiesce).authorization
            server.takeRequest(1, TimeUnit.SECONDS); live.set(false); assertNull(revoked.takeForExecutor { true })
        } finally { server.shutdown() }
    }

    @Test fun destinationRequiresActualAllocationAndFirstPreparedBeforeActualStartedAndKeepsCommittedFailureSeparate() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server); negotiated(server, client)
            val original = original(2); val sourcePaused = accepted(original).copy(sequence = 3, state = TransferState.SourcePausedObserved, sourceExecutionId = wireId(50))
            val delivery = delivery(original, true, sourcePaused)
            val runtime = empty(5, 6); val packet = PrepareTransferDestination(id(20), at, runtime)
            val p = targetPrepared(); val permit = TransferDestinationPermit(original.operationId, delivery.receipt.destinationOperationId, wireId(51), until, runtime.expected(), p)
            val authorized = sourcePaused.copy(sequence = 4, state = TransferState.DestinationStartAuthorized, ownershipCommitted = true,
                sourceQueueRevision = 3, destinationQueueRevision = 2, destinationExecutionId = permit.executionId)
            val before = server.requestCount
            assertTrue(client.prepareTransferDestination(receiver(true), delivery, connectedJson.encodeToString(packet.copy(runtime = empty()))) is CompanionHttpResult.Failure)
            assertEquals(before, server.requestCount)
            val bytes = " \n" + connectedJson.encodeToString(packet)
            server.enqueue(reply<TransferReply>(TransferReply.Prepare(authorized, permit)))
            val token = ((client.prepareTransferDestination(receiver(true), delivery, bytes) as CompanionHttpResult.Success).value as TransferDestinationAuthorizationResult.Prepared).authorization
            assertEquals(bytes, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8()); assertEquals(original.destination.expected, token.originalExpected)
            assertNotEquals(token.originalExpected, token.permit.expected); assertEquals(13L, (token.permit.prepared as PreparedPlayback.Ordinary).initialViewingRevision)
            assertNotNull(token.takeForExecutor { true }); assertNull(token.takeForExecutor { true })
            server.enqueue(reply<TransferReply>(TransferReply.Facts(authorized)))
            assertTrue((client.prepareTransferDestination(receiver(true), delivery, bytes) as CompanionHttpResult.Success).value is TransferDestinationAuthorizationResult.Facts)
            server.takeRequest(1, TimeUnit.SECONDS)
            val actual = runtime.copy(sequence = 7, context = p.boundaryContext(), state = RuntimeState.Paused, position = null)
            val started = ObservedCommand(permit.executionId, null, ObservedEffect.Started(p.boundaryContext(), null), actual)
            val observed = authorized.copy(sequence = 5, state = TransferState.DestinationStarted, observed = started.effect)
            server.enqueue(reply(observed)); assertEquals(observed, (client.observeTransferDestination(receiver(true), delivery, permit, connectedJson.encodeToString(started)) as CompanionHttpResult.Success).value)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/observed", sent.path)
            assertNull((observed.observed as ObservedEffect.Started).firstPosition)
            val unknown = authorized.copy(sequence = 5, state = TransferState.DestinationStartUnknown)
            server.enqueue(reply(unknown)); assertTrue(client.reportTransferDestinationFailure(receiver(true), delivery, permit,
                connectedJson.encodeToString(ReportFailure(permit.executionId, FailureKind.Unknown))) is CompanionHttpResult.Success)
            server.takeRequest(1, TimeUnit.SECONDS)
            val positive = unknown.copy(sequence = 6, targetFailedBeforeEffect = ReplacementTargetBeforeEffect(permit.executionId, permit.expected.fence))
            server.enqueue(reply(positive)); assertEquals(positive, (client.reportTransferDestinationFailure(receiver(true), delivery, permit,
                connectedJson.encodeToString(ReportFailure(permit.executionId, FailureKind.BeforeEffect))) as CompanionHttpResult.Success).value)
            assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/destination-failed", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            assertTrue(positive.ownershipCommitted); assertNull(positive.observed)
            val sourceClosure = RetiredExecutorQuiescence(id(25), wireId(77), 4, 4)
            val targetClosure = RetiredExecutorQuiescence(id(26), wireId(78), 7, 7)
            val retirement = RetireTransferEndpoint(1, id(27), at, wireId(90), permit.executionId, permit.expected.fence, targetClosure)
            val renewed = client(server, session = 99); val retiredDelivery = delivery.copy(receipt = positive)
            val noPosts = server.requestCount
            assertTrue(renewed.retireTransferEndpoint(client.authority.serverOrigin, wireId(90), retiredDelivery, TransferEndpointRole.Destination, null, permit,
                sourceClosure, connectedJson.encodeToString(retirement.copy(quiescence = targetClosure.copy(executorInstanceId = sourceClosure.executorInstanceId)))) is CompanionHttpResult.Failure)
            assertEquals(noPosts, server.requestCount)
            val queue = QueueSnapshot(1, 3, emptyList(), emptyList(), ContextKind.FiniteChannel, false)
            val facts = RetiredTransferFacts(1, wireId(90), TransferEndpointRole.Destination, true, true, positive.copy(sequence = 7, state = TransferState.Superseded),
                queue, queue, false, false, null, targetClosure.witnessId)
            server.enqueue(reply(facts))
            assertEquals(facts, (renewed.retireTransferEndpoint(client.authority.serverOrigin, wireId(90), retiredDelivery, TransferEndpointRole.Destination, null, permit,
                sourceClosure, connectedJson.encodeToString(retirement)) as CompanionHttpResult.Success).value)
            assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/retire", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
        } finally { server.shutdown() }
    }

    @Test fun senderColdFactsNeverResubmitAndUnknownSourceCannotBeReleasedByCancelOrDestinationClosure() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, root); negotiated(server, client)
            val original = original(3); val accepted = accepted(original)
            val captured = (client.prepareTransfer(original) as CompanionHttpResult.Success).value
            server.enqueue(reply(accepted)); assertEquals(accepted, (client.submitTransfer(captured) as CompanionHttpResult.Success).value)
            val post = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals("/api/v1/companion/connected/transfers", post.path); assertArrayEquals(captured.originalBytes(), post.body.readByteArray())
            assertTrue(client.submitTransfer(captured) is CompanionHttpResult.Failure)
            val cold = (client(server, root).recoverTransfers() as CompanionHttpResult.Success).value.single()
            assertArrayEquals(captured.originalBytes(), cold.originalBytes())
            val unknown = accepted.copy(sequence = 3, state = TransferState.SourcePauseUnknown, sourceExecutionId = wireId(50))
            server.enqueue(reply(unknown)); assertEquals(unknown, (client.transferFacts(cold) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val unresolved = (client.recoverTransfers() as CompanionHttpResult.Success).value.single()
            val renewed = client(server, root, 99)
            val closure = RetiredExecutorQuiescence(id(35), wireId(78), 7, 7)
            val retire = RetireTransferEndpoint(1, id(36), at, wireId(90), null, original.destination.expected.fence, closure)
            val noPosts = server.requestCount
            assertTrue(client.cancelTransfer(unresolved, connectedJson.encodeToString(CancelCommand(unknown.sequence))) is CompanionHttpResult.Failure)
            assertTrue(renewed.retireTransferEndpoint(client.authority.serverOrigin, wireId(90), delivery(original, true, unknown), TransferEndpointRole.Destination,
                null, null, null, connectedJson.encodeToString(retire)) is CompanionHttpResult.Failure)
            assertTrue(renewed.transferFacts(unresolved) is CompanionHttpResult.Failure)
            assertEquals(noPosts, server.requestCount)
            val positive = unknown.copy(sequence = 4, state = TransferState.Cancelled, sourceOwnershipVerifiedAtClose = true,
                sourceFailedBeforeEffect = ReplacementTargetBeforeEffect(wireId(50), original.source.expected.fence))
            server.enqueue(reply(positive)); assertEquals(positive, (client.transferFacts(unresolved) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            val entry = QueueEntry(wireId(80), wireId(81), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val queue = QueueSnapshot(1, 3, listOf(entry), emptyList(), ContextKind.PersonalChannel, false)
            val facts = RetiredTransferFacts(1, wireId(90), TransferEndpointRole.Controller, true, true, positive.copy(sequence = 5, state = TransferState.Superseded),
                queue, QueueSnapshot(1, 1, emptyList(), emptyList(), null, false), false, false, closure.witnessId, null)
            server.enqueue(reply(facts)); assertEquals(facts, (renewed.retiredTransferFacts(unresolved) as CompanionHttpResult.Success).value)
            val get = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals("GET", get.method)
            assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}/recovery?original_auth_session_id=${wireId(90).value}", get.path)
            val saved = (renewed.recoverTransfers() as CompanionHttpResult.Success).value.single()
            assertEquals(facts, saved.retiredFacts); assertEquals(queue, saved.retiredFacts!!.sourceQueue)
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") })
            server.enqueue(reply(facts.copy(endpoint = TransferEndpointRole.Destination)))
            assertEquals(CompanionHttpFailure.InvalidResponse, (renewed.retiredTransferFacts(unresolved) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            server.enqueue(reply(facts.copy(receipt = facts.receipt.copy(sequence = 6, expiresAt = Instant.parse(until).plusSeconds(1).toString()))))
            assertEquals(CompanionHttpFailure.InvalidResponse, (renewed.retiredTransferFacts(unresolved) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(facts, (renewed.recoverTransfers() as CompanionHttpResult.Success).value.single().retiredFacts)
            // A newer quiesced/retired source fact stays known after a delayed older Unknown GET.
            val second = original(9)
            val secondAccepted = accepted(second).copy(destinationOperationId = wireId(32))
            val secondCapture = (client.prepareTransfer(second) as CompanionHttpResult.Success).value
            server.enqueue(reply(secondAccepted)); assertTrue(client.submitTransfer(secondCapture) is CompanionHttpResult.Success)
            server.takeRequest(1, TimeUnit.SECONDS)
            val secondCold = (client.recoverTransfers() as CompanionHttpResult.Success).value.single { it.operationId == second.operationId }
            val secondUnknown = secondAccepted.copy(sequence = 3, state = TransferState.SourcePauseUnknown, sourceExecutionId = wireId(55))
            server.enqueue(reply(secondUnknown)); assertEquals(secondUnknown, (client.transferFacts(secondCold) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            val newerKnown = RetiredTransferFacts(1, wireId(90), TransferEndpointRole.Controller, true, true,
                secondUnknown.copy(sequence = 5, state = TransferState.Superseded), queue, facts.destinationQueue,
                false, false, closure.witnessId, null)
            server.enqueue(reply(newerKnown)); assertEquals(newerKnown, (renewed.retiredTransferFacts(secondCold) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            val staleQueue = queue.copy(revision = 2, entries = emptyList(), continuation = null)
            server.enqueue(reply(newerKnown.copy(receipt = secondUnknown, sourceQueue = staleQueue, sourcePauseEffectUnknown = true)))
            val retained = (renewed.retiredTransferFacts(secondCold) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS)
            assertFalse(retained.sourcePauseEffectUnknown); assertEquals(newerKnown.receipt, retained.receipt)
            assertEquals(queue, retained.sourceQueue); assertEquals(wireId(32), retained.receipt.destinationOperationId)
            assertEquals(wireId(55), retained.receipt.sourceExecutionId); assertEquals(closure.witnessId, retained.sourceRetirementWitnessId)
            server.enqueue(reply(newerKnown.copy(sourcePauseEffectUnknown = true)))
            assertEquals(CompanionHttpFailure.InvalidResponse, (renewed.retiredTransferFacts(secondCold) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            val last = (renewed.recoverTransfers() as CompanionHttpResult.Success).value.single { it.operationId == second.operationId }
            assertFalse(last.retiredFacts!!.sourcePauseEffectUnknown); assertEquals(retained, last.retiredFacts)
            Unit
        } finally { server.shutdown() }
    }

    @Test fun finiteAndPersonalTransferPreserveExistingItemAndPolicyWhileRevisionAdvanceAndCanonicalPreparedRemainDistinct() = runBlocking {
        val ticket = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
        val binding = ChannelViewingBinding(1, wireId(110), wireId(111), wireId(112), ordinary().binding.canonicalMediaKey,
            ProgressPolicy.Independent, wireId(113), 2)
        for (personal in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val client = client(server); negotiated(server, client)
                val old: PlaybackContext = if (personal) PlaybackContext.PersonalChannel(8, 9,
                    PersonalChannelPlaybackTicket(ticket.directiveId, ticket.channelId, ticket.sessionId, ticket.occurrenceId, ticket.serverGeneration,
                        null, ticket.mediaId, ticket.resumePositionMs, binding)) else PlaybackContext.FiniteChannel(8, 9, ticket)
                val raw = source().copy(context = old)
                val original = original(if (personal) 5 else 4).copy(source = original().source.copy(expected = raw.expected()))
                val first = delivery(original, false)
                val advanced = when (old) {
                    is PlaybackContext.FiniteChannel -> old.copy(modeRevision = 9, sessionRevision = 10)
                    is PlaybackContext.PersonalChannel -> old.copy(modeRevision = 9, sessionRevision = 10)
                    else -> error("Wrong fixture")
                }
                val auth = AuthorizeTransferSource(id(40), at, raw.copy(context = advanced, sequence = 6))
                val sourcePermit = TransferQuiescePermit(original.operationId, wireId(50), until, auth.snapshot.expected())
                val sourceAuthorized = first.receipt.copy(sequence = 2, state = TransferState.SourcePauseAuthorized, sourceExecutionId = sourcePermit.executionId)
                server.enqueue(reply<TransferReply>(TransferReply.Quiesce(sourceAuthorized, sourcePermit)))
                assertTrue((client.authorizeTransferSource(receiver(false), first, connectedJson.encodeToString(auth)) as CompanionHttpResult.Success).value is TransferSourceAuthorizationResult.Quiesce)
                server.takeRequest(1, TimeUnit.SECONDS)
                val p: PreparedPlayback = if (personal) PreparedPlayback.PersonalChannel(10, 11,
                    (old as PlaybackContext.PersonalChannel).ticket.copy(directiveId = wireId(114), serverGeneration = 8), 13, 1000)
                    else PreparedPlayback.FiniteChannel(10, 11, ticket.copy(directiveId = wireId(114), serverGeneration = 8), 13, 1000)
                val paused = sourceAuthorized.copy(sequence = 3, state = TransferState.SourcePausedObserved)
                val second = delivery(original, true, paused)
                val runtime = empty(5, 6); val packet = PrepareTransferDestination(id(41), at, runtime)
                val permit = TransferDestinationPermit(original.operationId, second.receipt.destinationOperationId, wireId(51), until, runtime.expected(), p)
                val authorized = paused.copy(sequence = 4, state = TransferState.DestinationStartAuthorized, ownershipCommitted = true,
                    sourceQueueRevision = 3, destinationQueueRevision = 2, destinationExecutionId = permit.executionId)
                server.enqueue(reply<TransferReply>(TransferReply.Prepare(authorized, permit)))
                val token = ((client.prepareTransferDestination(receiver(true), second, connectedJson.encodeToString(packet)) as CompanionHttpResult.Success).value as TransferDestinationAuthorizationResult.Prepared).authorization
                server.takeRequest(1, TimeUnit.SECONDS); assertEquals(p, token.permit.prepared); assertNotNull(token.takeForExecutor { true })
                val context = p.boundaryContext()
                val started = ObservedCommand(permit.executionId, null, ObservedEffect.Started(context, null), runtime.copy(sequence = 7, context = context, state = RuntimeState.Playing))
                val done = authorized.copy(sequence = 5, state = TransferState.DestinationStarted, observed = started.effect)
                server.enqueue(reply(done)); assertTrue(client.observeTransferDestination(receiver(true), second, permit, connectedJson.encodeToString(started)) is CompanionHttpResult.Success)
                val posted = connectedJson.decodeFromString<ObservedCommand>(server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                assertNull(posted.progress); assertNull((posted.effect as ObservedEffect.Started).firstPosition)
                val wrong = when (p) {
                    is PreparedPlayback.PersonalChannel -> p.copy(ticket = p.ticket.copy(viewingBinding = binding.copy(cursorCycle = 3)))
                    is PreparedPlayback.FiniteChannel -> p.copy(ticket = p.ticket.copy(occurrenceId = wireId(115)))
                    else -> error("Wrong fixture")
                }
                server.enqueue(reply<TransferReply>(TransferReply.Prepare(authorized, permit.copy(prepared = wrong))))
                assertEquals(CompanionHttpFailure.InvalidResponse, (client.prepareTransferDestination(receiver(true), second, connectedJson.encodeToString(packet)) as CompanionHttpResult.Failure).reason)
                server.takeRequest(1, TimeUnit.SECONDS)
            } finally { server.shutdown() }
        }
    }
}
