package com.ferrex.android.core.search

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.*
import org.junit.Test

class ConnectionsTest {
    private val user = "00000000-0000-4000-8000-000000000001"
    private val library = "00000000-0000-4000-8000-000000000002"
    private val episode = "00000000-0000-4000-8000-000000000004"
    private val series = "00000000-0000-4000-8000-000000000005"
    private val season = "00000000-0000-4000-8000-000000000006"
    private val title = "00000000-0000-4000-8000-000000000008"
    private val example = """
    {"status":"success","data":{
        "title":"Two collaborators","detail":"Shared work","actions":[{
            "label":"Choose","request":{"source":{"person":42},"view":"choose","filters":{"first_role":"Director"},
            "omit":[{"work":{"Movie":"$title"}}],"page":2}
        }],
        "groups":[{"kind":"shared","title":"Episodes","detail":"Credited together",
            "items":[{"title":"The Return","subtitle":"S2 E1","reasons":["Director and guest"],
                "open":{"media_id":{"Episode":"$episode"},"library_id":"$library","series_id":"$series","season_id":"$season","poster_iid":null},
                "actions":[]}],"actions":[],"interest":null}],
        "coverage":{"movies":20,"movies_with_credits":15,"episodes":10,"episodes_with_credits":10,
            "episodes_with_guests":5,"series":1,"series_with_credits":1},
        "authority":{"account_id":"$user","server_id":"SERVER","policy_revision":1,"corpus_revision":1}
    }}
    """.trimIndent()

    private fun reader(origin: String) = ConnectionReader(OkHttpMediaSearchTransport(
        OkHttpClient(), ServerConfig().apply { setUrl(origin) },
        captureReview = { DiscoveryReviewCredentials("fixture") { true } },
    ))

    @Test fun aSharedEpisodeOpensItsOwnParentAndOnlyFollowWrites() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/gateway/").toString()
            val scope = verifiedTestScope(origin, user, listOf(library))
            val expected = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
            val reader = reader(origin)
            val route = MediaRouteArgs(BrowseMediaType.Movie, title, library, BrowseSourceSurface.LibraryGrid)
            val root = connectionOrigin(route, null)!!
            server.enqueue(MockResponse().setBody(example.replace("SERVER", expected.server)))
            val page = checkNotNull(reader.page(scope, root))
            val sent = server.takeRequest()
            assertEquals("/gateway/api/v1/discovery/connections", sent.path)
            assertEquals("Bearer fixture", sent.getHeader("Authorization"))
            assertEquals("POST", sent.method)
            val body = Json.parseToJsonElement(sent.body.readUtf8()).jsonObject
            assertEquals(JsonPrimitive(title), body["source"]!!.jsonObject["work"]!!.jsonObject["Movie"])
            assertEquals(Json.encodeToJsonElement(expected), body["expected"])
            val selected = page.groups.single().items.single().open!!.route()!!
            assertEquals(BrowseMediaType.Episode, selected.mediaType)
            assertEquals(episode, selected.mediaId)
            assertEquals(series, selected.seriesId)
            assertEquals(season, selected.selectedSeasonId)
            val choice = page.actions.single().request
            val query = connectionSearch(choice, "  Éva  ")
            assertEquals(choice["filters"], query["filters"])
            assertEquals(choice["omit"], query["omit"])
            assertEquals(JsonPrimitive("Éva"), query["text"])
            assertEquals(JsonPrimitive(0), query["page"])
            val trail = ConnectionTrail(root).advance(choice, 92).advance(query, 5)
            assertEquals(ConnectionStep(choice, 5), trail.back()!!.current)
            assertEquals(ConnectionStep(root, 92), trail.back()!!.back()!!.current)
            assertEquals(1, server.requestCount)

            val change = ConnectionInterest("cast:9", true, expected)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${Json.encodeToString(change)}}"""))
            assertTrue(reader.change(scope, change))
            assertEquals("/gateway/api/v1/discovery/interests", server.takeRequest().path)
            verifiedTestScope(origin, user, emptyList())
            assertFalse(reader.change(scope, change.copy(follow = false)))
            assertEquals(2, server.requestCount)
        }
    }

    @Test fun onlyThePhoneDetailReadRequestsVerifiedRelatedTitles() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/gateway/").toString()
            val scope = verifiedTestScope(origin, user, listOf(library))
            val grant = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
            val reader = reader(origin)
            val root = connectionOrigin(MediaRouteArgs(BrowseMediaType.Movie, title, library, BrowseSourceSurface.HomeShelf), null)!!
            val success = example.replace("SERVER", grant.server)
            val action = JsonObject(root + ("topic" to JsonPrimitive("cast:13")))
            fun response(inLibrary: String) = success.replace("\"groups\":", """
                "related":[{"title":"Local series","subtitle":"Series · 2018",
                    "open":{"media_id":{"Series":"$series"},"library_id":"$inLibrary"},
                    "reason":{"label":"Cast in both · Willem Dafoe","request":$action}}],
                "groups":
            """)
            server.enqueue(MockResponse().setBody(response(library)))
            val film = checkNotNull(reader.page(scope, root, related = true)).related.single()
            assertEquals("/gateway/api/v1/discovery/connections?related=true", server.takeRequest().path)
            assertEquals(action, film.reason?.request)
            assertEquals(series, film.open.route()?.seriesId)
            assertEquals("Local series", film.title)
            // An older server can return its ordinary credits with no optional row.
            server.enqueue(MockResponse().setBody(success))
            assertTrue(checkNotNull(reader.page(scope, root, related = true)).related.isEmpty())
            // A mismatched card rejects the whole reply. Only the connection
            // lifecycle can change the active grant after the stale report.
            server.enqueue(MockResponse().setBody(response(season)))
            val reports = mutableListOf<Long>()
            val previous = ContentAccessAuthority.onStale
            ContentAccessAuthority.onStale = { reports += it }
            try {
                assertNull(reader.page(scope, root, related = true))
            } finally {
                ContentAccessAuthority.onStale = previous
            }
            assertEquals(listOf(scope.authorizationEpoch), reports)
            assertTrue(ContentAccessAuthority.isCurrent(scope))
            assertEquals(3, server.requestCount)
        }
    }

    @Test fun aboutUsesTheSelectedPersonAndCurrentGrantAcrossBothReads() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/gateway/").toString()
            val scope = verifiedTestScope(origin, user, listOf(library))
            val expected = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
            val reader = reader(origin)
            val root = buildJsonObject { putJsonObject("source") { put("person", 42) } }
            val query = """{"source":{"person":42},"view":"profile","page":0}"""
            fun answer(fields: String) {
                server.enqueue(MockResponse().setBody(example.replace("SERVER", expected.server)
                    .replace("\"title\":\"Two collaborators\"",
                        """"title":"Ari Shore","profile":{"title_count":1,$fields}""")))
            }
            answer(""""id":42,"biography":null,"about":$query""")
            val preview = checkNotNull(reader.page(scope, root)?.profile)
            assertNull(preview.biography)
            assertEquals(1, server.requestCount)
            server.takeRequest()
            val action = checkNotNull(preview.about)
            answer(""""id":42,"age":47,"died":"April 15, 2008","biography":"From this server","about":null""")
            val full = checkNotNull(reader.page(scope, action)?.profile)
            assertEquals("From this server", full.biography)
            assertEquals(47, full.age)
            assertNull(full.about)
            val sent = server.takeRequest()
            assertEquals("/gateway/api/v1/discovery/connections", sent.path)
            val body = Json.parseToJsonElement(sent.body.readUtf8()).jsonObject
            assertEquals(JsonObject(action + ("expected" to Json.encodeToJsonElement(expected))), body)
            // A shared display name does not make the other person's biography valid.
            answer(""""id":17,"biography":"Wrong profile","about":null""")
            assertNull(reader.page(scope, action))
            answer(""""id":42,"about":${query.replace("42", "17")}""")
            assertNull(reader.page(scope, root))
            assertTrue(ContentAccessAuthority.isCurrent(scope))
        }
    }

    @Test fun restrictedResultsAndMalformedRoutesNeverReachTheViewer() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/").toString()
            val scope = verifiedTestScope(origin, user, listOf(library))
            val expected = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
            val success = example.replace("SERVER", expected.server)
            val reader = reader(origin)
            val root = connectionOrigin(null, title)!!
            for (invalid in listOf(success.replace(user, "00000000-0000-4000-8000-000000000099"),
                success.replace(library, "00000000-0000-4000-8000-000000000012"),
                success.replace(season, "missing-season"),
                success.replace("\"policy_revision\":1", "\"policy_revision\":3"))) {
                server.enqueue(MockResponse().setBody(invalid))
                assertNull(reader.page(scope, root))
            }
            assertEquals(4, server.requestCount)
        }
    }

    @Test fun evenValidRepliesAreRetiredOnAnAccountSwitchInFlight() = runTest {
        MockWebServer().use { server ->
            server.start()
            val origin = server.url("/").toString()
            val scope = verifiedTestScope(origin, user, listOf(library))
            val expected = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    verifiedTestScope(origin, "00000000-0000-4000-8000-000000000099", listOf(library))
                    return MockResponse().setBody(example.replace("SERVER", expected.server))
                }
            }
            assertNull(reader(origin).page(scope, connectionOrigin(null, title)!!))
            assertEquals(1, server.requestCount)
        }
    }
}
