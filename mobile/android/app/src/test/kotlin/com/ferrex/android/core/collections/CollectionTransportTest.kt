package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Test

class CollectionTransportTest {
    private val movie = CollectionMediaId("movie", "636f6c6c-7361-7000-8000-000000000001")
    private fun page(items: String, total: Int, revision: Long, next: String? = null) = """{"status":"success","data":{"collection_id":"collection","items":[$items],"page":{"limit":250,"total":$total,"next_cursor":${next?.let { "\"$it\"" } ?: "null"}},"version":{"revision":$revision}}}"""
    private fun member(id: CollectionMediaId, availability: String = "available") = """{"item_key":"${id.itemKey}","media_id":{"${id.kind.replaceFirstChar { it.uppercase() }}":"${id.id}"},"title":"Work","position":0,"availability":{"status":"$availability"}}"""
    /** Save eligibility (manual, owned, live, admitted) is decided by the shared controller, not the transport. */
    @Test fun browseDirectoryIncludesDiscoveryAndSharedCollectionsAndSaveListingAsksForManualKind() = runTest {
        MockWebServer().use { server ->
            val summaries = listOf(
                CollectionSummary(CollectionIdentity("manual"), "Keep", "manual", CollectionOwner("user", "user"), CollectionVersion(1)),
                CollectionSummary(CollectionIdentity("discovery"), "Saved discovery", "discovery", CollectionOwner("user", "user"), CollectionVersion(1)),
                CollectionSummary(CollectionIdentity("shared"), "Shared", "manual", CollectionOwner("user", "other"), CollectionVersion(1)),
            )
            val json = kotlinx.serialization.json.Json
            val envelope = com.ferrex.android.core.api.ApiEnvelope(data = CollectionsPage(summaries, CollectionPage(total = 3, limit = 250)))
            val body = json.encodeToString(com.ferrex.android.core.api.ApiEnvelope.serializer(CollectionsPage.serializer()), envelope)
            server.enqueue(MockResponse().setBody(body)); server.enqueue(MockResponse().setBody(body))
            server.enqueue(MockResponse().setBody(page(member(movie), 1, 1)))
            server.start()
            val authority = CollectionAuthority(server.url("/").toString(), "user", "session")
            val transport = OkHttpCollectionTransport(OkHttpClient(), { CollectionCredentials(authority, "fixture") })
            assertEquals(listOf("manual", "discovery", "shared"), (transport.directory(authority) as ApiResult.Success).data.map { it.identity.id })
            assertFalse(server.takeRequest().path!!.contains("kind="))
            assertEquals(listOf("manual", "discovery", "shared"), (transport.destinations(authority) as ApiResult.Success).data.map { it.identity.id })
            assertTrue(server.takeRequest().path!!.contains("kind=manual"))
            assertTrue(transport.browseSnapshot(authority, "collection") is ApiResult.Success)
            assertTrue(server.takeRequest().path!!.contains("mode=normal"))
        }
    }

    @Test fun canonicalTypedAddAndRevisionFencedRemoveUseActualDeployedRoutes() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setBody("""{"data":{"collection_id":"collection","results":[{"item_key":"${movie.itemKey}","status":"added"}],"version":{"revision":2}}}"""))
            server.enqueue(MockResponse().setBody("""{"data":{"collection_id":"collection","removed_item_keys":["${movie.itemKey}"],"missing_item_keys":[],"version":{"revision":3}}}"""))
            server.start()
            val authority = CollectionAuthority(server.url("/").toString(), "user", "session")
            val transport = OkHttpCollectionTransport(OkHttpClient.Builder().retryOnConnectionFailure(false).build(), { CollectionCredentials(authority, "isolated-fixture-token") })
            assertTrue(transport.add(authority, "collection", CollectionAddRequest(listOf(CollectionAddItem(movie)), expectedRevision = 1)) is ApiResult.Success)
            val add = server.takeRequest()
            assertEquals("POST", add.method); assertEquals("/api/v1/collections/collection/items:manual-add", add.path)
            assertTrue(add.body.readUtf8().contains("\"media_id\":{\"Movie\":\"${movie.id}\"}"))
            assertEquals("Bearer isolated-fixture-token", add.getHeader("Authorization"))
            assertTrue(transport.remove(authority, "collection", CollectionRemoveRequest(listOf(movie.itemKey), 2)) is ApiResult.Success)
            val remove = server.takeRequest(); assertEquals("/api/v1/collections/collection/items:manual-remove", remove.path)
            assertTrue(remove.body.readUtf8().contains("\"expected_revision\":2"))
        }
    }
    @Test fun editPaginationRetainsUnavailableAndRevisionChangeCannotEstablishAbsence() = runTest {
        MockWebServer().use { server ->
            val series = CollectionMediaId("series", "636f6c6c-7361-7000-8000-000000000002")
            server.enqueue(MockResponse().setBody(page(member(movie, "missing"), 2, 3, "1")))
            server.enqueue(MockResponse().setBody(page(member(series), 2, 3)))
            server.enqueue(MockResponse().setBody(page(member(movie), 2, 3, "1")))
            server.enqueue(MockResponse().setBody(page(member(series), 2, 4)))
            server.start()
            val authority = CollectionAuthority(server.url("/").toString(), "user", "session")
            val transport = OkHttpCollectionTransport(OkHttpClient(), { CollectionCredentials(authority, "fixture") })
            val result = transport.snapshot(authority, "collection") as ApiResult.Success
            assertEquals(listOf(movie, series), result.data.members.map { it.mediaId })
            assertEquals("missing", result.data.members.first().availability.status)
            assertTrue(server.takeRequest().path!!.contains("mode=edit"))
            assertTrue(server.takeRequest().path!!.contains("cursor=1"))
            assertTrue(transport.snapshot(authority, "collection") is ApiResult.ParseError)
        }
    }
    @Test fun deletedCollectionReads404FromAnyPage() = runTest {
        // D24: a 404 settles the save as Gone in Rust, so it must reach the controller as Http(404).
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(404))
            server.enqueue(MockResponse().setBody(page(member(movie), 2, 3, "1")))
            server.enqueue(MockResponse().setResponseCode(404))
            server.start()
            val authority = CollectionAuthority(server.url("/").toString(), "user", "session")
            val transport = OkHttpCollectionTransport(OkHttpClient(), { CollectionCredentials(authority, "fixture") })
            assertEquals(404, (transport.snapshot(authority, "collection") as ApiResult.HttpError).code)
            assertEquals(404, (transport.snapshot(authority, "collection") as ApiResult.HttpError).code)
            assertEquals(3, server.requestCount)
        }
    }
    @Test fun partialTerminalPageAndDuplicateMembersNeverBecomeCompleteSnapshot() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setBody(page(member(movie), 2, 1)))
            server.enqueue(MockResponse().setBody(page("${member(movie)},${member(movie)}", 2, 1)))
            server.start()
            val authority = CollectionAuthority(server.url("/").toString(), "user", "session")
            val transport = OkHttpCollectionTransport(OkHttpClient(), { CollectionCredentials(authority, "fixture") })
            assertTrue(transport.snapshot(authority, "collection") is ApiResult.ParseError)
            assertTrue(transport.snapshot(authority, "collection") is ApiResult.ParseError)
        }
    }
    @Test fun sessionSwapStartsNoRequestAndResponseLossDoesNotAutomaticallyReplayPost() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)); server.start()
            val authority = CollectionAuthority(server.url("/").toString(), "user", "session")
            var current = authority.copy(sessionKey = "new-session")
            val transport = OkHttpCollectionTransport(OkHttpClient.Builder().retryOnConnectionFailure(false).build(), { CollectionCredentials(current, "fixture") })
            val request = CollectionAddRequest(listOf(CollectionAddItem(movie)), expectedRevision = 1)
            assertTrue(transport.add(authority, "collection", request) is ApiResult.HttpError)
            assertEquals(0, server.requestCount)
            current = authority
            assertTrue(transport.add(authority, "collection", request) is ApiResult.NetworkError)
            assertEquals(1, server.requestCount)
        }
    }
}
