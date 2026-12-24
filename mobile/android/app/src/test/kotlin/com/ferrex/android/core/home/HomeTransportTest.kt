package com.ferrex.android.core.home

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.navigation.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.Test
import org.junit.Assert.*
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

internal const val HOME_SERVER = "10000000-0000-0000-0000-000000000001"
internal const val HOME_ACCOUNT = "20000000-0000-0000-0000-000000000001"
internal const val HOME_COLLECTION = "30000000-0000-0000-0000-000000000001"
internal const val HOME_OPERATION = "40000000-0000-0000-0000-000000000001"
internal fun homeBinding(origin: String, session: String = "login", account: String = HOME_ACCOUNT) = HomeBinding(
    RouteRestoreBinding(RouteRestoreIdentity(origin.trimEnd('/'), account, session, HOME_SERVER), session, "grant", 1, setOf("library")), 1, 1)
internal fun homeRows() = listOf(
    HomeRow("continue_watching", HomeRowKind.ContinueWatching, "Continue", 0, true, false, HomeRowState.Empty, emptyList(), false, source = HomeSource.Operational),
    HomeRow("movies_up_to_90", HomeRowKind.Collection, "Short movies", 1, false, true, HomeRowState.Hidden, emptyList(), true, definition_revision = "rule-v1", source = HomeSource.Catalog("rule-v1")),
)
internal fun homeFixture(rows: List<HomeRow> = homeRows(), revision: Long = 0, enrollment: HomeEnrollment = HomeEnrollment.Pending) = HomeResponse(
    1, HOME_SERVER, HomeAuthority(1, 1), HomeCatalogStatus.Ready, "catalog-1", revision, HomeTaste(false, false), rows,
    HomeSuggestions(1, enrollment, listOf("movies_up_to_90")), HomeRowSources(1, 33, 16))
internal inline fun <reified T> homeResponse(data: T): MockResponse = MockResponse().setBody("{\"status\":\"success\",\"data\":" + homeJson.encodeToString(data) + "}")
internal fun homeLayoutCommand() = HomeCommand.layout(HomeLayoutRequest(mutation_id = HOME_OPERATION, expected_revision = 0, expected_catalog_revision = "catalog-1", rows = homeRows().map { it.preference() }, suggestion_action = HomeSuggestionAction.SaveChoices))
internal fun homeLayoutResult(operation: String = HOME_OPERATION, replay: Boolean = false, revision: Long = 1) = HomeLayoutResponse(
    1, revision, "catalog-1", homeRows().map { it.preference() }, HomeReceipt(operation, 1, "catalog-1"), replay, HomeEnrollment.Configured)

class HomeTransportTest {
    @Test fun sixOperationsUseTypedRustEnvelopesExactMethodsAndBodies() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val binding = homeBinding(server.url("/").toString())
            val transport = OkHttpHomeTransport({ HomeCredentials("frozen") { true } })
            server.enqueue(homeResponse(HomeCapabilitiesWire(1, HOME_SERVER, HomeServiceVersion(1))))
            server.enqueue(homeResponse(homeFixture()).setChunkedBody("""{"status":"success","data":${homeWire(homeFixture())}}""", 17))
            assertEquals(ApiResult.Success(HomeCapabilities(HOME_SERVER, LEGACY_READ)), transport.capabilities(binding))
            assertEquals(ApiResult.Success(homeFixture()), transport.read(binding, LEGACY_READ))
            val requests = listOf(homeLayoutCommand(), HomeCommand.copy("movies_up_to_90", HomeCopyRequest(request_id = HOME_OPERATION, expected_catalog_revision = "catalog-1", title = "Copy")),
                HomeCommand.attach(HomeAttachRequest(mutation_id = HOME_OPERATION, expected_revision = 0, expected_catalog_revision = "catalog-1", collection_id = HOME_COLLECTION,
                    rows = homeRows().map { it.preference() } + HomePreference(HomeCommand.collectionKey(HOME_COLLECTION), false, false, 2))),
                HomeCommand.detach(HomeDetachRequest(mutation_id = HOME_OPERATION, expected_revision = 0, expected_catalog_revision = "catalog-1", collection_id = HOME_COLLECTION)))
            server.enqueue(homeResponse(homeLayoutResult()))
            server.enqueue(homeResponse(HomeCopyResponse(1, HOME_OPERATION, HomeCopyOutcome.Unavailable)))
            server.enqueue(homeResponse(HomeSourceResponse(1, HOME_COLLECTION, false, homeLayoutResult())))
            server.enqueue(homeResponse(HomeSourceResponse(1, HOME_COLLECTION, false, homeLayoutResult())))
            requests.forEach { assertTrue(transport.mutate(binding, it) is ApiResult.Success) }
            val cap = server.takeRequest(); assertEquals("/api/v1/native-capabilities", cap.path); assertEquals("GET", cap.method)
            assertEquals("/api/v1/home?include_hidden=true&limit=20", server.takeRequest().path)
            requests.forEach { command ->
                val request = server.takeRequest(); assertEquals(command.method, request.method); assertEquals(command.endpoint, request.path)
                assertEquals(command.body, request.body.readUtf8()); assertEquals("Bearer frozen", request.getHeader("Authorization"))
            }
            assertFalse(HomeCommand.layout(HomeLayoutRequest(mutation_id = HOME_OPERATION, expected_revision = 0, expected_catalog_revision = "c", rows = emptyList())).body.contains("suggestion_action"))
        } finally { server.shutdown() }
    }
    /** client-core's fallbacks reach Android's Home types as its own decoder's did. */
    @Test fun unknownExtensionsDoNotInterpretPayloadAndIdentityStaysSeparate() {
        val item = HomeItem("series:$HOME_COLLECTION", com.ferrex.android.core.collections.CollectionMediaId("series", HOME_COLLECTION),
            HomeMediaType.Series, "Series", poster_iid = HOME_SERVER,
            playback = HomePlayback(HOME_OPERATION, HomeMediaType.Episode, HomePlaybackHint.NextEpisode))
        val rows = homeRows().mapIndexed { index, row -> if (index == 0) row.copy(state = HomeRowState.Ready, items = listOf(item)) else row }
        fun read(home: JsonObject) = decodeHomeAnswer(LEGACY_READ, 200, null, "{\"status\":\"success\",\"data\":$home}".encodeToByteArray())
        val raw = homeWire(homeFixture(rows))
        assertEquals(ApiResult.Success(homeFixture(rows)), read(raw))
        val future = JsonObject(raw + mapOf(
            "suggestions" to buildJsonObject { put("version", 99); putJsonObject("enrollment") { put("future", true) } },
            "row_sources" to buildJsonObject { put("version", 99) },
        ))
        val home = (read(future) as ApiResult.Success).data
        assertEquals(HomeSuggestions(99), home.suggestions); assertEquals(HomeRowSources(99), home.row_sources)
        val unknownSource = JsonObject(raw + ("rows" to JsonArray(raw.getValue("rows").jsonArray.mapIndexed { index, row ->
            if (index != 1) row else JsonObject(row.jsonObject + ("source" to buildJsonObject { put("kind", "future"); putJsonObject("definition_revision") {} }))
        })))
        assertEquals(HomeSource.Unsupported, (read(unknownSource) as ApiResult.Success).data.rows[1].source)
        // A collection row whose definition revision is past Android's Long: refused, as Android's decoder refused it.
        val evaluated = java.time.Instant.parse("2026-10-10T00:00:00Z").toEpochMilli()
        val collection = homeRows().mapIndexed { index, row -> if (index != 1) row else HomeRow(HomeCommand.collectionKey(HOME_COLLECTION),
            HomeRowKind.Collection, "Collection", 1, false, false, HomeRowState.Ready, emptyList(), false, collection_id = HOME_COLLECTION,
            source = HomeSource.Collection(HOME_COLLECTION, 3, evaluated, window_limit = 20)) }
        val readable = homeWire(homeFixture(collection))
        assertEquals(ApiResult.Success(homeFixture(collection)), read(readable))
        val unreadable = Json.parseToJsonElement(readable.toString().replace("\"definition_revision\":3", "\"definition_revision\":18446744073709551615")).jsonObject
        assertTrue(read(unreadable) is ApiResult.ParseError)
    }
    @Test fun capturedAuthorityFencesDispatchAndLateAuthCannotBecomeReplacementAuth() = runBlocking {
        val server = MockWebServer(); val other = MockWebServer(); server.start(); other.start()
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            val old = homeBinding(server.url("/").toString()); val current = AtomicReference(old)
            val transport = OkHttpHomeTransport({ b -> if (current.get() != b) null else HomeCredentials("old") { current.get() == b } })
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                entered.countDown(); check(release.await(3, TimeUnit.SECONDS)); return MockResponse().setResponseCode(401)
            } }
            val pending = async(Dispatchers.Default) { transport.read(old, LEGACY_READ) }
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            current.set(homeBinding(other.url("/").toString(), "new")); release.countDown()
            assertTrue(pending.await() is ApiResult.NetworkError)
            assertTrue(transport.mutate(old, homeLayoutCommand()) is ApiResult.NetworkError)
            assertEquals(1, server.requestCount); assertEquals(0, other.requestCount)
            assertEquals("Bearer old", server.takeRequest().getHeader("Authorization"))
        } finally { release.countDown(); server.shutdown(); other.shutdown() }
    }
    @Test fun redirectsLossAndAuthStatusesNeverRetry() = runBlocking {
        val server = MockWebServer(); val other = MockWebServer(); server.start(); other.start()
        try {
            val transport = OkHttpHomeTransport({ HomeCredentials("token") { true } }); val b = homeBinding(server.url("/").toString())
            for (status in listOf(401,403,307)) {
                server.enqueue(MockResponse().setResponseCode(status).setHeader("Location", other.url("/")))
                assertEquals(status, (transport.mutate(b, homeLayoutCommand()) as ApiResult.HttpError).code)
            }
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            assertTrue(transport.mutate(b, homeLayoutCommand()) is ApiResult.NetworkError)
            assertEquals(4, server.requestCount); assertEquals(0, other.requestCount)
        } finally { server.shutdown(); other.shutdown() }
    }
    @Test fun aReadIsSentAgainWhenTheConnectionOfTheLastOneHasDied() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val transport = OkHttpHomeTransport({ HomeCredentials("token") { true } }); val b = homeBinding(server.url("/").toString())
            repeat(3) {
                server.enqueue(homeResponse(homeFixture()).setSocketPolicy(SocketPolicy.DISCONNECT_AT_END))
                assertEquals(ApiResult.Success(homeFixture()), transport.read(b, LEGACY_READ))
                delay(50) // Until the end of the connection is here.
            }
        } finally { server.shutdown() }
    }
    @Test fun obsoleteReadRecapturesCurrentCredentialWithoutChangingScope() = runBlocking {
        val server = MockWebServer(); server.start()
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        val epoch = java.util.concurrent.atomic.AtomicInteger(1)
        try {
            val binding = homeBinding(server.url("/").toString())
            val transport = OkHttpHomeTransport({
                val captured = epoch.get(); HomeCredentials("epoch-$captured") { epoch.get() == captured }
            })
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (request.getHeader("Authorization") == "Bearer epoch-1") {
                    entered.countDown(); check(release.await(3, TimeUnit.SECONDS))
                }
                return homeResponse(homeFixture())
            } }
            val pending = async(Dispatchers.Default) { transport.read(binding, LEGACY_READ) }
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            epoch.incrementAndGet(); release.countDown()
            assertTrue(pending.await() is ApiResult.Success)
            assertEquals(2, server.requestCount)
            val requests = List(2) { server.takeRequest() }
            assertEquals(listOf("Bearer epoch-1", "Bearer epoch-2"), requests.map { it.getHeader("Authorization") })
            assertTrue(requests.all { it.method == "GET" && it.path == "/api/v1/home?include_hidden=true&limit=20" })
        } finally { release.countDown(); server.shutdown() }
    }
    @Test fun obsoleteMutationAcknowledgementNeverRetriesWithFreshCredentials() = runBlocking {
        val server = MockWebServer(); server.start()
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        val epoch = java.util.concurrent.atomic.AtomicInteger(1)
        try {
            val transport = OkHttpHomeTransport({
                val captured = epoch.get(); HomeCredentials("epoch-$captured") { epoch.get() == captured }
            })
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                entered.countDown(); check(release.await(3, TimeUnit.SECONDS)); return homeResponse(homeLayoutResult())
            } }
            val pending = async(Dispatchers.Default) { transport.mutate(homeBinding(server.url("/").toString()), homeLayoutCommand()) }
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            epoch.incrementAndGet(); release.countDown()
            assertTrue(pending.await() is ApiResult.NetworkError)
            assertEquals(1, server.requestCount); assertEquals("PUT", server.takeRequest().method)
        } finally { release.countDown(); server.shutdown() }
    }
    @Test fun repeatedCredentialChangesCannotLoopARead() = runBlocking {
        val server = MockWebServer(); server.start()
        val epoch = java.util.concurrent.atomic.AtomicInteger(1)
        try {
            val transport = OkHttpHomeTransport({
                val captured = epoch.get(); HomeCredentials("epoch-$captured") { epoch.get() == captured }
            })
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                epoch.incrementAndGet(); return homeResponse(homeFixture())
            } }
            assertTrue(transport.read(homeBinding(server.url("/").toString()), LEGACY_READ) is ApiResult.NetworkError)
            assertEquals(2, server.requestCount)
        } finally { server.shutdown() }
    }
    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun queuedIoCannotBorrowAReplacementCredentialEpoch() = runTest {
        val server = MockWebServer(); server.start()
        try {
            val epoch = java.util.concurrent.atomic.AtomicInteger(1)
            val transport = OkHttpHomeTransport({
                val captured = epoch.get(); HomeCredentials("epoch-$captured") { epoch.get() == captured }
            }, StandardTestDispatcher(testScheduler))
            val pending = async(start = CoroutineStart.UNDISPATCHED) { transport.mutate(homeBinding(server.url("/").toString()), homeLayoutCommand()) }
            epoch.incrementAndGet(); runCurrent()
            assertTrue(pending.await() is ApiResult.NetworkError); assertEquals(0, server.requestCount)
        } finally { server.shutdown() }
    }

}
