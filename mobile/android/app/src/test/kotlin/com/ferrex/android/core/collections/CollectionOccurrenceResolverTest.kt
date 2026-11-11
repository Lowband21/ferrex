package com.ferrex.android.core.collections

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.DetailRouteContracts
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.library.toUuidString
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import java.time.Instant

class CollectionOccurrenceResolverTest {
    private val user = "10000000-0000-4000-8000-000000000001"
    private val library = "20000000-0000-4000-8000-000000000001"
    private val movie = "30000000-0000-4000-8000-000000000001"
    private val file = "40000000-0000-4000-8000-000000000001"
    @After fun revoke() { ContentAccessAuthority.lapse() }

    private fun admit(server: MockWebServer): CollectionAuthority {
        val url = server.url("/").toString().trimEnd('/')
        ContentAccessAuthority.beginSession(url, user)
        ContentAccessAuthority.observe(url, user, ContentAccessSnapshot(user, "50000000-0000-4000-8000-000000000001", 1, 1,
            listOf(library), Instant.now().minusSeconds(1).toString(), Instant.now().plusSeconds(300).toString()))
        return requireNotNull(CollectionAuthority.fromVerifiedSession(url, user, "session-a"))
    }
    private fun reply(request: RecordedRequest, owner: String? = library, mismatch: Boolean = false): MockResponse {
        val wire = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
        val response = buildJsonObject {
            put("schema_version", 1); put("request_id", wire.getValue("request_id"))
            put("authority", if (mismatch) buildJsonObject {} else wire.getValue("expected"))
            putJsonArray("items") { add(buildJsonObject {
                put("media_id", wire.getValue("media_ids").jsonArray.single())
                put("library_id", owner?.let(::JsonPrimitive) ?: JsonNull)
                put("reference", if(owner == null) JsonNull else buildJsonObject { putJsonObject("Movie") {
                    put("id", movie); put("library_id", owner); put("title", "Cold available movie"); put("tmdb_id", 10)
                    putJsonObject("details") { put("overview", "Actual source overview"); put("release_date", "2024-01-01"); put("runtime", 90) }
                    putJsonObject("file") { put("id", file); put("filename", "actual.mkv"); put("library_id", owner); putJsonObject("media_id") { put("Movie", movie) } }
                } })
            }) }
        }
        return MockResponse().setHeader("Content-Type", "application/json").setBody(buildJsonObject { put("status", "success"); put("data", response) }.toString())
    }

    @Test fun coldClickedIdentityResolvesActualOwnerFileAndPlaybackWithoutCatalogFetch() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) = reply(request) }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            val result = resolver.resolve(authority, CollectionMediaId("movie", movie)) as ApiResult.Success
            val detail = result.data as DetailLoadResult.Movie
            assertEquals(library, detail.route.libraryId); assertEquals(file, detail.detail.fileId)
            assertEquals("Actual source overview", detail.detail.overview)
            assertNotNull(DetailRouteContracts.continuePlayback(detail, WatchRepositoryState()))
            val request = server.takeRequest()
            assertEquals("/api/v1/media/references:resolve", request.path)
            assertEquals(1, server.requestCount)
        }
    }

    @Test fun unavailableAndWrongAuthorityAreNotPublishedAsExecutableDetails() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            var unavailable = true
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) =
                if(unavailable) reply(request, owner = null) else reply(request, mismatch = true) }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            val missing = resolver.resolve(authority, CollectionMediaId("movie", movie))
            assertEquals(404, (missing as ApiResult.HttpError).code)
            unavailable = false
            assertTrue(resolver.resolve(authority, CollectionMediaId("movie", movie)) is ApiResult.ParseError)
        }
    }

    @Test fun episodeAndSeasonUseOnlyReferenceOwnedParentBundleAndKeepReadFailureRetryable() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            val parent = "60000000-0000-4000-8000-000000000001"
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if(request.path == "/api/v1/media/references:resolve") {
                    val wire = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
                    val mediaId = wire.getValue("media_ids").jsonArray.single().jsonObject
                    val variant = mediaId.keys.single()
                    return MockResponse().setBody(buildJsonObject { putJsonObject("data") {
                        put("schema_version", 1); put("request_id", wire.getValue("request_id")); put("authority", wire.getValue("expected"))
                        putJsonArray("items") { add(buildJsonObject { put("media_id", mediaId); put("library_id", library); putJsonObject("reference") { putJsonObject(variant) {
                            put("id", movie); put("library_id", library); put("series_id", parent)
                        } } }) }
                    } }.toString())
                }
                assertEquals("/api/v1/libraries/$library/series-bundles:fetch", request.path)
                val batch = ferrex.library.SeriesBundleFetchRequest.getRootAsSeriesBundleFetchRequest(java.nio.ByteBuffer.wrap(request.body.readByteArray()))
                assertEquals(1, batch.seriesIdsLength)
                assertEquals(parent, batch.seriesIds(0)?.toUuidString())
                return MockResponse().setResponseCode(503)
            } }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            listOf("episode", "season").forEach { kind ->
                assertEquals(503, (resolver.resolve(authority, CollectionMediaId(kind, movie)) as ApiResult.HttpError).code)
            }
            assertEquals(4, server.requestCount)
        }
    }

    @Test fun sameAccountReplacementSessionDuringReadCannotPublishOldResult() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            var active = authority
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                active = authority.copy(sessionKey = "session-b")
                return reply(request)
            } }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(active, "test-only") })
            assertEquals(401, (resolver.resolve(authority, CollectionMediaId("movie", movie)) as ApiResult.HttpError).code)
        }
    }
}
