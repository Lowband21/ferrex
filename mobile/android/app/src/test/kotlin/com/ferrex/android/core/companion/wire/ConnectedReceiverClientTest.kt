package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectedReceiverClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun onlyFreshCorrelatedPostHandsPermitToSoleRuntimeOnceAndLossNeverRetriesOrReconstructsFromGet() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val current = AtomicBoolean(true)
            val privateRoot = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", current::get), OkHttpClient(), CompanionCommandJournal(privateRoot))
            val cap = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Pause), true, true, false, false, 64, 64, 30, 15)
            server.enqueue(reply(cap)); client.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
            val request = request().copy(action = Action.Pause)
            val pending = CommandReceipt(1, request.operationId, 1, request.issuedAt, request.expiresAt, request.expected, request.action, Execution.Pending, null, null, null)
            val delivery = CommandDelivery(1, pending, "a".repeat(64))
            val baseline = snapshot().copy(sequence = 6, capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Pause)))
            val permit = ExecutionPermit(wireId(80), request.operationId, request.expiresAt, baseline.expected(), Action.Pause, null)
            server.enqueue(reply(pending.copy(sequence = 2)))
            assertTrue(client.acknowledgeReceiverDelivery(delivery) is CompanionHttpResult.Success)
            val acknowledgement = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("POST", acknowledgement.method)
            assertEquals(AcknowledgeDelivery(delivery.payloadDigest), connectedJson.decodeFromString<AcknowledgeDelivery>(acknowledgement.body.readUtf8()))
            server.enqueue(reply(permit))
            val fresh = (client.authorizeReceiver(delivery, baseline) as CompanionHttpResult.Success).value
            val authorized = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("POST", authorized.method)
            assertEquals(AuthorizeCommand(delivery.payloadDigest, baseline), connectedJson.decodeFromString<AuthorizeCommand>(authorized.body.readUtf8()))
            assertEquals(permit, connectedJson.decodeFromString<ExecutionPermit>(fresh.permitJson))
            assertEquals(delivery.payloadDigest, fresh.payloadDigest)
            assertSame(fresh, fresh.takeForExecutor())
            assertNull(fresh.takeForExecutor())
            val observed = pending.copy(sequence = 3, execution = Execution.Observed, executionId = permit.executionId, observed = ObservedEffect.PlaybackState(false))
            server.enqueue(reply(CommandEventPage(listOf(CommandDelivery(2, observed, delivery.payloadDigest)), 2)))
            val facts = (client.receiverEvents(wireId(22), 1) as CompanionHttpResult.Success).value
            assertEquals(observed, facts.events.single().receipt)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            server.enqueue(MockResponse().setResponseCode(503))
            assertEquals(CompanionDelivery.Uncertain, (client.authorizeReceiver(delivery.copy(receipt = pending.copy(operationId = wireId(81))), baseline) as CompanionHttpResult.Failure).delivery)
            assertEquals("POST", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            assertEquals(5, server.requestCount)
            server.enqueue(reply(permit))
            val stale = (client.authorizeReceiver(delivery, baseline) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS)
            current.set(false)
            assertNull(stale.takeForExecutor())
            assertEquals(6, server.requestCount)
            assertTrue(privateRoot.walkTopDown().none { it.isFile && it.extension == "json" }) // No competing receiver journal was created.
            assertEquals(CompanionHttpFailure.BindingChanged, (client.recover() as CompanionHttpResult.Failure).reason)
        } finally { server.shutdown() }
    }
}
