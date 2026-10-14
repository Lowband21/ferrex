package com.ferrex.android.core.auth.tv

import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class TvAuthorizationTransportTest {
    @Test fun initialServerIdentityDiscoveryIsPublicAndFencedBeforeAChallengeExists() = runBlocking {
        val http=MockWebServer();http.start()
        try {
            val location=TvServerLocation(http.url("/").toString().trimEnd('/'),1);var current=true
            val transport=OkHttpTvAuthorizationTransport({ false },{ null },locationCurrent={ current && it==location })
            http.enqueue(MockResponse().setBody("""{"status":"success","data":${tvJson.encodeToString(TvCapabilities(1,true,SERVER,"ferrex-tv-proof-v1","ed25519",300,5,false))}}"""))
            assertEquals(SERVER,(transport.discoverCapabilities(location) as TvResult.Ok).value.server_id)
            assertNull(http.takeRequest().getHeader("Authorization"));current=false
            assertEquals(TvFailure.StaleScope,(transport.discoverCapabilities(location) as TvResult.Failed).failure);assertEquals(1,http.requestCount)
        } finally { http.shutdown() }
    }
    @Test fun publicRequestsCarryNoBearerAndReviewUsesCapturedPhoneCredential() = runBlocking {
        val http=MockWebServer();http.start()
        try {
            val b=server.copy(origin=http.url("/").toString().trimEnd('/'))
            val transport=OkHttpTvAuthorizationTransport({ true },{ TvPhoneCredentials("fixture-bearer") { true } })
            http.enqueue(MockResponse().setBody("""{"status":"success","data":${tvJson.encodeToString(TvCapabilities(1,true,SERVER,"ferrex-tv-proof-v1","ed25519",300,5,false))}}"""))
            assertTrue(transport.capabilities(b) is TvResult.Ok)
            assertNull(http.takeRequest().getHeader("Authorization"))
            http.enqueue(MockResponse().setBody("""{"status":"success","data":${tvJson.encodeToString(TvReview(status(),ACCOUNT,device,"0".repeat(64),"fixture-handle"))}}"""))
            transport.review(phone.copy(server=b),TvReviewRequest("0123ABCD"))
            val req=http.takeRequest();assertEquals("POST",req.method);assertEquals("/api/v1/auth/tv/review",req.path)
            assertEquals("Bearer fixture-bearer",req.getHeader("Authorization"));assertEquals("""{"code":"0123ABCD"}""",req.body.readUtf8())
        } finally { http.shutdown() }
    }
    @Test fun redirectsRateLimitsAndGenericErrorsCannotTriggerRetriesOrAccountInference() = runBlocking {
        val http=MockWebServer();val other=MockWebServer();http.start();other.start()
        try {
            val b=server.copy(origin=http.url("/").toString().trimEnd('/'))
            val transport=OkHttpTvAuthorizationTransport({ true },{ null })
            http.enqueue(MockResponse().setResponseCode(307).setHeader("Location",other.url("/")))
            assertEquals(TvFailure.Http,(transport.poll(b,CHALLENGE,TvPoll("fixture-secret")) as TvResult.Failed).failure)
            http.enqueue(MockResponse().setResponseCode(429).setHeader("Retry-After","17").setBody("""{"success":false,"error":"rate_limited"}"""))
            assertEquals(17,(transport.poll(b,CHALLENGE,TvPoll("fixture-secret")) as TvResult.Failed).retryAfterSeconds)
            http.enqueue(MockResponse().setResponseCode(403).setBody("""{"error":"account_missing_or_setup_needed"}"""))
            assertEquals(TvFailure.Http,(transport.poll(b,CHALLENGE,TvPoll("fixture-secret")) as TvResult.Failed).failure)
            assertEquals(3,http.requestCount);assertEquals(0,other.requestCount)
        } finally { http.shutdown();other.shutdown() }
    }
    @Test fun latePhoneResponseAfterSessionReplacementIsDiscarded() = runBlocking {
        val http=MockWebServer();http.start();val entered=CountDownLatch(1);val release=CountDownLatch(1);val current=AtomicBoolean(true)
        try {
            http.dispatcher=object:Dispatcher() { override fun dispatch(request:RecordedRequest):MockResponse {
                entered.countDown();check(release.await(3,TimeUnit.SECONDS));return MockResponse().setResponseCode(401)
            } }
            val transport=OkHttpTvAuthorizationTransport({ true },{ TvPhoneCredentials("old") { current.get() } })
            val b=phone.copy(server=server.copy(origin=http.url("/").toString().trimEnd('/')))
            val pending=async(Dispatchers.Default) { transport.review(b,TvReviewRequest("0123ABCD")) }
            assertTrue(withContext(Dispatchers.IO) { entered.await(2,TimeUnit.SECONDS) });current.set(false);release.countDown()
            assertEquals(TvFailure.StaleScope,(pending.await() as TvResult.Failed).failure);assertEquals(1,http.requestCount)
        } finally { release.countDown();http.shutdown() }
    }
    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun queuedDispatchCannotBorrowNewSessionAndSecretTypesRedactDiagnostics() = runTest {
        val http=MockWebServer();http.start();var current=true
        try {
            val b=phone.copy(server=server.copy(origin=http.url("/").toString().trimEnd('/')))
            val transport=OkHttpTvAuthorizationTransport({ true },{ TvPhoneCredentials("do-not-print") { current } },StandardTestDispatcher(testScheduler))
            val pending=async(start=CoroutineStart.UNDISPATCHED) { transport.review(b,TvReviewRequest("0123ABCD")) }
            current=false;runCurrent();assertEquals(TvFailure.StaleScope,(pending.await() as TvResult.Failed).failure)
            assertEquals(0,http.requestCount)
            val secrets=listOf(TvPoll("do-not-print"),TvPhoneCredentials("do-not-print") { true },TvDecision(CHALLENGE,"0","0".repeat(64),"do-not-print",true),TvRedemption(status(),com.ferrex.android.core.api.AuthTokens("do-not-print","do-not-print")))
            assertTrue(secrets.none { it.toString().contains("do-not-print") })
        } finally { http.shutdown() }
    }
}
