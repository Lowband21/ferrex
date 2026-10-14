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

class QueueReturnTargetFactsClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> response(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun selectedGrantAndExplicitKnownOriginReadOnlyReturnTypedIdentityAndNeverCommandOrPermit() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val grant = ConnectedGrant(wireId(21), 2, wireId(20), wireId(22), request().expiresAt, emptyList())
            server.enqueue(response<QueueReturnTargetFacts?>(null))
            assertNull((client.queueReturnTarget(grant) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            for (target in listOf(StartTarget.FiniteChannel(wireId(101)), StartTarget.PersonalChannel(wireId(102)))) {
                val facts = QueueReturnTargetFacts(1, 4, target)
                server.enqueue(response<QueueReturnTargetFacts?>(facts)); assertEquals(facts, (client.queueReturnTarget(grant) as CompanionHttpResult.Success).value)
                assertEquals("/api/v1/companion/connected/grants/${grant.grantId.value}/queue/return-target", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
                val old = facts.copy(retiredQueue = RetiredWaitingQueue(wireId(30), 7))
                server.enqueue(response<QueueReturnTargetFacts?>(old)); assertEquals(old, (client.queueReturnTarget(grant, wireId(30)) as CompanionHttpResult.Success).value)
                val read = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("GET", read.method); assertEquals("/api/v1/companion/connected/grants/${grant.grantId.value}/queue/return-target?origin_operation_id=${wireId(30).value}", read.path)
                server.enqueue(response<QueueReturnTargetFacts?>(old.copy(retiredQueue = RetiredWaitingQueue(wireId(31), 7))))
                assertEquals(CompanionHttpFailure.InvalidResponse, (client.queueReturnTarget(grant, wireId(30)) as CompanionHttpResult.Failure).reason); server.takeRequest(1, TimeUnit.SECONDS)
            }
            server.enqueue(response<QueueReturnTargetFacts?>(QueueReturnTargetFacts(1, 4, StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.queueReturnTarget(grant) as CompanionHttpResult.Failure).reason); server.takeRequest(1, TimeUnit.SECONDS)
            assertTrue((client.recover() as CompanionHttpResult.Success).value.isEmpty())
        } finally { server.shutdown() }
    }
}
