package com.ferrex.android.core.browse

import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

private fun indexEnvelope(data: LibraryCatalogResponse) = MockResponse().setBody(indexBody(data).decodeToString())
private fun indexEnvelope(data: LibraryIndexCapabilitiesWire) = MockResponse().setBody(indexBody(data).decodeToString())
/** The server's preparing answer, exactly (client-core reads Preparing from nothing less). */
private const val PREPARING = "{\"error\":{\"code\":\"catalog_index_preparing\",\"message\":\"catalog_index_preparing\",\"retry_after_seconds\":1,\"status\":409}}"

class LibraryScopedIndexTransportTest {
    @Test fun negotiatedReadUsesScopedJsonAndCapturedBearerWithNoLegacyPositionRequest() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/libraries/indices/capabilities" -> indexEnvelope(LibraryIndexCapabilitiesWire())
                    "/api/v1/libraries/indices/all" -> {
                        val query = indexJson.parseToJsonElement(request.body.clone().readUtf8()).jsonObject
                        indexEnvelope(indexResponse(binding, query, listOf(4)))
                    }
                    else -> MockResponse().setResponseCode(500)
                }
            }
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { true } }
            val result = LibraryIndexController(transport).load(binding, index039Library(), MovieSortMode.RatingDesc, MovieFilterMode.HighRated, null)
            assertEquals(listOf(indexMovie(4)), (result as LibraryIndexResult.Success).value.cards.map { it.route.mediaId })
            val capability = server.takeRequest(); val read = server.takeRequest()
            assertEquals("GET", capability.method); assertEquals("/api/v1/libraries/indices/capabilities", capability.path)
            assertEquals("POST", read.method); assertEquals("/api/v1/libraries/indices/all", read.path)
            assertEquals("Bearer captured", read.getHeader("Authorization"))
            val body = indexJson.parseToJsonElement(read.body.readUtf8()).jsonObject
            assertEquals(INDEX039_LIBRARY, body.getValue("library_id").jsonPrimitive.content)
            assertEquals(ScalarRange(70, 100), indexJson.decodeFromJsonElement<MovieFilterIndicesRequest>(body.getValue("filters")).rating_range)
            assertEquals(2, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun oldServer404OrMissingFlagCannotFallBackToLegacyPositions() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { true } }
            val owner = LibraryIndexController(transport)
            server.enqueue(MockResponse().setResponseCode(404).setBody("<html>old server</html>"))
            assertTrue(owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) is LibraryIndexResult.Unsupported)
            server.enqueue(indexEnvelope(LibraryIndexCapabilitiesWire(library_scoped_indices_v1 = false)))
            assertTrue(owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) is LibraryIndexResult.Unsupported)
            assertEquals(2, server.requestCount)
            repeat(2) { assertEquals("/api/v1/libraries/indices/capabilities", server.takeRequest().path) }
        } finally { server.shutdown() }
    }

    @Test fun advertisedReadErrorsRedirectsAndAuthenticationDoNotRetryOrChangeOrigin() = runBlocking {
        val server = MockWebServer(); val other = MockWebServer(); server.start(); other.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { true } }
            val request = scopedIndexRequest()
            for (status in listOf(401, 403, 404, 501, 307)) {
                server.enqueue(MockResponse().setResponseCode(status).setHeader("Location", other.url("/")))
                assertTrue(transport.read(binding, request) is LibraryIndexResult.Failure)
            }
            assertEquals(5, server.requestCount); assertEquals(0, other.requestCount)
        } finally { server.shutdown(); other.shutdown() }
    }

    @Test fun aReadIsSentAgainWhenTheConnectionOfTheLastOneHasDied() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { true } }
            repeat(3) {
                server.enqueue(indexEnvelope(LibraryIndexCapabilitiesWire()).setSocketPolicy(SocketPolicy.DISCONNECT_AT_END))
                assertTrue(transport.capabilities(binding) is LibraryIndexResult.Success)
                delay(50) // Until the end of the connection is here.
            }
        } finally { server.shutdown() }
    }

    @Test fun lateOldAccountCannotInstallAReadOrBorrowTheReplacementBearer() = runBlocking {
        val server = MockWebServer(); val other = MockWebServer(); server.start(); other.start()
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            val old = indexBinding(server.url("/").toString()); val current = AtomicReference(old)
            val transport = OkHttpLibraryIndexTransport { b -> if (current.get() != b) null else LibraryIndexCredentials("old") { current.get() == b } }
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    val query = indexJson.parseToJsonElement(request.body.readUtf8()).jsonObject
                    entered.countDown(); check(release.await(3, TimeUnit.SECONDS))
                    return indexEnvelope(indexResponse(old, query))
                }
            }
            val query = scopedIndexRequest()
            val pending = async(Dispatchers.Default) { transport.read(old, query) }
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            current.set(indexBinding(other.url("/").toString(), login = "new")); release.countDown()
            assertTrue(pending.await() is LibraryIndexResult.Failure)
            assertTrue(transport.read(old, query) is LibraryIndexResult.Failure)
            assertEquals(1, server.requestCount); assertEquals(0, other.requestCount)
            assertEquals("Bearer old", server.takeRequest().getHeader("Authorization"))
        } finally { release.countDown(); server.shutdown(); other.shutdown() }
    }

    @Test fun preparingRequiresTheExactErrorCodeMessageAndRetryHintWithoutAutomaticRetry() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { true } }
            val query = scopedIndexRequest()
            server.enqueue(MockResponse().setResponseCode(409).setHeader("Retry-After", "1").setBody(PREPARING))
            assertEquals(LibraryIndexResult.Preparing(1), transport.read(binding, query))
            for ((status, body, header) in listOf(Triple(403, PREPARING, "1"), Triple(409, PREPARING.replace("\"code\":\"catalog_index_preparing\"", "\"code\":\"authority_changed\""), "1"),
                Triple(409, PREPARING, "2"), Triple(409, PREPARING.replace("\"retry_after_seconds\":1", "\"retry_after_seconds\":2"), "1"))) {
                server.enqueue(MockResponse().setResponseCode(status).setHeader("Retry-After", header).setBody(body))
                assertTrue(transport.read(binding, query) is LibraryIndexResult.Failure)
            }
            assertEquals(5, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun malformedUtf8DuplicateKeysAndOversizedBodiesAreRejectedBeforeAdoption() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { true } }
            val query = scopedIndexRequest()
            val malformed = listOf(MockResponse().setBody(Buffer().write(byteArrayOf(0xc3.toByte(), 0x28))),
                MockResponse().setBody("{\"status\":\"success\",\"status\":\"success\",\"data\":{}}"),
                MockResponse().setBody("x").setHeader("Content-Length", LIBRARY_INDEX_MAX_BYTES + 1))
            for (response in malformed) {
                server.enqueue(response); assertTrue(transport.read(binding, query) is LibraryIndexResult.Failure)
            }
            assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun envelopeNeedsSuccessStatusAndTypedDataAndAuthorityAfterDecoding() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = indexBinding(server.url("/").toString())
            val current = java.util.concurrent.atomic.AtomicBoolean(true)
            val transport = OkHttpLibraryIndexTransport { LibraryIndexCredentials("captured") { current.get() } }
            val query = scopedIndexRequest()
            val data = indexJson.encodeToString(LibraryIndexCapabilitiesWire())
            for (body in listOf("{\"data\":$data}", "{\"status\":\"error\",\"data\":$data}", "{\"status\":null,\"data\":$data}",
                "{\"status\":{\"value\":\"success\"},\"data\":$data}", "{\"status\":\"success\"}", "{\"status\":\"success\",\"data\":null}",
                "{\"status\":\"success\",\"data\":{}}", "[\"success\"]", "")) {
                server.enqueue(MockResponse().setBody(body))
                assertTrue(body, transport.capabilities(binding) is LibraryIndexResult.Failure)
            }
            server.enqueue(MockResponse().setBody("{\"data\":$data,\"extra\":[1],\"status\":\"success\"}"))
            assertEquals(LibraryIndexResult.Success(indexCapabilities()), transport.capabilities(binding))
            server.enqueue(MockResponse().setBody("{\"status\":\"success\",\"data\":${indexJson.encodeToString(indexResponse(binding, query))}}"))
            assertEquals(LibraryIndexResult.Success(indexAdmitted(binding, query)), transport.read(binding, query))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    current.set(false) // Authority ends while the body is in flight.
                    return indexEnvelope(LibraryIndexCapabilitiesWire())
                }
            }
            assertEquals(LibraryIndexResult.Failure("Library index response belongs to expired authority"), transport.capabilities(binding))
        } finally { server.shutdown() }
    }
}
