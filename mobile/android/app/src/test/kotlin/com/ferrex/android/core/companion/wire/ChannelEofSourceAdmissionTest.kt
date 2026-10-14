package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ChannelEofSourceAdmissionTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> response(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun original(personal: Boolean): SubmitQueueBoundary {
        val ticket = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
        val context = if (!personal) PlaybackContext.FiniteChannel(8, 9, ticket) else PlaybackContext.PersonalChannel(8, 9,
            PersonalChannelPlaybackTicket(ticket.directiveId, ticket.channelId, ticket.sessionId, ticket.occurrenceId, ticket.serverGeneration,
                null, ticket.mediaId, ticket.resumePositionMs, ChannelViewingBinding(1, wireId(110), wireId(111), wireId(112),
                    ordinary().binding.canonicalMediaKey, ProgressPolicy.Independent, wireId(113), 2)))
        val actualTicket = if (context is PlaybackContext.FiniteChannel) connectedJson.encodeToJsonElement(context.ticket)
            else connectedJson.encodeToJsonElement((context as PlaybackContext.PersonalChannel).ticket)
        val source = snapshot().copy(context = context, state = RuntimeState.Ended,
            capabilities = ReceiverCapabilities(listOf(context.contextKind()), emptyList()))
        val id = CompanionRequestIdentity.issue(CompanionServiceClock.capture(request().issuedAt, 1000), 1000)
        val eof = buildJsonObject {
            put("kind", if (personal) "personal_channel" else "finite_channel")
            put("request", buildJsonObject {
                put("command_id", wireId(202).value); put("device_id", wireId(92).value)
                put("expected_mode_revision", 8); put("expected_session_revision", 9); put("expected_definition_revision", JsonNull)
                put("command", buildJsonObject {
                    put("kind", if (personal) "complete_item" else "advance"); put("reason", "eof"); put("ticket", actualTicket)
                    put("observation", buildJsonObject {
                        put("ticket", actualTicket); put("local_engine_generation", 81); put("event_sequence", 403)
                        put("position_ms", 30_000); put("duration_ms", 100_000)
                    })
                })
            })
        }
        return SubmitQueueBoundary(1, WireUuid(id.id), id.issuedAt, request().expiresAt, 2, source.expected(), source, eof,
            RetiredExecutorQuiescence(WireUuid(id.id), wireId(203), 1, 1))
    }
    private fun change(original: SubmitQueueBoundary, update: (JsonObject) -> JsonObject): SubmitQueueBoundary {
        val node = original.eof.jsonObject; val request = node.getValue("request").jsonObject
        return original.copy(eof = JsonObject(node + ("request" to JsonObject(request +
            ("command" to update(request.getValue("command").jsonObject))))))
    }

    @Test fun channelSourceEofUsesExactSdkItemAndIndependentSampleWithoutClaimingOrdinaryOrQueueExecution() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            for (personal in listOf(false, true)) {
                val source = original(personal)
                assertTrue(source.hasFactualSourceEof())
                assertFalse(ContextKind.Ordinary in source.snapshot.capabilities.contexts)
                assertFalse(ActionKind.PlaySelected in source.snapshot.capabilities.actions)
                assertFalse(change(source) { JsonObject(it + ("reason" to JsonPrimitive("user_skip"))) }.hasFactualSourceEof())
                assertFalse(change(source) { command ->
                    val observation = command.getValue("observation").jsonObject
                    JsonObject(command + ("observation" to JsonObject(observation + ("position_ms" to JsonPrimitive(31_000)))))
                }.hasFactualSourceEof())
                assertFalse(change(source) { command ->
                    val ticket = command.getValue("ticket").jsonObject
                    JsonObject(command + ("ticket" to JsonObject(ticket + ("occurrence_id" to JsonPrimitive(wireId(999).value)))))
                }.hasFactualSourceEof())
                assertFalse(source.copy(closedExecutor = source.closedExecutor!!.copy(drainedThrough = 0)).hasFactualSourceEof())
                assertFalse(source.copy(snapshot = source.snapshot.copy(state = RuntimeState.Playing)).hasFactualSourceEof())
                assertFalse(source.validForDispatch()) // The source has no installed QueueMove/QueueRemove boundary signals.
                assertEquals(CompanionDelivery.NotDispatched, (client.prepareQueueBoundary(ReceiverKey(wireId(91).value, wireId(22).value), source) as CompanionHttpResult.Failure).delivery)
                assertEquals(0, server.requestCount)
            }
            assertTrue((client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.isEmpty())
        } finally { server.shutdown() }
    }

    @Test fun honestChannelOnlySourceDispatchesOriginalEofOnceWithQueueSignalsAndNoSelectedLoadAuthority() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            fun client() = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            for (personal in listOf(false, true)) {
                val active = client()
                // Service target support is independent of this receiver source's honest capabilities.
                server.enqueue(response(ConnectedServiceCapabilities(1, ContextKind.entries,
                    listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove), true, true, true, false, 64, 64, 30, 15)))
                assertTrue(active.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
                val captured = original(personal)
                val source = captured.copy(snapshot = captured.snapshot.copy(capabilities = ReceiverCapabilities(
                    listOf(captured.snapshot.context!!.contextKind()), listOf(ActionKind.QueueMove, ActionKind.QueueRemove))))
                assertTrue(source.hasFactualSourceEof()); assertTrue(source.validForDispatch())
                assertEquals(captured.eof, source.eof); assertEquals(captured.closedExecutor, source.closedExecutor)
                assertFalse(ContextKind.Ordinary in source.snapshot.capabilities.contexts)
                assertFalse(ActionKind.PlaySelected in source.snapshot.capabilities.actions)
                val receiver = ReceiverKey(wireId(91).value, wireId(22).value)
                val before = server.requestCount
                val missingSignal = source.copy(snapshot = source.snapshot.copy(capabilities = source.snapshot.capabilities.copy(actions = listOf(ActionKind.QueueRemove))))
                assertEquals(CompanionDelivery.NotDispatched, (active.prepareQueueBoundary(receiver, missingSignal) as CompanionHttpResult.Failure).delivery)
                assertEquals(before, server.requestCount)
                val prepared = (active.prepareQueueBoundary(receiver, source) as CompanionHttpResult.Success).value
                val selected = QueueBoundaryReceipt(1, source.operationId, 1, source.issuedAt, source.expiresAt, source.expected, source.expectedQueueRevision,
                    QueueBoundaryChoice.AdvanceNormally, QueueBoundaryState.NormalAdvanceSelected, false, null, null, null)
                server.enqueue(response<QueueBoundaryReply>(QueueBoundaryReply.AdvanceNormally(selected)))
                val normal = (active.submitQueueBoundary(prepared) as CompanionHttpResult.Success).value as QueueBoundaryDecisionResult.AdvanceNormally
                val request = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/receivers/${receiver.incarnation}/queue/eof", request.path)
                assertEquals(connectedJson.encodeToString(source), request.body.readUtf8())
                assertFalse(normal.receipt.eofAccepted); assertNull(normal.receipt.executionId)
                assertEquals(QueueBoundaryDecisionPurpose.NormalOwner, normal.decision.purpose)
                assertNull(normal.decision.takeForRuntime { true })
                assertNotNull(normal.decision.takeForNormalOwner { true }); assertNull(normal.decision.takeForNormalOwner { true })
                assertFalse(PrepareQueueBoundary(1, source.operationId, source.issuedAt, source.snapshot.copy(
                    fence = source.snapshot.fence.copy(localGeneration = 5), sequence = 6, context = null, state = RuntimeState.Idle, position = null)).validFor(source))
            }
        } finally { server.shutdown() }
    }
}
