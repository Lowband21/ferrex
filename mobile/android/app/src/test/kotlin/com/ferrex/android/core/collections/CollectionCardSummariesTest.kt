package com.ferrex.android.core.collections

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.seriesFixtureBundle
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.detail.DetailLoadResult
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import java.time.Instant

class CollectionCardSummariesTest {
    private val account = "10000000-0000-4000-8000-000000000001"
    private val serverId = "20000000-0000-4000-8000-000000000001"
    private val library = "30000000-0000-4000-8000-000000000001"
    private val archer = CollectionMediaId("series", "01a114a1-6458-7361-9bf8-cca6962715b2")
    private val goodPlace = CollectionMediaId("series", "01a114a6-39c2-7210-9325-c1d84c7e0a33")
    @After fun revoke() { ContentAccessAuthority.lapse() }
    private fun admit(server: MockWebServer): CollectionAuthority {
        val origin = server.url("/").toString().trimEnd('/')
        ContentAccessAuthority.beginSession(origin, account)
        ContentAccessAuthority.observe(origin, account, ContentAccessSnapshot(account, serverId, 1, 1, listOf(library),
            Instant.now().minusSeconds(1).toString(), Instant.now().plusSeconds(300).toString()))
        return requireNotNull(CollectionAuthority.fromVerifiedSession(origin, account, "session"))
    }
    private fun cards(request: RecordedRequest, owner: String = library, synopsis: String = "Retained source synopsis"): MockResponse {
        val wire = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
        return MockResponse().setBody(buildJsonObject { put("status", "success"); putJsonObject("data") {
            put("schema_version", 1); put("request_id", wire.getValue("request_id"))
            putJsonObject("stamp") { put("account_id", account); put("server_id", serverId); put("policy_revision", 1); put("corpus_revision", 1); put("catalog_sequence", 1); put("watch_sequence", 0) }
            putJsonArray("items") { wire.getValue("media_ids").jsonArray.forEachIndexed { index, id -> add(buildJsonObject {
                put("media_id", id); put("library_id", owner); putJsonObject("summary") {
                    put("title", if (index == 0) "Archer" else "The Good Place"); put("year", 2016); put("synopsis", synopsis)
                    put("poster_iid", "40000000-0000-4000-8000-00000000000${index + 1}")
                    put("backdrop_iid", "50000000-0000-4000-8000-00000000000${index + 1}")
                }
            }) } }
        } }.toString())
    }
    @Test fun coldCollectionGetsBoundedArtworkAndSynopsesBeforeAnyExplicitDetailBundleRead() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            val paths = mutableListOf<String>()
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                paths += request.path!!
                return when (request.path) {
                    "/api/v1/libraries/indices/capabilities" -> MockResponse().setBody("""{"data":{"schema_version":1,"card_summaries_v1":true}}""")
                    "/api/v1/media/cards:resolve" -> cards(request)
                    "/api/v1/media/references:resolve" -> {
                        val wire = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
                        MockResponse().setBody(buildJsonObject { putJsonObject("data") {
                            put("schema_version", 1); put("request_id", wire.getValue("request_id")); put("authority", wire.getValue("expected"))
                            putJsonArray("items") { add(buildJsonObject {
                                put("media_id", wire.getValue("media_ids").jsonArray.single()); put("library_id", library)
                                putJsonObject("reference") { putJsonObject("Series") { put("id", goodPlace.id); put("library_id", library) } }
                            }) }
                        } }.toString())
                    }
                    "/api/v1/libraries/$library/series-bundles:fetch" -> MockResponse().setBody(okio.Buffer().write(seriesFixtureBundle(library, listOf(goodPlace.id))))
                    else -> MockResponse().setResponseCode(500)
                }
            } }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            val summaries = (resolver.resolveCards(authority, listOf(archer, goodPlace)) as ApiResult.Success).data
            assertEquals(listOf(archer, goodPlace), summaries.map { it.media_id })
            assertNotEquals(summaries[0].card(null)!!.imageKey, summaries[1].card(null)!!.imageKey)
            assertEquals("Retained source synopsis", summaries[1].presentation()!!.synopsis)
            assertEquals(listOf("/api/v1/libraries/indices/capabilities", "/api/v1/media/cards:resolve"), paths)
            val detail = (resolver.resolve(authority, goodPlace) as ApiResult.Success).data as DetailLoadResult.Series
            assertEquals(goodPlace.id, detail.detail.series.id)
            assertEquals(library, detail.detail.series.libraryId)
            assertEquals("Canonical series overview", detail.detail.series.overview)
            assertEquals(4, paths.size)
            assertTrue(paths.last().endsWith("series-bundles:fetch"))
        }
    }
    @Test fun sameAuthorityLeaseRenewalDuringSummaryReadKeepsTheResponseAdmissible() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            val before = ContentAccessAuthority.snapshot(authority.serverUrl, account)!!
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (request.method == "GET") return MockResponse().setBody("""{"data":{"schema_version":1,"card_summaries_v1":true}}""")
                assertTrue(ContentAccessAuthority.observe(authority.serverUrl, account, before.copy(
                    verifiedAt = Instant.now().toString(), expiresAt = Instant.now().plusSeconds(600).toString())))
                assertEquals(authority.contentAccessEpoch, ContentAccessAuthority.state.value.epoch)
                return cards(request)
            } }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            assertTrue(resolver.resolveCards(authority, listOf(goodPlace)) is ApiResult.Success)
            assertNotEquals(before, ContentAccessAuthority.snapshot(authority.serverUrl, account))
        }
    }
    @Test fun replacementSessionDuringSummaryReadRejectsTheLateCards() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            var active = authority
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (request.method == "GET") return MockResponse().setBody("""{"data":{"schema_version":1,"card_summaries_v1":true}}""")
                active = authority.copy(sessionKey = "replacement")
                return cards(request)
            } }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(active, "test-only") })
            assertFalse(resolver.resolveCards(authority, listOf(goodPlace)) is ApiResult.Success)
            assertEquals(2, server.requestCount)
        }
    }
    @Test fun excessiveRequestsAndForeignOrOversizeSummariesCannotBeAdmitted() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val authority = admit(server)
            var badOwner = true
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) =
                if (request.method == "GET") MockResponse().setBody("""{"data":{"schema_version":1,"card_summaries_v1":true}}""")
                else cards(request, if (badOwner) serverId else library, if (badOwner) "synopsis" else "x".repeat(201)) }
            val resolver = OkHttpCollectionOccurrenceResolver(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            assertTrue(resolver.resolveCards(authority, List(51) { archer }) is ApiResult.ParseError)
            assertEquals(0, server.requestCount)
            assertTrue(resolver.resolveCards(authority, listOf(archer)) is ApiResult.ParseError)
            badOwner = false
            assertTrue(resolver.resolveCards(authority, listOf(archer)) is ApiResult.ParseError)
            ContentAccessAuthority.lapse()
            val reads = server.requestCount
            assertTrue(resolver.resolveCards(authority, listOf(goodPlace)) is ApiResult.HttpError)
            assertEquals(reads, server.requestCount)
        }
    }
}
