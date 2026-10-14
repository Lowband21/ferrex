package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class CompanionJournalOrderingTest {
    @get:Rule val temporary = TemporaryFolder()
    @Test fun newerObservedSurvivesOverlappingOldGetDelayedPostAndLaterReadFailure() = runBlocking {
        val server = MockWebServer(); server.start()
        val postSeen = CountDownLatch(1); val oldGetSeen = CountDownLatch(1)
        val releasePost = CountDownLatch(1); val releaseOldGet = CountDownLatch(1)
        try {
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login",
                serverAuthSessionId = wireId(90).value, controllerDeviceSessionId = wireId(91).value, controllerClientDeviceId = wireId(92).value)
            val root = temporary.newFolder()
            fun client() = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            val submitting = client(); val reading = client() // Distinct journal instances, same storage owner.
            val cap = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Seek), true, true, false, false, 64, 64, 30, 15)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(cap)}}""")); submitting.capabilities()
            val original = request()
            val prepared = (submitting.prepare(original) as CompanionHttpResult.Success).value
            val pending = CommandReceipt(1, original.operationId, 1, original.issuedAt, original.expiresAt, original.expected,
                original.action, Execution.Pending, null, null, null)
            val observed = pending.copy(sequence = 3, execution = Execution.Observed, executionId = wireId(31),
                observed = ObservedEffect.Seek(ConfirmedPosition(10, 32_000, 100_000)))
            fun reply(receipt: CommandReceipt) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(receipt)}}""")
            val gets = AtomicInteger()
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.method == "POST") {
                        postSeen.countDown()
                        check(releasePost.await(5, TimeUnit.SECONDS))
                        return reply(pending)
                    }
                    return when (gets.incrementAndGet()) {
                        1 -> { oldGetSeen.countDown(); check(releaseOldGet.await(5, TimeUnit.SECONDS)); reply(pending) }
                        2 -> reply(observed)
                        3 -> MockResponse().setResponseCode(503)
                        4 -> reply(pending.copy(sequence = 4)) // A higher sequence cannot reopen definitive terminal facts.
                        else -> reply(pending.copy(sequence = 3)) // Same-sequence changed payload is a visible conflict.
                    }
                }
            }
            val post = async(Dispatchers.IO) { submitting.submit(prepared) }
            assertTrue(postSeen.await(5, TimeUnit.SECONDS))
            val staleGet = async(Dispatchers.IO) { reading.readback(prepared) }
            assertTrue(oldGetSeen.await(5, TimeUnit.SECONDS))
            assertEquals(observed, (submitting.readback(prepared) as CompanionHttpResult.Success).value)
            releaseOldGet.countDown()
            assertEquals(observed, (staleGet.await() as CompanionHttpResult.Success).value)
            releasePost.countDown()
            assertEquals(observed, (post.await() as CompanionHttpResult.Success).value)
            assertEquals(observed, (reading.readback(prepared) as CompanionHttpResult.Success).value)
            assertEquals(observed, (reading.readback(prepared) as CompanionHttpResult.Success).value)
            val conflict = reading.readback(prepared) as CompanionHttpResult.Failure
            assertEquals(CompanionHttpFailure.InvalidResponse, conflict.reason)
            assertTrue((client().recover() as CompanionHttpResult.Success).value.isEmpty())
            assertEquals(7, server.requestCount) // One capability read, one POST and five explicit GETs.
            val record = root.walkTopDown().single { it.isFile && it.extension == "json" }.readText()
            assertTrue(record.contains("\"sequence\":3"))
            assertTrue(record.contains("\"phase\":\"Settled\""))
            assertTrue(record.contains("\"execution\":\"observed\""))
        } finally {
            releasePost.countDown(); releaseOldGet.countDown(); server.shutdown()
        }
    }
}
