package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ChannelSourceReplacementClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun client(server: MockWebServer, root: java.io.File, current: () -> Boolean = { true }) = ConnectedCompanionClient(
        CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value),
            server.url("/").toString(), "fixture", current), OkHttpClient(), CompanionCommandJournal(root))
    private suspend fun negotiate(server: MockWebServer, client: ConnectedCompanionClient) {
        server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)))
        assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
    }
    private fun channel(personal: Boolean): PreparedPlayback {
        val t = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
        return if (!personal) PreparedPlayback.FiniteChannel(8, 9, t, 13, 1000) else PreparedPlayback.PersonalChannel(8, 9,
            PersonalChannelPlaybackTicket(t.directiveId, t.channelId, t.sessionId, t.occurrenceId, t.serverGeneration, null, t.mediaId, t.resumePositionMs,
                ChannelViewingBinding(1, wireId(110), wireId(111), wireId(112), ordinary().binding.canonicalMediaKey, ProgressPolicy.Independent, wireId(113), 2)), 13, 1000)
    }
    private fun source(personal: Boolean) = snapshot().copy(context = channel(personal).boundaryContext(),
        capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected)))
    private fun empty(personal: Boolean) = source(personal).copy(sequence = 8, fence = source(personal).fence.copy(localGeneration = 17),
        context = null, state = RuntimeState.Idle, position = null)
    private fun issue() = CompanionRequestIdentity.issue(CompanionServiceClock.capture(request().issuedAt, 1000), 1000)
    private fun packet(personal: Boolean, permit: ExecutionPermit): AuthorizeChannelSourceReplacement {
        val id = issue(); val paused = source(personal).copy(sequence = 6, state = RuntimeState.Paused)
        val context = paused.context!!
        val ticket = when (context) {
            is PlaybackContext.FiniteChannel -> connectedJson.encodeToJsonElement(context.ticket)
            is PlaybackContext.PersonalChannel -> connectedJson.encodeToJsonElement(context.ticket)
            else -> error("Channel required")
        }
        val checkpoint = buildJsonObject {
            put("kind", if (personal) "personal_channel" else "finite_channel")
            put("request", buildJsonObject {
                put("command_id", wireId(202).value); put("device_id", wireId(92).value)
                put("expected_mode_revision", 8); put("expected_session_revision", 9); put("expected_definition_revision", JsonNull)
                put("command", buildJsonObject {
                    put("kind", "checkpoint"); put("observation", buildJsonObject {
                        put("ticket", ticket); put("local_engine_generation", 81); put("event_sequence", 403)
                        put("position_ms", 30_000); put("duration_ms", 100_000)
                    })
                })
            })
        }
        return AuthorizeChannelSourceReplacement(1, WireUuid(id.id), id.issuedAt, permit.executionId, 2, paused,
            RetiredExecutorQuiescence(WireUuid(id.id), wireId(203), 1, 1), checkpoint, empty(personal))
    }
    private fun pending(personal: Boolean, target: StartTarget) = CommandReceipt(1, wireId(20), 1, request().issuedAt, request().expiresAt,
        source(personal).expected(), Action.PlaySelected(target, Placement.Now), Execution.Pending, null, null, null)

    @Test fun renewedLostNoLoadReplyNeedsExplicitOutcomeProjectionAndPreservesOldStrictReaderAndSourceIdentity() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val old = client(server, temporary.newFolder())
            val renewed = ConnectedCompanionClient(CompanionHttpBinding(old.authority.copy(credentialPublication = "renewed", serverAuthSessionId = wireId(93).value),
                server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val original = pending(true, StartTarget.PersonalChannel(wireId(101)))
            val source = ExecutionPermit(wireId(201), original.operationId, java.time.Instant.parse(original.acceptedAt).plusSeconds(15).toString(),
                original.expected, original.action, null)
            val body = "\n " + connectedJson.encodeToString(packet(true, source))
            val saved = CompanionChannelSourceTargetCapture.fromCaptured(old.authority.serverOrigin, wireId(90), original.expected,
                connectedJson.encodeToString(source), body)!!
            val noLoad = original.copy(sequence = 4, execution = Execution.Observed, executionId = source.executionId, reason = "channel_source_suspended_target_no_load")
            val legacy = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Receiver, true, true, noLoad, false)
            fun projected(outcome: ChannelStartOutcome): JsonObject = JsonObject(connectedJson.encodeToJsonElement(legacy).jsonObject +
                ("channel_start_outcome" to connectedJson.encodeToJsonElement(outcome)))
            fun raw(data: JsonObject) = MockResponse().setBody("""{"status":"success","data":$data}""")
            for (outcome in listOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention)) {
                server.enqueue(raw(projected(outcome)))
                val read = (renewed.retiredChannelSourceReplacementFacts(saved) as CompanionHttpResult.Success).value
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("GET", sent.method)
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/recovery?original_auth_session_id=${wireId(90).value}&channel_start_outcome_version=1", sent.path)
                assertEquals(legacy, read.facts); assertEquals(outcome, read.outcome)
                assertEquals(source.executionId, read.facts.lastReceipt.executionId); assertNull(read.facts.lastReceipt.observed)
                assertEquals(original.expiresAt, read.facts.lastReceipt.expiresAt); assertNotEquals(source.expiresAt, read.facts.lastReceipt.expiresAt)
                assertEquals(body, saved.authorizationJson)
                assertTrue(renewed.retireChannelSourceTargetMetadata(saved, read.facts, "{}") is CompanionHttpResult.Failure)
            }
            val valid = projected(ChannelStartOutcome.Waiting)
            val badReceipt = connectedJson.encodeToJsonElement(noLoad.copy(executionId = wireId(204)))
            for (wrong in listOf(connectedJson.encodeToJsonElement(legacy).jsonObject,
                JsonObject(valid + ("channel_start_outcome" to JsonNull)),
                JsonObject(valid + ("channel_start_outcome" to JsonPrimitive("prepared"))),
                JsonObject(valid + ("last_receipt" to badReceipt)),
                JsonObject(valid + ("original_auth_session_id" to JsonPrimitive(wireId(89).value))),
                JsonObject(valid + ("endpoint" to JsonPrimitive("controller"))),
                JsonObject(valid + ("effect_unknown" to JsonPrimitive(true))),
                JsonObject(valid + ("prepared" to JsonObject(emptyMap()))))) {
                server.enqueue(raw(wrong)); assertTrue(renewed.retiredChannelSourceReplacementFacts(saved) is CompanionHttpResult.Failure)
                server.takeRequest(1, TimeUnit.SECONDS)
            }
            server.enqueue(MockResponse().setResponseCode(400)) // Older strict query rejects the opt-in; no fallback or retry.
            val before = server.requestCount
            assertTrue(renewed.retiredChannelSourceReplacementFacts(saved) is CompanionHttpResult.Failure)
            server.takeRequest(1, TimeUnit.SECONDS); assertEquals(before + 1, server.requestCount)
            server.enqueue(raw(valid))
            assertTrue(renewed.retiredChannelSourceTargetFacts(saved) is CompanionHttpResult.Failure)
            assertFalse(server.takeRequest(1, TimeUnit.SECONDS)!!.path!!.contains("channel_start_outcome_version"))
            val count = server.requestCount
            assertTrue(old.retiredChannelSourceReplacementFacts(saved) is CompanionHttpResult.Failure); assertEquals(count, server.requestCount)
            assertTrue((renewed.recover() as CompanionHttpResult.Success).value.isEmpty())
        } finally { server.shutdown() }
    }

    @Test fun lostSecondReplyReadsOnlyCorrelatedTargetFactsAndRetiresItsSeparateAllocationWithoutRecreatingPermit() = runBlocking {
        for (personal in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val active = client(server, temporary.newFolder()); negotiate(server, active)
                val original = pending(personal, StartTarget.FiniteChannel(wireId(101)))
                val delivery = CommandDelivery(1, original, "a".repeat(64))
                val sourceExpiry = java.time.Instant.parse(original.acceptedAt).plusSeconds(15).toString()
                val source = ExecutionPermit(wireId(201), original.operationId, sourceExpiry, original.expected, original.action, null)
                val authorization = "\n " + connectedJson.encodeToString(packet(personal, source))
                val sourceBytes = " " + connectedJson.encodeToString(source)
                val saved = CompanionChannelSourceTargetCapture.fromCaptured(active.authority.serverOrigin, wireId(90),
                    original.expected, sourceBytes, authorization)!!
                assertEquals(sourceBytes, saved.sourcePermitJson); assertEquals(authorization, saved.authorizationJson)
                assertNotEquals(original.expiresAt, source.expiresAt)
                server.enqueue(MockResponse().setResponseCode(503))
                assertTrue(active.authorizeChannelSourceReplacement(delivery, source, authorization) is CompanionHttpResult.Failure)
                assertEquals(authorization, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                val target = original.copy(sequence = 4, execution = Execution.Unknown, executionId = wireId(204), reason = "channel_source_suspended_before_load")
                val proof = ReplacementTargetBeforeEffect(wireId(204), saved.allocatedTarget.fence)
                server.enqueue(reply(target))
                assertTrue(active.receiverReceipt(active.authority.serverOrigin, wireId(90), original.expected, source) is CompanionHttpResult.Failure)
                server.takeRequest(1, TimeUnit.SECONDS)
                val known = ChannelStartReply.Facts(target, ChannelStartOutcome.Prepared, proof)
                server.enqueue(reply<ChannelStartReply>(known))
                assertEquals(known, (active.receiverChannelSourceTargetFacts(saved) as CompanionHttpResult.Success).value)
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/selected", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
                for (wrong in listOf(known.copy(targetFailedBeforeEffect = proof.copy(expected = proof.expected.copy(localGeneration = 18))),
                    known.copy(receipt = target.copy(executionId = source.executionId), targetFailedBeforeEffect = null),
                    known.copy(receipt = target.copy(action = Action.PlaySelected(StartTarget.PersonalChannel(wireId(301)), Placement.Now))))) {
                    server.enqueue(reply<ChannelStartReply>(wrong)); assertTrue(active.receiverChannelSourceTargetFacts(saved) is CompanionHttpResult.Failure)
                    server.takeRequest(1, TimeUnit.SECONDS)
                }
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Prepare(target, source.copy(executionId = wireId(204), expected = saved.allocatedTarget, prepared = channel(false)))))
                assertTrue(active.receiverChannelSourceTargetFacts(saved) is CompanionHttpResult.Failure); server.takeRequest(1, TimeUnit.SECONDS)
                val renewed = ConnectedCompanionClient(CompanionHttpBinding(active.authority.copy(credentialPublication = "renewed", serverAuthSessionId = wireId(93).value),
                    server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
                val count = server.requestCount
                assertTrue(renewed.receiverChannelSourceTargetFacts(saved) is CompanionHttpResult.Failure); assertEquals(count, server.requestCount)
                val coldFacts = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Receiver, true, true, target, true, proof)
                server.enqueue(reply(coldFacts))
                assertEquals(coldFacts, (renewed.retiredChannelSourceTargetFacts(saved) as CompanionHttpResult.Success).value)
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/recovery?original_auth_session_id=${wireId(90).value}", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
                val identity = issue(); val witness = issue()
                val retirement = RetireReceiverCommand(1, WireUuid(identity.id), identity.issuedAt, wireId(90), wireId(204), saved.allocatedTarget.fence,
                    RetiredExecutorQuiescence(WireUuid(witness.id), wireId(205), 0, 0))
                val before = server.requestCount
                val sourceClosure = connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(authorization).closedExecutor
                for (wrong in listOf(retirement.copy(executionId = source.executionId), retirement.copy(expected = source.expected.fence),
                    retirement.copy(quiescence = sourceClosure), retirement.copy(quiescence = retirement.quiescence.copy(executorInstanceId = sourceClosure.executorInstanceId))))
                    assertTrue(renewed.retireChannelSourceTargetMetadata(saved, known, connectedJson.encodeToString(wrong)) is CompanionHttpResult.Failure)
                assertEquals(before, server.requestCount)
                val retirementBytes = "\n " + connectedJson.encodeToString(retirement)
                val retiredReceipt = target.copy(sequence = 5, execution = Execution.Superseded, reason = "retired_authority_effect_unknown")
                val facts = RetiredReceiverFacts(1, original.operationId, retirement.requestId, retirement.quiescence.witnessId, true, true, true, retiredReceipt, proof)
                server.enqueue(reply(facts)); assertEquals(facts, (renewed.retireChannelSourceTargetMetadata(saved, known, retirementBytes) as CompanionHttpResult.Success).value)
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/retire-receiver", sent.path); assertEquals(retirementBytes, sent.body.readUtf8())
                server.enqueue(reply(RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Receiver, true, true, retiredReceipt, true, proof)))
                assertTrue(renewed.retiredChannelSourceTargetFacts(saved, known) is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
                server.enqueue(reply(facts)); assertTrue(renewed.retireChannelSourceTargetMetadata(saved, coldFacts, retirementBytes) is CompanionHttpResult.Success)
                assertEquals(retirementBytes, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                assertTrue((active.recover() as CompanionHttpResult.Success).value.isEmpty())
            } finally { server.shutdown() }
        }
    }

    @Test fun channelCheckpointAndDrainAreRequiredBeforeEitherTargetAndOnlyFirstPrepareCanLoad() = runBlocking {
        for (personal in listOf(false, true)) for (targetKind in ContextKind.entries) {
            val server = MockWebServer(); server.start()
            try {
                var current = true
                val client = client(server, temporary.newFolder()) { current }; negotiate(server, client)
                val target = when (targetKind) {
                    ContextKind.Ordinary -> StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(301)), StartIntent.Resume)
                    ContextKind.FiniteChannel -> StartTarget.FiniteChannel(wireId(101))
                    ContextKind.PersonalChannel -> StartTarget.PersonalChannel(wireId(101))
                }
                val original = pending(personal, target); val delivery = CommandDelivery(1, original, "a".repeat(64))
                val sourcePermit = ExecutionPermit(wireId(201), original.operationId, original.expiresAt, source(personal).expected(), original.action, null)
                server.enqueue(reply(sourcePermit))
                val quiesce = (client.authorizeChannelSourceNow(delivery, source(personal)) as CompanionHttpResult.Success).value
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/authorize", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
                assertEquals(ChannelSourceAuthorizationPurpose.Quiesce, quiesce.purpose); assertNull(quiesce.permit.prepared)
                assertNotNull(quiesce.takeForExecutor()); assertNull(quiesce.takeForExecutor())
                val captured = packet(personal, sourcePermit)
                assertTrue(captured.validFor(sourcePermit)) // SDK81/403 and native4/9 are independent streams.
                val checkpointCommand = captured.checkpoint.jsonObject.getValue("request").jsonObject.getValue("command").jsonObject
                val wrongCheckpoint = JsonObject(captured.checkpoint.jsonObject + ("request" to JsonObject(
                    captured.checkpoint.jsonObject.getValue("request").jsonObject + ("command" to JsonObject(checkpointCommand + ("kind" to JsonPrimitive("pause")))))))
                val before = server.requestCount
                for (bad in listOf(captured.copy(checkpoint = wrongCheckpoint), captured.copy(closedExecutor = captured.closedExecutor.copy(drainedThrough = 0)),
                    captured.copy(runtime = source(personal)), captured.copy(sourceSnapshot = captured.sourceSnapshot.copy(state = RuntimeState.Ended)))) {
                    assertEquals(CompanionDelivery.NotDispatched, (client.authorizeChannelSourceReplacement(delivery, sourcePermit,
                        connectedJson.encodeToString(bad)) as CompanionHttpResult.Failure).delivery)
                }
                assertEquals(before, server.requestCount)
                val bytes = "\n " + connectedJson.encodeToString(captured)
                server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":{"code":"queue_changed","delivery":"rejected"}}"""))
                val stale = client.authorizeChannelSourceReplacement(delivery, sourcePermit, bytes) as CompanionHttpResult.Failure
                assertEquals(CompanionDelivery.Rejected, stale.delivery); assertEquals("queue_changed", stale.code)
                assertEquals(bytes, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8()); assertEquals(before + 1, server.requestCount)
                if (!personal && targetKind == ContextKind.Ordinary) {
                    for ((status, error) in listOf(409 to """{"error":{"code":"queue_changed","delivery":"uncertain"}}""",
                        409 to """{"error":{"code":"context_changed","delivery":"rejected"}}""",
                        409 to """{"error":{"code":"queue_changed","delivery":"rejected","extra":true}}""",
                        503 to """{"error":{"code":"queue_changed","delivery":"rejected"}}""")) {
                        server.enqueue(MockResponse().setResponseCode(status).setBody(error))
                        val refused = client.authorizeChannelSourceReplacement(delivery, sourcePermit, bytes) as CompanionHttpResult.Failure
                        assertEquals(if (error.contains("context_changed")) "context_changed" else null, refused.code)
                        if (status == 503) assertEquals(CompanionDelivery.Uncertain, refused.delivery)
                        assertEquals(bytes, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                    }
                }
                val refresh = issue(); val retry = captured.copy(requestId = WireUuid(refresh.id), issuedAt = refresh.issuedAt, expectedQueueRevision = 3)
                assertEquals(captured.checkpoint, retry.checkpoint); assertEquals(captured.closedExecutor, retry.closedExecutor)
                val prepared: PreparedPlayback = if (target is StartTarget.OrdinaryMedia) PreparedPlayback.Ordinary(
                    OrdinaryViewingBinding(1, wireId(302), target.mediaId, CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 42), wireId(92), wireId(303), 5, 7, ProgressPolicy.Ordinary), 13, 1000)
                    else channel(targetKind == ContextKind.PersonalChannel)
                val load = sourcePermit.copy(executionId = wireId(204), expected = empty(personal).expected(), prepared = prepared)
                val authorized = original.copy(sequence = 3, execution = Execution.Authorized, executionId = load.executionId, reason = "channel_source_suspended_before_load")
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Prepare(authorized, load)))
                val retryBytes = connectedJson.encodeToString(retry)
                val fresh = ((client.authorizeChannelSourceReplacement(delivery, sourcePermit, retryBytes) as CompanionHttpResult.Success).value as ChannelSourceReplacementResult.Prepared).authorization
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/authorize-channel-source-replacement", sent.path)
                assertEquals(retryBytes, sent.body.readUtf8()); assertEquals(retryBytes, fresh.authorizationJson)
                assertEquals(original.expected, fresh.originalExpected); assertEquals(ChannelSourceAuthorizationPurpose.Load, fresh.purpose)
                assertNotNull(fresh.takeForExecutor()); assertNull(fresh.takeForExecutor())
                val started = ObservedCommand(load.executionId, effect = ObservedEffect.Started(prepared.boundaryContext(), null),
                    snapshot = empty(personal).copy(sequence = 9, context = prepared.boundaryContext(), state = RuntimeState.Playing))
                val observed = authorized.copy(sequence = 4, execution = Execution.Observed, observed = started.effect)
                server.enqueue(reply(observed)); assertTrue(client.observeReceiver(delivery, load, started) is CompanionHttpResult.Success)
                assertEquals(connectedJson.encodeToString(started), server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                val outcome = if (targetKind == ContextKind.Ordinary) null else ChannelStartOutcome.Prepared
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(observed, outcome)))
                assertTrue((client.authorizeChannelSourceReplacement(delivery, sourcePermit, retryBytes) as CompanionHttpResult.Success).value is ChannelSourceReplacementResult.Facts)
                server.takeRequest(1, TimeUnit.SECONDS)
                current = false; assertNull(quiesce.takeForExecutor())
            } finally { server.shutdown() }
        }
    }

    @Test fun noLoadKeepsSourceIdentityWhileColdSelectedFactsRetainIndependentUnusedTarget() = runBlocking {
        for (personal in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val root = temporary.newFolder(); val client = client(server, root); negotiate(server, client)
                val original = pending(personal, StartTarget.FiniteChannel(wireId(101)))
                val delivery = CommandDelivery(1, original, "a".repeat(64))
                val sourcePermit = ExecutionPermit(wireId(201), original.operationId, original.expiresAt, original.expected, original.action, null)
                val noLoad = original.copy(sequence = 3, execution = Execution.Observed, executionId = sourcePermit.executionId)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(noLoad, ChannelStartOutcome.Waiting)))
                val facts = ((client.authorizeChannelSourceReplacement(delivery, sourcePermit, connectedJson.encodeToString(packet(personal, sourcePermit))) as CompanionHttpResult.Success).value as ChannelSourceReplacementResult.Facts).reply
                assertEquals(sourcePermit.executionId, facts.receipt.executionId); assertNull(facts.receipt.observed)
                server.takeRequest(1, TimeUnit.SECONDS)
                val target = StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(301)), StartIntent.Resume)
                val ordinary = original.copy(action = Action.PlaySelected(target, Placement.Now))
                val request = request().copy(expected = ordinary.expected, action = ordinary.action)
                val captured = (client.prepare(request) as CompanionHttpResult.Success).value
                val journal = CompanionCommandJournal(root)
                val source = ordinary.copy(sequence = 2, execution = Execution.Authorized, executionId = wireId(201))
                journal.transition(client.authority, request.operationId, CompanionJournalPhase.Uncertain, source)
                val load = source.copy(sequence = 3, executionId = wireId(204), reason = "channel_source_suspended_before_load")
                val unknown = load.copy(sequence = 4, execution = Execution.Unknown, reason = "channel_source_suspended_target_load_failed_before_effect")
                val targetFact = ReplacementTargetBeforeEffect(wireId(204), empty(personal).fence)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(unknown, null, targetFact)))
                assertEquals(unknown, (client.readback(captured) as CompanionHttpResult.Success).value)
                assertEquals("/api/v1/companion/connected/commands/${ordinary.operationId.value}/selected", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
                val cold = client(server, root)
                val count = server.requestCount
                val restored = (cold.recoverCommandFacts(request.operationId) as CompanionHttpResult.Success).value!!
                assertEquals(targetFact, restored.channelFacts!!.targetFailedBeforeEffect); assertEquals(count, server.requestCount)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(unknown, null, targetFact)))
                assertEquals(targetFact, (cold.receiverSelectedFacts(cold.authority.serverOrigin, wireId(90), ordinary.operationId, ordinary.expected, ordinary.action) as CompanionHttpResult.Success).value.targetFailedBeforeEffect)
                assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
                val wrong = load.copy(sequence = 5, executionId = wireId(205))
                assertTrue(runCatching { journal.transition(client.authority, request.operationId, CompanionJournalPhase.Uncertain, wrong) }.exceptionOrNull() is CompanionJournalConflict)
            } finally { server.shutdown() }
        }
    }
}
