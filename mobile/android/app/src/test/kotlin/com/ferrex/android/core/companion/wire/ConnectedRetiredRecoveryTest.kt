package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.jsonObject
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectedRetiredRecoveryTest {
    @get:Rule val temporary = TemporaryFolder()
    private fun authority(server: MockWebServer, session: Int) = CompanionAuthority(server.url("/").toString().trimEnd('/'),
        "account", "logical-login", "publication-$session", wireId(session).value, wireId(91).value, wireId(92).value)
    private fun receipt(execution: Execution, sequence: Long, executionId: WireUuid? = null) = CommandReceipt(1, request().operationId,
        sequence, request().issuedAt, request().expiresAt, request().expected, request().action, execution, executionId,
        if (execution == Execution.Observed) ObservedEffect.Seek(ConfirmedPosition(10, 32_000, 100_000)) else null, null)

    @Test fun overlappingRecoveryKeepsAndReturnsNewerTerminalFactsAcrossJournalInstances() = runBlocking {
        for (outcome in listOf(Execution.Observed, Execution.FailedBeforeEffect)) {
            val server = MockWebServer(); server.start()
            val staleSeen = CountDownLatch(1); val releaseStale = CountDownLatch(1)
            try {
                val root = temporary.newFolder()
                val old = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "old", { true }),
                    OkHttpClient(), CompanionCommandJournal(root))
                old.prepare(request())
                fun client() = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 93), server.url("/").toString(), "new", { true }),
                    OkHttpClient(), CompanionCommandJournal(root))
                val first = client(); val second = client()
                val recovered = (first.recover() as CompanionHttpResult.Success).value.single()
                val stale = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, true, true,
                    receipt(Execution.Authorized, 2, wireId(31)), true)
                val terminal = stale.copy(lastReceipt = receipt(outcome, 3, wireId(31)), effectUnknown = false)
                fun reply(facts: RetiredCommandFacts) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(facts)}}""")
                val gets = AtomicInteger()
                server.dispatcher = object : Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        check(request.method == "GET" && request.path!!.contains("/recovery?"))
                        return when (gets.incrementAndGet()) {
                            1 -> { staleSeen.countDown(); check(releaseStale.await(5, TimeUnit.SECONDS)); reply(stale) }
                            2 -> reply(terminal)
                            3 -> reply(stale.copy(lastReceipt = stale.lastReceipt.copy(sequence = 4)))
                            else -> reply(stale.copy(lastReceipt = stale.lastReceipt.copy(sequence = 3)))
                        }
                    }
                }
                val delayed = async(Dispatchers.IO) { first.retiredFacts(recovered) }
                assertTrue(staleSeen.await(5, TimeUnit.SECONDS))
                assertEquals(terminal, (second.retiredFacts(recovered) as CompanionHttpResult.Success).value)
                releaseStale.countDown()
                assertEquals(terminal, (delayed.await() as CompanionHttpResult.Success).value)
                assertEquals(terminal, (first.retiredFacts(recovered) as CompanionHttpResult.Success).value)
                assertEquals(CompanionHttpFailure.InvalidResponse, (second.retiredFacts(recovered) as CompanionHttpResult.Failure).reason)
                val stored = connectedJson.parseToJsonElement(root.walkTopDown().single { it.extension == "json" }.readText()).jsonObject
                assertEquals(terminal, connectedJson.decodeFromJsonElement(RetiredCommandFacts.serializer(), stored.getValue("retiredFacts")))
                assertEquals(terminal.lastReceipt, connectedJson.decodeFromJsonElement(CommandReceipt.serializer(), stored.getValue("receipt")))
                assertTrue((client().recover() as CompanionHttpResult.Success).value.isEmpty())
                assertEquals(4, server.requestCount)
            } finally { releaseStale.countDown(); server.shutdown() }
        }
    }

    @Test fun retiredExpiredFactsRetainUnknownEffectAndRequireNewSelectionWithoutSendingOrLoading() = runTest {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val old = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "old", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            assertTrue(old.prepare(request()) is CompanionHttpResult.Success)
            val current = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 93), server.url("/").toString(), "current", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            val recovered = (current.recover() as CompanionHttpResult.Success).value.single()
            assertEquals(wireId(90), recovered.originalAuthSessionId)
            assertEquals(wireId(91), recovered.originalDeviceSessionId)
            assertEquals(wireId(92), recovered.originalClientDeviceId)
            val facts = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, true, true,
                receipt(Execution.Expired, 2), true)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(facts)}}"""))
            assertEquals(facts, (current.retiredFacts(recovered) as CompanionHttpResult.Success).value)
            val call = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("GET", call.method)
            assertEquals("/api/v1/companion/connected/commands/${request().operationId.value}/recovery?original_auth_session_id=${wireId(90).value}", call.path)
            val history = (current.recover() as CompanionHttpResult.Success).value.single()
            assertEquals(CompanionJournalPhase.Retired, history.phase)
            assertEquals(facts, history.retiredFacts)
            assertEquals(request(), history.original)
            assertTrue(history.retiredFacts!!.requiresFreshSelection)
            assertEquals(1, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun missingLineageAndMalformedFlagsDoNotTurnHistoryIntoExecutionAuthority() = runTest {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val old = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 90), server.url("/").toString(), "old", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            old.prepare(request())
            val current = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 93), server.url("/").toString(), "new", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            val recovered = (current.recover() as CompanionHttpResult.Success).value.single()
            server.enqueue(MockResponse().setResponseCode(404))
            assertEquals(CompanionDelivery.ReadOnly, (current.retiredFacts(recovered) as CompanionHttpResult.Failure).delivery)
            assertEquals(request(), (current.recover() as CompanionHttpResult.Success).value.single().original)
            val invalid = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Controller, false, false,
                receipt(Execution.Authorized, 2, wireId(31)), true)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(invalid)}}"""))
            assertEquals(CompanionHttpFailure.InvalidResponse, (current.retiredFacts(recovered) as CompanionHttpResult.Failure).reason)
            assertNull((current.recover() as CompanionHttpResult.Success).value.single().retiredFacts)
            assertEquals(2, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun legacyJournalDoesNotGuessOriginalSessionFromCurrentIdentity() = runTest {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val oldAuthority = authority(server, 90).copy(serverAuthSessionId = null, controllerDeviceSessionId = null, controllerClientDeviceId = null)
            val journal = CompanionCommandJournal(root)
            // A retained old record lacks endpoint identities. Never backfill it from current authority.
            journal.prepare(oldAuthority, connectedJson.encodeToString(request()), request())
            val current = ConnectedCompanionClient(CompanionHttpBinding(authority(server, 93), server.url("/").toString(), "new", { true }),
                OkHttpClient(), journal)
            val legacy = (current.recover() as CompanionHttpResult.Success).value.single()
            assertNull(legacy.originalAuthSessionId)
            assertEquals(CompanionHttpFailure.MissingIdentity, (current.retiredFacts(legacy) as CompanionHttpResult.Failure).reason)
            assertEquals(0, server.requestCount)
            assertEquals(request(), (current.recover() as CompanionHttpResult.Success).value.single().original)
        } finally { server.shutdown() }
    }
}
