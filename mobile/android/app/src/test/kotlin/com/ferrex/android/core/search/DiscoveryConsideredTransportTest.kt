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
    @Test fun builderProbeUsesTheScopedReadAndTheSameProfileAsMobileBuilds() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/gateway/").toString()
            val scope = ServerCacheScope.from(origin, id(1))
            val config = ServerConfig().apply { setUrl(origin) }
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), config,
                captureReview = { DiscoveryReviewCredentials("fixture-token") { true } })
            for ((profile, enabled) in listOf("luna" to true, "super" to false)) {
                server.enqueue(MockResponse().setBody("""
                    {"status":"success","data":{"version":3,"enabled":true,"classifier_available":true,
                     "profiles":["$profile"],"max_requested_count":8,"max_evaluated_candidates":4096,"plan_edit_v1":false}}
                """))
                val answer = transport.checkBuilder(scope)
                assertTrue(answer is ApiResult.Success && answer.data == enabled)
                val request = server.takeRequest()
                assertEquals("GET", request.method)
                assertEquals(0, request.bodySize)
                assertEquals("/gateway/api/v1/discovery/pipeline-capabilities", request.path)
                assertEquals("Bearer fixture-token", request.getHeader("Authorization"))
            }
            server.enqueue(MockResponse().setBody("{}"))
            assertTrue(transport.checkBuilder(scope) is ApiResult.ParseError)
        }
    }

    @Test fun incompleteStatusResponsesStayRecoverable() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/").toString()
            val scope = ServerCacheScope.from(origin, id(1))
            val config = ServerConfig().apply { setUrl(origin) }
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), config,
                captureReview = { DiscoveryReviewCredentials("fixture-token") { true } })
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"request_id":"${id(6)}"}}"""))
            assertTrue(transport.readDiscoveryOperation(scope, id(6)) is ApiResult.ParseError)
            assertEquals(1, server.requestCount)
        }
    }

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
