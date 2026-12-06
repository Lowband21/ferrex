package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.*
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class CollectionViewQueryReaderTest {
    private val secondLibrary = "660a93a4-1098-54e1-a98b-a2a34a4c19be"
    private val query = LibraryBrowseQuery()
    private val allOnly = indexCapabilities().copy(libraryReads = false)
    private fun collectionRequest(libraries: Set<String>, expected: LibraryIndexStamp? = null) =
        (LibraryCatalogRequest.forCollection(query, null, libraries, allOnly, expected) as LibraryIndexResult.Success).value
    private fun admits(request: LibraryCatalogRequest, answer: LibraryCatalogResponse) =
        decodeLibraryIndexAnswer(request, 200, null, indexBody(answer)) is LibraryIndexResult.Success
    /** The server's answer to an all-libraries request [requestId] of this binding: two movies and a series. */
    private fun mixed(binding: LibraryIndexBinding, requestId: String): LibraryCatalogResponse {
        val normalized = indexJson.parseToJsonElement("""{"expression":null,"search":null,"filters":{"media_type":null,"library_ids":["$INDEX039_LIBRARY","$secondLibrary"],"genres":[],"year_range":null,"rating_range":null,"resolution_range":null,"watch_status":null},"sort":{"primary":"title","order":"ascending","secondary":null}}""").jsonObject
        val items = listOf(LibraryCatalogEntry(CollectionMediaId("series", indexMovie(1)), secondLibrary),
            LibraryCatalogEntry(CollectionMediaId("movie", indexMovie(2)), INDEX039_LIBRARY),
            LibraryCatalogEntry(CollectionMediaId("movie", indexMovie(3)), secondLibrary))
        return LibraryCatalogResponse(1, requestId,
            LibraryIndexStamp(INDEX_ACCOUNT, INDEX_SERVER, binding.policy, binding.corpus, 4, 2), items,
            listOf(1, 2), listOf(0), LibraryPartitionCounts(LibraryPartitionCount(2, 2), LibraryPartitionCount(1, 1)), true,
            normalized, CollectionBrowseObservation(collectionCanonicalHash(normalized),
                CollectionAuthoringAuthority(INDEX_SERVER, binding.policy, binding.corpus),
                collectionCanonicalHash(indexJson.encodeToJsonElement(items.map { it.media_id })), 3))
    }
    private fun binding(origin: String = "http://server") = indexBinding(origin).let {
        it.copy(route = it.route.copy(permittedLibraries = setOf(secondLibrary, INDEX039_LIBRARY)))
    }

    @Test fun internalMixedCatalogIsSeparateFromScopedBrowseAndRejectsUntrustedScopePartitionsAndProof() {
        val binding = binding(); val request = collectionRequest(binding.route.permittedLibraries)
        val body = request.wire
        assertFalse(body.containsKey("library_id")); assertEquals(JsonNull, body.getValue("filters").jsonObject["media_type"])
        assertEquals(INDEX039_LIBRARY, scopedIndexRequest().wire["library_id"]?.jsonPrimitive?.content)
        val response = mixed(binding, request.requestId)
        assertTrue(admits(request, response))
        val scoped = scopedIndexRequest()
        assertFalse(admits(scoped, mixed(binding, scoped.requestId)))
        val invalid = listOf(response.copy(complete = false), response.copy(movies = listOf(0, 1)),
            response.copy(items = response.items + response.items.first()),
            response.copy(items = response.items.map { it.copy(library_id = INDEX_SERVER) }),
            response.copy(stamp = response.stamp.copy(policy_revision = 9)), response.copy(normalized_query = null),
            response.copy(observation = response.observation!!.copy(query_hash = "v1:wrong")),
            response.copy(observation = requireNotNull(response.observation).copy(ordered_membership_hash = "v1:wrong")))
        invalid.forEach { assertFalse(admits(request, it)) }
        val expecting = collectionRequest(binding.route.permittedLibraries, response.stamp.copy(catalog_sequence = 8))
        assertFalse(admits(expecting, mixed(binding, expecting.requestId)))
        val emptyBinding = binding.copy(route = binding.route.copy(permittedLibraries = emptySet()))
        val emptyRequest = collectionRequest(emptySet())
        val empty = mixed(emptyBinding, emptyRequest.requestId).copy(items = emptyList(), movies = emptyList(), series = emptyList(),
            counts = LibraryPartitionCounts(LibraryPartitionCount(0, 0), LibraryPartitionCount(0, 0)), normalized_query = null, observation = null)
        assertTrue(admits(emptyRequest, empty))
        assertFalse(admits(emptyRequest, empty.copy(normalized_query = response.normalized_query)))
        assertTrue(allOnly.supportsAllForCollection(query)); assertFalse(allOnly.supports(query))
    }

    @Test fun overlappingRealReadsKeepOnlyCurrentGenerationAndNeverInventLibraryOrRetryUnsupportedKinds() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val binding = binding(server.url("/").toString().trimEnd('/'))
            val current = AtomicBoolean(true); val posts = AtomicInteger(); val firstPost = CountDownLatch(1); val release = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(sent: RecordedRequest): MockResponse {
                    if (sent.method == "GET") return MockResponse().setBody(indexBody(LibraryIndexCapabilitiesWire(library_scoped_indices_v1 = false)).decodeToString())
                    val request = indexJson.parseToJsonElement(sent.body.clone().readUtf8()).jsonObject.getValue("request_id").jsonPrimitive.content
                    if (posts.incrementAndGet() == 1) { firstPost.countDown(); check(release.await(5, TimeUnit.SECONDS)) }
                    return MockResponse().setBody(indexBody(mixed(binding, request)).decodeToString())
                }
            }
            val transport = OkHttpLibraryIndexTransport { captured ->
                if (captured == binding) LibraryIndexCredentials("fixture") { current.get() } else null
            }
            val reader: CollectionViewQueryReader = LibraryIndexController(transport)
            val older = async(Dispatchers.Default) { reader.read(binding, query, null) }
            try {
                assertTrue(withContext(Dispatchers.IO) { firstPost.await(5, TimeUnit.SECONDS) })
                val newer = (reader.read(binding, query, null) as LibraryIndexResult.Success).value
                assertEquals(listOf("series", "movie", "movie"), newer.items.map { it.media_id.kind })
                assertTrue(reader.admitted(newer)); release.countDown()
                assertTrue(older.await() is LibraryIndexResult.Failure)
                // One capability negotiation serves both reads of the same binding; each read still posts.
                assertEquals(3, server.requestCount)
                repeat(3) {
                    val sent = requireNotNull(server.takeRequest(5, TimeUnit.SECONDS))
                    assertEquals("Bearer fixture", sent.getHeader("Authorization"))
                    if (sent.method == "POST") {
                        assertEquals("/api/v1/libraries/indices/all", sent.path)
                        assertFalse(indexJson.parseToJsonElement(sent.body.readUtf8()).jsonObject.containsKey("library_id"))
                    }
                }
                assertTrue(reader.read(binding, query, BrowseMediaType.Episode) is LibraryIndexResult.Unsupported)
                assertEquals(3, server.requestCount)
                current.set(false); assertFalse(reader.admitted(newer)); assertFalse(reader.isCurrent(binding))
            } finally { release.countDown() }
        }
    }
}
