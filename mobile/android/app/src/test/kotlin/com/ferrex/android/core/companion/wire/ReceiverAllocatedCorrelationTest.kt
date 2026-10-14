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

class ReceiverAllocatedCorrelationTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun idleAndBusyAllocatedLoadsReadAndRetireOriginalReceiptAfterAggregateReasonChanges() = runBlocking {
        for (busy in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val origin = server.url("/").toString().trimEnd('/')
                fun client(session: Int) = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, "account", "login", "pub-$session",
                    wireId(session).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture-$session", { true }),
                    OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
                val submitted = request().expected.copy(context = if (busy) ordinary() else null)
                val allocated = ExpectedPlayback(submitted.fence.copy(localGeneration = 17), 8, null)
                val target = StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(101)), StartIntent.Resume)
                val action = Action.PlaySelected(target, Placement.Now)
                val prepared = PreparedPlayback.Ordinary(OrdinaryViewingBinding(1, wireId(102), target.mediaId, CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 42),
                    wireId(92), wireId(103), 5, 7, ProgressPolicy.Ordinary), 13, 60_000)
                val permit = ExecutionPermit(wireId(204), wireId(20), request().expiresAt, allocated, action, prepared)
                val superseded = CommandReceipt(1, permit.operationId, 5, request().issuedAt, request().expiresAt, submitted, action,
                    Execution.Superseded, permit.executionId, null, "authority_or_local_control_effect_unknown")
                server.enqueue(reply(superseded))
                assertEquals(superseded, (client(90).receiverReceipt(origin, wireId(90), submitted, permit) as CompanionHttpResult.Success).value)
                assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
                val current = client(93)
                val retired = superseded.copy(sequence = 6, reason = "retired_authority_effect_unknown")
                val facts = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Receiver, true, true, retired, true)
                server.enqueue(reply(facts))
                assertEquals(facts, (current.retiredReceiverFacts(origin, wireId(90), submitted, permit) as CompanionHttpResult.Success).value)
                assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
                val issue = CompanionRequestIdentity.issue(CompanionServiceClock.capture(request().issuedAt, 1000), 1000)
                val packet = RetireReceiverCommand(1, WireUuid(issue.id), issue.issuedAt, wireId(90), permit.executionId, allocated.fence,
                    RetiredExecutorQuiescence(WireUuid(issue.id), wireId(205), 1, 1))
                val body = connectedJson.encodeToString(packet)
                val retirement = RetiredReceiverFacts(1, permit.operationId, packet.requestId, packet.quiescence.witnessId, true, true, true, retired)
                server.enqueue(reply(retirement))
                assertEquals(retirement, (current.retireReceiver(origin, permit.operationId, submitted, permit, body) as CompanionHttpResult.Success).value)
                val post = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("POST", post.method); assertEquals(body, post.body.readUtf8())
                assertEquals(allocated.fence, packet.expected) // Actual native proof uses authorization allocation.
                assertEquals(submitted, retirement.receipt.expected) // Immutable receipt retains submitted source/idle expectation.
                server.enqueue(reply(retirement.copy(receipt = retired.copy(expected = allocated))))
                assertEquals(CompanionHttpFailure.InvalidResponse, (current.retireReceiver(origin, permit.operationId, submitted, permit, body) as CompanionHttpResult.Failure).reason)
                server.takeRequest(1, TimeUnit.SECONDS)
                server.enqueue(reply(facts.copy(lastReceipt = retired.copy(executionId = wireId(206)))))
                assertEquals(CompanionHttpFailure.InvalidResponse, (current.retiredReceiverFacts(origin, wireId(90), submitted, permit) as CompanionHttpResult.Failure).reason)
                server.takeRequest(1, TimeUnit.SECONDS)
                assertEquals(5, server.requestCount)
            } finally { server.shutdown() }
        }
    }
}
