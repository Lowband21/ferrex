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

class ConnectedReceiverRecoveryTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun receiverSessionReplacementUsesOnlyCorrelatedRoleSpecificFactsWithoutPermitOrExecutionReplay() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val origin = server.url("/").toString().trimEnd('/')
            fun client(session: Int) = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, "account", "login", "pub-$session",
                wireId(session).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture-$session", { true }),
                OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val original = request()
            val permit = ExecutionPermit(wireId(80), original.operationId, original.expiresAt,
                original.expected.copy(snapshotSequence = 6), original.action, null)
            val historical = CommandReceipt(1, original.operationId, 3, original.issuedAt, original.expiresAt, original.expected,
                original.action, Execution.Unknown, permit.executionId, null, null)
            server.enqueue(reply(historical))
            assertEquals(historical, (client(90).receiverReceipt(origin, wireId(90), original.expected, permit) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val renewed = client(93)
            assertEquals(CompanionDelivery.ReadOnly, (renewed.receiverReceipt(origin, wireId(90), original.expected, permit) as CompanionHttpResult.Failure).delivery)
            assertEquals(1, server.requestCount)
            val facts = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Receiver, true, true, historical, true)
            server.enqueue(reply(facts))
            assertEquals(facts, (renewed.retiredReceiverFacts(origin, wireId(90), original.expected, permit) as CompanionHttpResult.Success).value)
            val recovery = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("GET", recovery.method)
            assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/recovery?original_auth_session_id=${wireId(90).value}", recovery.path)
            assertEquals("Bearer fixture-93", recovery.getHeader("Authorization"))
            server.enqueue(reply(facts.copy(endpoint = RecoveredEndpoint.Controller)))
            assertEquals(CompanionHttpFailure.InvalidResponse, (renewed.retiredReceiverFacts(origin, wireId(90), original.expected, permit) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(CompanionHttpFailure.BindingChanged, (renewed.retiredReceiverFacts("https://another-server.test", wireId(90), original.expected, permit) as CompanionHttpResult.Failure).reason)
            server.enqueue(MockResponse().setResponseCode(404))
            assertEquals(CompanionDelivery.ReadOnly, (renewed.retiredReceiverFacts(origin, wireId(90), original.expected, permit) as CompanionHttpResult.Failure).delivery)
            server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(4, server.requestCount)
            assertTrue((renewed.recover() as CompanionHttpResult.Success).value.isEmpty())
        } finally { server.shutdown() }
    }
}
