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
    HomeRow("continue_watching", HomeRowKind.ContinueWatching, "Continue", 0, true, false, HomeRowState.Empty, emptyList(), false, source = HomeSource.Operational()),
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
            server.enqueue(homeResponse(HomeCapabilities(1, HOME_SERVER, HomeServiceVersion(1))))
            server.enqueue(homeResponse(homeFixture()).setChunkedBody("""{"status":"success","data":${homeJson.encodeToString(homeFixture())}}""", 17))
            assertTrue(transport.capabilities(binding) is ApiResult.Success)
            assertTrue(transport.read(binding) is ApiResult.Success)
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
    @Test fun unknownExtensionsDoNotInterpretPayloadAndIdentityStaysSeparate() {
        val raw = homeJson.encodeToString(homeFixture())
            .replace("\"suggestions\":{\"version\":1", "\"suggestions\":{\"version\":99")
            .replace("\"enrollment\":\"pending\"", "\"enrollment\":{\"future\":true}")
            .replace("\"row_sources\":{\"version\":1", "\"row_sources\":{\"version\":99")
            .replace("\"max_rows\":33", "\"max_rows\":\"future\"")
        val home = homeJson.decodeFromString<HomeResponse>(raw)
        assertNull(home.suggestions!!.enrollment); assertEquals(0, home.row_sources!!.max_rows)
        val future = homeJson.decodeFromString<HomeResponse>(raw.replace("\"version\":99", "\"version\":4294967295"))
        assertEquals(4294967295L, future.suggestions!!.version); assertEquals(0, future.row_sources!!.max_rows)
        assertTrue(homeJson.decodeFromString<HomeSource>("""{"kind":"future","definition_revision":{}}""") is HomeSource.Unsupported)
        val item = homeJson.decodeFromString<HomeItem>("""{"id":"series:$HOME_COLLECTION","media_id":{"Series":"$HOME_COLLECTION"},"media_type":"series","title":"Series","poster_iid":"$HOME_SERVER","playback":{"target_media_id":"$HOME_OPERATION","target_media_type":"episode","hint":"next_episode"}}""")
        assertEquals(HOME_COLLECTION, item.media_id.id); assertEquals(HOME_OPERATION, item.playback!!.target_media_id)
        assertThrows(Exception::class.java) { homeJson.decodeFromString<HomeSource>("""{"kind":"collection","collection_id":"$HOME_COLLECTION","definition_revision":18446744073709551615,"evaluated_at":"now"}""") }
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
            val pending = async(Dispatchers.Default) { transport.read(old) }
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
            val pending = async(Dispatchers.Default) { transport.read(binding) }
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
            assertTrue(transport.read(homeBinding(server.url("/").toString())) is ApiResult.NetworkError)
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
