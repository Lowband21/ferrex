package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCredentials
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.search.*
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.Call
import okhttp3.EventListener
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException
import java.util.UUID
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

class ArtworkCandidateTransportTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private fun page(policy: Long = 1, library: String = id(10)) = GlobalSearchResponse(listOf(GlobalSearchGroup(
        "series:${id(20)}", GlobalSearchCard("series:${id(20)}", SearchMediaId(SearchMediaType.Series, id(20)), library,
            "Cold QA", posterIid = id(40)), GlobalSearchMatch("exact", "title", "Title match")
    )), 21, "opaque-next", policy)

    private fun configure(server: MockWebServer, policy: Long = 1, library: String = id(10), wrongStamp: Boolean = false, deniedCard: Boolean = false, delayFirstCard: Boolean = false): CollectionAuthority {
        val user = UUID.randomUUID().toString()
        val scope = verifiedTestScope(server.url("/").toString(), user, listOf(id(10)))
        val grant = ContentAccessAuthority.snapshot(scope)!!
        val cardReads = AtomicInteger()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = when (request.requestUrl!!.encodedPath) {
                "/api/v1/search" -> MockResponse().setBody("{\"status\":\"success\",\"data\":${artworkJson.encodeToString(page(policy, library))}}")
                "/api/v1/libraries/indices/capabilities" -> MockResponse().setBody("""{"data":{"schema_version":1,"card_summaries_v1":true}}""")
                "/api/v1/media/cards:resolve" -> if (deniedCard) MockResponse().setResponseCode(403) else {
                    val input = artworkJson.parseToJsonElement(request.body.clone().readUtf8()).jsonObject
                    val data = buildJsonObject {
                        put("schema_version", 1); put("request_id", input.getValue("request_id"))
                        put("stamp", buildJsonObject {
                            put("account_id", user); put("server_id", grant.serverId); put("policy_revision", 1)
                            put("corpus_revision", if (wrongStamp) 2 else 1); put("catalog_sequence", 1); put("watch_sequence", 1)
                        })
                        put("items", buildJsonArray { input.getValue("media_ids").jsonArray.forEach { media -> add(buildJsonObject {
                            put("media_id", media); put("library_id", id(10)); put("summary", buildJsonObject {
                                put("title", "Canonical QA"); put("poster_iid", id(41)); put("backdrop_iid", id(42))
                            })
                        }) } })
                    }
                    MockResponse().setBody("{\"data\":$data}").also {
                        if (delayFirstCard && cardReads.getAndIncrement() == 0) it.setBodyDelay(4, TimeUnit.SECONDS)
                    }
                }
                else -> MockResponse().setResponseCode(404)
            }
        }
        return CollectionAuthority.fromVerifiedSession(scope.canonicalServerUrl, user, "session")!!
    }

    @Test fun coldSearchUsesCanonicalSourcesAndNeverLoadsBrowseOrMembers() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = configure(server)
            val transport = OkHttpArtworkTransport(OkHttpClient()) { CollectionCredentials(authority, "fixture-token") }
            val poster = transport.candidates(authority, ArtworkSlot.Poster, "Cold QA") as ApiResult.Success
            assertEquals(id(41), poster.data.choices.single().key.iid); assertTrue(poster.data.more)
            val search = server.takeRequest(2, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/search", search.path); assertEquals("POST", search.method)
            assertEquals("Bearer fixture-token", search.getHeader("Authorization"))
            val body = artworkJson.parseToJsonElement(search.body.readUtf8()).jsonObject
            assertEquals(20, body.getValue("page_size").jsonPrimitive.int)
            assertEquals(listOf("title"), body.getValue("fields").jsonArray.map { it.jsonPrimitive.content })
            assertTrue(body.getValue("filters").jsonObject.getValue("library_ids").jsonArray.isEmpty())
            assertEquals("/api/v1/libraries/indices/capabilities", server.takeRequest().path)
            assertEquals("/api/v1/media/cards:resolve", server.takeRequest().path)
            val backdrop = transport.candidates(authority, ArtworkSlot.Backdrop, "Cold QA") as ApiResult.Success
            assertEquals(id(42), backdrop.data.choices.single().key.iid)
            assertEquals(5, server.requestCount) // Two bounded searches/resolves, one existing capability read.
        }
    }

    @Test fun newerPolicyForeignLibraryChangedStampAndLateDenialCannotAdmitImages() = runBlocking {
        for (scenario in 0..3) MockWebServer().use { server ->
            server.start()
            val authority = configure(server, policy = if (scenario == 0) 2 else 1,
                library = if (scenario == 1) id(99) else id(10), wrongStamp = scenario == 2, deniedCard = scenario == 3)
            val transport = OkHttpArtworkTransport(OkHttpClient()) { CollectionCredentials(authority, "fixture-token") }
            // A newer policy or a refused card reports AccessStale under the grant's epoch (D6); nothing closes natively.
            val stale = mutableListOf<Long>()
            ContentAccessAuthority.onStale = { stale += it }
            try {
                assertFalse(transport.candidates(authority, ArtworkSlot.Poster, "Cold QA") is ApiResult.Success)
            } finally { ContentAccessAuthority.onStale = null }
            assertEquals(if (scenario >= 2) 3 else 1, server.requestCount)
            assertEquals(if (scenario == 0 || scenario == 3) listOf(ContentAccessAuthority.state.value.epoch) else emptyList<Long>(), stale)
            assertNotNull(ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId))
        }
    }

    @Test fun canceledCandidateReadClosesActualHttpCall() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = configure(server)
            server.dispatcher = QueueDispatcher().apply { enqueueResponse(MockResponse().setSocketPolicy(SocketPolicy.NO_RESPONSE)) }
            val failed = CompletableDeferred<Unit>()
            val client = OkHttpClient.Builder().eventListener(object : EventListener() {
                override fun callFailed(call: Call, ioe: IOException) { failed.complete(Unit) }
            }).build()
            val transport = OkHttpArtworkTransport(client) { CollectionCredentials(authority, "fixture-token") }
            val job = launch(Dispatchers.Default) { transport.candidates(authority, ArtworkSlot.Poster, "Cold QA") }
            assertNotNull(server.takeRequest(5, TimeUnit.SECONDS))
            job.cancelAndJoin()
            withTimeout(5000) { failed.await() }
            assertEquals(1, server.requestCount)
        }
    }

    @Test fun canceledDelayedCardBodyReleasesNextCandidateQueryImmediately() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = configure(server, delayFirstCard = true)
            val cardCanceled = CompletableDeferred<Unit>()
            val client = OkHttpClient.Builder().eventListener(object : EventListener() {
                override fun callFailed(call: Call, ioe: IOException) {
                    if (call.request().url.encodedPath == "/api/v1/media/cards:resolve") cardCanceled.complete(Unit)
                }
            }).build()
            val transport = OkHttpArtworkTransport(client) { CollectionCredentials(authority, "fixture-token") }
            val old = async(Dispatchers.Default) { transport.candidates(authority, ArtworkSlot.Poster, "Old query") }
            assertEquals("/api/v1/search", server.takeRequest(5, TimeUnit.SECONDS)!!.path)
            assertEquals("/api/v1/libraries/indices/capabilities", server.takeRequest(5, TimeUnit.SECONDS)!!.path)
            assertEquals("/api/v1/media/cards:resolve", server.takeRequest(5, TimeUnit.SECONDS)!!.path)
            withTimeout(2000) {
                old.cancelAndJoin()
                cardCanceled.await()
                val replacement = transport.candidates(authority, ArtworkSlot.Poster, "New query") as ApiResult.Success
                assertEquals(id(41), replacement.data.choices.single().key.iid)
            }
            assertEquals(5, server.requestCount)
        }
    }

    @Test fun searchRedirectCannotForwardCapturedCredentials() = runBlocking {
        MockWebServer().use { server -> MockWebServer().use { other ->
            server.start(); other.start(); val authority = configure(server)
            server.dispatcher = QueueDispatcher().apply { enqueueResponse(MockResponse().setResponseCode(307).setHeader("Location", other.url("/api/v1/search"))) }
            val transport = OkHttpArtworkTransport(OkHttpClient()) { CollectionCredentials(authority, "fixture-token") }
            assertFalse(transport.candidates(authority, ArtworkSlot.Poster, "Cold QA") is ApiResult.Success)
            assertEquals(1, server.requestCount); assertEquals(0, other.requestCount)
        } }
    }
}
