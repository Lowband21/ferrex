package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ChannelStartClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt
    private val until = request().expiresAt
    private fun empty(generation: Long = 4, sequence: Long = 5) = snapshot().copy(fence = snapshot().fence.copy(localGeneration = generation),
        sequence = sequence, context = null, state = RuntimeState.Idle, position = null,
        capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected)))
    private fun receipt(target: StartTarget) = CommandReceipt(1, wireId(20), 1, at, until, empty().expected(),
        Action.PlaySelected(target, Placement.Now), Execution.Pending, null, null, null)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun client(server: MockWebServer, root: java.io.File) = ConnectedCompanionClient(CompanionHttpBinding(
        CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value),
        server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
    private suspend fun negotiated(server: MockWebServer, client: ConnectedCompanionClient) {
        server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, false, false, 64, 64, 30, 15)))
        assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
    }
    private fun prepared(personal: Boolean): PreparedPlayback {
        val ticket = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
        return if (!personal) PreparedPlayback.FiniteChannel(8, 9, ticket, 13, 1000) else PreparedPlayback.PersonalChannel(8, 9,
            PersonalChannelPlaybackTicket(ticket.directiveId, ticket.channelId, ticket.sessionId, ticket.occurrenceId, ticket.serverGeneration, null,
                ticket.mediaId, ticket.resumePositionMs, ChannelViewingBinding(1, wireId(110), wireId(111), wireId(112), ordinary().binding.canonicalMediaKey,
                    ProgressPolicy.Independent, wireId(113), 2)), 13, 1000)
    }

    @Test fun finiteAndPersonalFirstPreparedUseActualAllocationAndStartedWhileFactualReplayCannotLoad() = runBlocking {
        for (personal in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val client = client(server, temporary.newFolder()); negotiated(server, client)
                val target = if (personal) StartTarget.PersonalChannel(wireId(101)) else StartTarget.FiniteChannel(wireId(101))
                val original = receipt(target); val delivery = CommandDelivery(1, original, "a".repeat(64))
                val actual = empty(5, 6); val p = prepared(personal)
                val permit = ExecutionPermit(wireId(50), original.operationId, until, actual.expected(), original.action, p)
                val authorized = original.copy(sequence = 2, execution = Execution.Authorized, executionId = permit.executionId)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Prepare(authorized, permit)))
                val result = ((client.authorizeChannelStart(delivery, actual) as CompanionHttpResult.Success).value as ChannelStartResult.Prepared).authorization
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/authorize-channel-start", sent.path)
                assertEquals(connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, actual)), sent.body.readUtf8())
                assertEquals(ReceiverAuthorizationPurpose.IdleChannelLoad, result.purpose)
                assertEquals(original.expected, result.originalExpected); assertNotEquals(result.originalExpected, result.permit.expected)
                assertEquals(p, result.permit.prepared)
                assertNotNull(result.takeForExecutor()); assertNull(result.takeForExecutor())
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(authorized.copy(reason = "changed factual reason"), ChannelStartOutcome.Prepared)))
                assertTrue((client.authorizeChannelStart(delivery, actual) as CompanionHttpResult.Success).value is ChannelStartResult.Facts)
                server.takeRequest(1, TimeUnit.SECONDS)
                val context = p.boundaryContext()
                val started = ObservedCommand(permit.executionId, null, ObservedEffect.Started(context, null), actual.copy(sequence = 7, context = context, state = RuntimeState.Paused))
                server.enqueue(reply(authorized.copy(sequence = 3, execution = Execution.Observed, observed = started.effect)))
                assertTrue(client.observeReceiver(delivery, permit, started) is CompanionHttpResult.Success)
                assertEquals(connectedJson.encodeToString(started), server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                val count = server.requestCount
                assertEquals(CompanionHttpFailure.InvalidRequest, (client.authorizeChannelStart(delivery, actual.copy(state = RuntimeState.Playing, context = ordinary(), position = snapshot().position)) as CompanionHttpResult.Failure).reason)
                assertEquals(count, server.requestCount)
            } finally { server.shutdown() }
        }
    }

    @Test fun typedNoLoadFactsSettleSenderWithoutNativeObservationAndCannotBeInferredFromReasonOrWrongExpectation() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, root); negotiated(server, client)
            val original = receipt(StartTarget.PersonalChannel(wireId(101)))
            val source = SubmitCommand(1, original.operationId, at, until, wireId(21), 1, original.expected, original.action)
            val captured = (client.prepare(source) as CompanionHttpResult.Success).value
            val noLoad = original.copy(sequence = 2, execution = Execution.Observed, reason = "arbitrary aggregate reason")
            for (outcome in listOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention)) {
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(noLoad, outcome)))
                val facts = (client.receiverChannelStartFacts(client.authority.serverOrigin, wireId(90), original.operationId, original.expected, original.action) as CompanionHttpResult.Success).value
                assertEquals(outcome, facts.outcome); assertNull(facts.receipt.executionId); assertNull(facts.receipt.observed)
                assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            }
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(noLoad, ChannelStartOutcome.NeedsAttention)))
            assertEquals(noLoad, (client.readback(captured) as CompanionHttpResult.Success).value)
            assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/channel-start", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            assertTrue((client.recover() as CompanionHttpResult.Success).value.isEmpty())
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(noLoad, null)))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.receiverChannelStartFacts(client.authority.serverOrigin, wireId(90), original.operationId, original.expected, original.action) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(noLoad, ChannelStartOutcome.Waiting)))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.receiverChannelStartFacts(client.authority.serverOrigin, wireId(90), original.operationId, empty(5, 6).expected(), original.action) as CompanionHttpResult.Failure).reason)
        } finally { server.shutdown() }
    }
}
