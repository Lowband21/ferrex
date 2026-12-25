package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class DiscoveryConsideredTransportTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    @Test fun pagesAndIdentityLookupPinOriginCredentialsCursorAndExactReadBody() = runTest {
        MockWebServer().use { server ->
            server.start()
            val result = DiscoveryConsideredPage(1, id(6), "proposal-v1", "evidence-v1", emptyList(), null, 0)
            repeat(2) { server.enqueue(MockResponse().setResponseCode(200).setBody("{\"status\":\"success\",\"data\":${Json.encodeToString(result)}}")) }
            val scope = ServerCacheScope.from(server.url("/gateway/").toString(), id(1))
            val config = ServerConfig().apply { setUrl(server.url("/gateway/").toString()) }
            var current = true
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), config, captureReview = { DiscoveryReviewCredentials("fixture-token") { current } })
            config.setUrl("http://replacement.invalid")
            val cursor = "opaque+/=cursor?"
            assertTrue(transport.readConsidered(scope, id(6), cursor, DiscoveryConsideredSort.Year) is ApiResult.Success)
            val get = server.takeRequest()
            assertEquals("GET", get.method); assertEquals(0, get.bodySize)
            assertEquals("/gateway/api/v1/discovery/proposals/${id(6)}/considered", get.requestUrl!!.encodedPath)
            assertEquals(cursor, get.requestUrl!!.queryParameter("cursor")); assertEquals("year", get.requestUrl!!.queryParameter("sort"))
            assertEquals("40", get.requestUrl!!.queryParameter("page_size")); assertEquals("Bearer fixture-token", get.getHeader("Authorization"))
            val ids = listOf(SearchMediaId(SearchMediaType.Movie, id(20)))
            assertTrue(transport.lookupConsidered(scope, id(6), ids) is ApiResult.Success)
            val lookup = server.takeRequest()
            assertEquals("POST", lookup.method); assertEquals("/gateway/api/v1/discovery/proposals/${id(6)}/considered:lookup", lookup.path)
            assertEquals(Json.parseToJsonElement(Json.encodeToString(DiscoveryConsideredIdentitiesRequest(ids))), Json.parseToJsonElement(lookup.body.readUtf8()))
            assertEquals("Bearer fixture-token", lookup.getHeader("Authorization"))
            current = false
            assertFalse(transport.readConsidered(scope, id(6), null, DiscoveryConsideredSort.Title) is ApiResult.Success)
            assertFalse(transport.lookupConsidered(scope, id(6), ids) is ApiResult.Success)
            assertEquals(2, server.requestCount)
        }
    }
}
