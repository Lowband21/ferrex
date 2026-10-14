package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import com.ferrex.android.ui.companion.PhoneCompanionActions
import java.util.concurrent.atomic.AtomicLong
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectedOrdinaryStartClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun authority(server: MockWebServer, session: Int = 90) = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub-$session",
        wireId(session).value, wireId(91).value, wireId(92).value)
    private fun client(server: MockWebServer, root: java.io.File = temporary.newFolder(), session: Int = 90) = ConnectedCompanionClient(
        CompanionHttpBinding(authority(server, session), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
    private val target = StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(101)), StartIntent.Resume)
    private val action = Action.PlaySelected(target, Placement.Now)
    private fun pending(expected: ExpectedPlayback) = CommandReceipt(1, wireId(20), 1, request().issuedAt, request().expiresAt, expected, action, Execution.Pending, null, null, null)
    private fun prepared() = PreparedPlayback.Ordinary(OrdinaryViewingBinding(1, wireId(102), target.mediaId, CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 42),
        wireId(92), wireId(103), 5, 7, ProgressPolicy.Ordinary), 13, 60_000)
    private fun empty() = snapshot().copy(fence = ReceiverFence(wireId(22), 3, 17), sequence = 8, context = null, state = RuntimeState.Idle, position = null,
        capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
    private fun caps() = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)

    @Test fun busyChoiceDoesNotSilentlyRetargetAReplacementSourceWhileDialogIsOpen() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val generation = AtomicLong(4)
        try {
            val receiver = ReceiverPresence(wireId(22), wireId(60), wireId(61), "TV", ReceiverPlatform.AndroidTv, 1, "2026-10-14T02:05:00Z", PresenceState.Fresh)
            val selected = SelectionGrant(wireId(70), 1, receiver, emptyList(), receiver.expiresAt, SelectionState.Active)
            val connected = ConnectedGrant(wireId(71), 1, selected.grantId, receiver.incarnation, receiver.expiresAt, listOf(ActionKind.PlaySelected))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, request().issuedAt))
                    "/api/v1/companion/connected/capabilities" -> reply(caps().copy(queue = false))
                    "/api/v1/companion/targets" -> reply(listOf(receiver))
                    "/api/v1/companion/grants" -> reply(selected)
                    "/api/v1/companion/connected/grants" -> reply(connected)
                    "/api/v1/companion/connected/grants/${connected.grantId.value}/state" -> reply(snapshot().copy(
                        sequence = generation.get() + 1, fence = snapshot().fence.copy(localGeneration = generation.get()),
                        capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected))))
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val gateway = CompanionGateway(scope, { 1000 })
            gateway.bind(client(server)); assertTrue(gateway.refresh())
            assertTrue(gateway.chooseDestination(ReceiverKey(receiver.deviceSessionId.value, receiver.incarnation.value)))
            withTimeout(5000) { while (gateway.controller.state.value.observation == null) delay(10) }
            val actions = PhoneCompanionActions(gateway, { 1000 })
            assertTrue(actions.stagePlay(CompanionStartTarget.Movie(target.mediaId.id.value, CompanionStartIntent.Resume)))
            assertTrue(actions.placementAvailable(com.ferrex.android.core.companion.Placement.Now))
            val firstChoice = actions.playChoice.value!!
            val displayedBoard = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertTrue(actions.stagePlay(CompanionStartTarget.Movie(wireId(404).value, CompanionStartIntent.Resume)))
            val replacementChoice = actions.playChoice.value!!
            val beforeLateChoice = server.requestCount
            assertNull(actions.choosePlacement(firstChoice, com.ferrex.android.core.companion.Placement.Now))
            assertSame(replacementChoice, actions.playChoice.value)
            assertEquals(beforeLateChoice, server.requestCount)
            val sameChoice = gateway.controller.readFence()
            generation.set(17); assertTrue(gateway.refresh())
            assertEquals(sameChoice, gateway.controller.readFence()) // Device choice unchanged, actual source replaced.
            val count = server.requestCount
            assertFalse(actions.stageDisplayedPlay(CompanionStartTarget.FiniteChannel(wireId(505).value), displayedBoard, "Channel board title"))
            assertFalse(actions.placementAvailable(com.ferrex.android.core.companion.Placement.Now))
            assertNull(actions.choosePlacement(com.ferrex.android.core.companion.Placement.Now))
            assertNull(actions.playChoice.value)
            assertEquals(count, server.requestCount)
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun idleAuthorizesOnlyActualAllocatedRuntimeAndPostsExactStartedWithoutTurningFactsIntoLoad() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server); server.enqueue(reply(caps())); client.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
            val old = empty().copy(fence = empty().fence.copy(localGeneration = 4), sequence = 5)
            val delivery = CommandDelivery(1, pending(old.expected()), "a".repeat(64))
            assertEquals(CompanionDelivery.NotDispatched, (client.authorizeOrdinaryPlayNow(delivery, old) as CompanionHttpResult.Failure).delivery)
            assertEquals(1, server.requestCount)
            val permit = ExecutionPermit(wireId(200), wireId(20), request().expiresAt, empty().expected(), action, prepared())
            server.enqueue(reply(permit))
            val fresh = (client.authorizeOrdinaryPlayNow(delivery, empty()) as CompanionHttpResult.Success).value
            val authorization = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals(AuthorizeCommand(delivery.payloadDigest, empty()), connectedJson.decodeFromString<AuthorizeCommand>(authorization.body.readUtf8()))
            assertEquals(ReceiverAuthorizationPurpose.IdleOrdinaryLoad, fresh.purpose)
            assertEquals(13, (fresh.permit.prepared as PreparedPlayback.Ordinary).initialViewingRevision)
            assertEquals(7, (fresh.permit.prepared as PreparedPlayback.Ordinary).binding.revision)
            assertSame(fresh, fresh.takeForExecutor()); assertNull(fresh.takeForExecutor())
            val context = PlaybackContext.Ordinary(prepared().binding)
            val started = ObservedCommand(permit.executionId, effect = ObservedEffect.Started(context, null),
                snapshot = empty().copy(sequence = 9, context = context, state = RuntimeState.Playing))
            val observed = delivery.receipt.copy(sequence = 3, executionId = permit.executionId, execution = Execution.Observed, observed = started.effect)
            server.enqueue(reply(observed))
            assertEquals(observed, (client.observeReceiver(delivery, permit, started) as CompanionHttpResult.Success).value)
            val report = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals(started, connectedJson.decodeFromString<ObservedCommand>(report.body.readUtf8()))
            server.enqueue(reply(observed))
            assertEquals(observed, (client.receiverReceipt(client.authority.serverOrigin, wireId(90), delivery.receipt.expected, permit) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            assertEquals(4, server.requestCount) // No Begin, allocation, native setter, selection or replay call.
        } finally { server.shutdown() }
    }

    @Test fun busySourcePermitCannotLoadAndReplacementReplayKeepsTypedNoLoadFactsSeparateFromWholeUnknown() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server); server.enqueue(reply(caps())); client.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
            val source = snapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val delivery = CommandDelivery(1, pending(source.expected()), "a".repeat(64))
            val quiesce = ExecutionPermit(wireId(201), wireId(20), request().expiresAt, source.expected(), action, null)
            server.enqueue(reply(quiesce))
            val sourceFresh = (client.authorizeOrdinaryPlayNow(delivery, source) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(ReceiverAuthorizationPurpose.OrdinarySourceQuiesce, sourceFresh.purpose)
            assertNull(sourceFresh.permit.prepared)
            val paused = source.copy(sequence = 6, state = RuntimeState.Paused)
            val stopped = buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject {
                put("command_id", wireId(202).value); put("binding", connectedJson.encodeToJsonElement((paused.context as PlaybackContext.Ordinary).binding))
                put("local_engine_generation", 81); put("event_sequence", 403); put("position_ms", 30_000); put("duration_ms", 100_000)
                put("terminal", "stop"); put("expected_viewing_revision", 12)
            }) }
            val issue = CompanionRequestIdentity.issue(CompanionServiceClock.capture(request().issuedAt, 1000), 1000)
            val closure = RetiredExecutorQuiescence(WireUuid(issue.id), wireId(203), 1, 1)
            val packet = AuthorizeOrdinaryReplacement(1, WireUuid(issue.id), issue.issuedAt, quiesce.executionId, paused, closure, stopped, empty())
            val body = connectedJson.encodeToString(packet)
            assertTrue(packet.validFor(quiesce)) // Watch81/403 and native4/9 are legitimate independent counters.
            val wrongBinding = JsonObject(stopped.jsonObject + ("request" to JsonObject(stopped.jsonObject.getValue("request").jsonObject +
                ("binding" to connectedJson.encodeToJsonElement((paused.context as PlaybackContext.Ordinary).binding.copy(viewingId = wireId(999)))))))
            assertEquals(CompanionDelivery.NotDispatched, (client.authorizeOrdinaryReplacement(delivery, quiesce,
                connectedJson.encodeToString(packet.copy(stopped = wrongBinding))) as CompanionHttpResult.Failure).delivery)
            val wrongSample = JsonObject(stopped.jsonObject + ("request" to JsonObject(stopped.jsonObject.getValue("request").jsonObject + ("position_ms" to JsonPrimitive(31_000)))))
            assertEquals(CompanionDelivery.NotDispatched, (client.authorizeOrdinaryReplacement(delivery, quiesce,
                connectedJson.encodeToString(packet.copy(stopped = wrongSample))) as CompanionHttpResult.Failure).delivery)
            assertEquals(CompanionDelivery.NotDispatched, (client.authorizeOrdinaryReplacement(delivery, quiesce,
                connectedJson.encodeToString(packet.copy(closedExecutor = closure.copy(drainedThrough = 0)))) as CompanionHttpResult.Failure).delivery)
            val load = quiesce.copy(executionId = wireId(204), expected = empty().expected(), prepared = prepared())
            val authorized = delivery.receipt.copy(sequence = 3, execution = Execution.Authorized, executionId = load.executionId, reason = "replacement_source_closed_before_load")
            server.enqueue(reply<OrdinaryReplacementReply>(OrdinaryReplacementReply.Prepare(authorized, load)))
            val fresh = (client.authorizeOrdinaryReplacement(delivery, quiesce, body) as CompanionHttpResult.Success).value as OrdinaryReplacementResult.Prepared
            assertEquals(body, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            assertEquals(ReceiverAuthorizationPurpose.OrdinaryReplacementLoad, fresh.authorization.purpose)
            assertEquals(body, fresh.authorization.authorizationJson)
            val unknown = authorized.copy(sequence = 4, execution = Execution.Unknown, reason = "replacement_source_closed_load_failed_before_effect")
            server.enqueue(reply(unknown))
            assertEquals(unknown, (client.reportReceiverFailure(delivery, load, FailureKind.BeforeEffect) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            val targetFact = ReplacementTargetBeforeEffect(load.executionId, load.expected.fence)
            server.enqueue(reply<OrdinaryReplacementReply>(OrdinaryReplacementReply.Facts(unknown, targetFact)))
            val facts = (client.authorizeOrdinaryReplacement(delivery, quiesce, body) as CompanionHttpResult.Success).value as OrdinaryReplacementResult.Facts
            server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(targetFact, facts.targetFailedBeforeEffect)
            assertEquals(Execution.Unknown, facts.receipt.execution)
            assertEquals(5, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun senderJournalAllowsOneSourceToLoadIdentityAndRetainsTargetNoLoadAcrossNewerAggregateRetirement() = runBlocking {
        val root = temporary.newFolder()
        val authority = CompanionAuthority("https://server.test", "account", "login", serverAuthSessionId = wireId(90).value,
            controllerDeviceSessionId = wireId(91).value, controllerClientDeviceId = wireId(92).value)
        val request = request().copy(action = action)
        val journal = CompanionCommandJournal(root)
        journal.prepare(authority, connectedJson.encodeToString(request), request)
        val source = pending(request.expected).copy(sequence = 2, execution = Execution.Authorized, executionId = wireId(201))
        journal.transition(authority, request.operationId, CompanionJournalPhase.Uncertain, source)
        val load = source.copy(sequence = 3, executionId = wireId(204), reason = "replacement_source_closed_before_load")
        assertEquals(load, journal.transition(authority, request.operationId, CompanionJournalPhase.Uncertain, load).receipt)
        val noLoad = load.copy(sequence = 4, execution = Execution.Unknown, reason = "replacement_source_closed_load_failed_before_effect")
        val targetFact = ReplacementTargetBeforeEffect(wireId(204), empty().fence)
        journal.retire(authority, request.operationId, RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, true, true, noLoad, true, targetFact))
        val later = noLoad.copy(sequence = 5, execution = Execution.Superseded, reason = "retired_authority_effect_unknown")
        val admitted = journal.retire(authority, request.operationId, RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, true, true, later, true))
        assertEquals(targetFact, admitted.targetFailedBeforeEffect)
        assertTrue(admitted.effectUnknown)
        assertEquals(CompanionJournalPhase.Retired, journal.recover(authority).single().phase)
        assertEquals(targetFact, CompanionCommandJournal(root).recover(authority).single().retiredFacts!!.targetFailedBeforeEffect)
    }
}
