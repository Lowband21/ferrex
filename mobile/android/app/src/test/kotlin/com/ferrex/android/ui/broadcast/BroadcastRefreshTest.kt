package com.ferrex.android.ui.broadcast

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.broadcast.BroadcastAccess
import com.ferrex.android.core.broadcast.BroadcastTransport
import com.ferrex.android.core.channels.ChannelCredentials
import com.ferrex.android.core.channels.channelBinding
import kotlinx.coroutines.job
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class BroadcastRefreshTest {
    private val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
        .bufferedReader().use { Json.parseToJsonElement(it.readText()).jsonObject }

    private fun response(name: String): MockResponse {
        val data = buildJsonObject { put("data", fixture.getValue(name)) }
        return MockResponse().setBody(data.toString())
    }

    @Test
    fun aRestoredTabRequiresFreshAccessAndCannotOutliveAWithdrawal() {
        val requested = mutableStateOf<BroadcastTab?>(BroadcastTab.Guide)
        val directory = BroadcastDirectory(requested)
        assertNull(directory.tab)
        assertTrue(directory.access.tabs.isEmpty())
        directory.update(BroadcastAccess.Live)
        assertEquals(BroadcastTab.Guide, directory.tab)
        directory.update(BroadcastAccess.Recordings)
        assertNull(directory.tab)
        assertNull(requested.value)
        assertEquals(listOf(BroadcastTab.Library, BroadcastTab.Rules), directory.access.tabs)
        directory.select(BroadcastTab.Guide)
        assertNull(directory.tab)
        directory.select(BroadcastTab.Library)
        assertEquals(BroadcastTab.Library, directory.tab)
        directory.update(BroadcastAccess.Hidden)
        assertNull(directory.tab)
    }

    @Test(timeout = 30_000)
    fun directoryReadsOnlySourceAccessWithoutOpeningTheRecorderOrTuner() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            val session = BroadcastTransport(this, { ChannelCredentials("viewer") { true } }, { false })
                .session(channelBinding(server.url("/").toString()))
            val empty = """{"data":{"version":1,"now":123,"start":0,"end":500,"total":0,"channels":[],"sources":[]}}"""
            server.enqueue(MockResponse().setBody(empty))
            server.enqueue(MockResponse().setResponseCode(403))
            server.enqueue(MockResponse().setResponseCode(404))
            server.enqueue(MockResponse().setBody("invalid"))
            server.enqueue(response("recordings_only"))
            server.enqueue(response("guide"))
            repeat(4) { assertEquals(BroadcastAccess.Hidden, session.access()) }
            assertEquals(BroadcastAccess.Recordings, session.access())
            assertEquals(BroadcastAccess.Live, session.access())
            assertEquals(6, server.requestCount)
            repeat(6) {
                val request = server.takeRequest()
                val url = requireNotNull(request.requestUrl)
                assertEquals("GET", request.method)
                assertEquals("/api/v1/live/guide", url.encodedPath)
                assertEquals("0", url.queryParameter("limit"))
                assertEquals("00000000-0000-0000-0000-000000000000", url.queryParameter("channel"))
            }
        } finally {
            server.shutdown()
        }
    }

    @Test(timeout = 30_000)
    fun aFailedTimerRetriesTheReviewedDaysWithTheSameRequestId() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            val session = BroadcastTransport(this, { ChannelCredentials("test") { true } }, { true })
                .session(channelBinding(server.url("/").toString()))
            val browser = Browser(session, this, BroadcastTab.Guide)
            suspend fun loadGuide() {
                server.enqueue(response("guide"))
                server.enqueue(response("recorder"))
                browser.refresh()
                coroutineContext.job.children.toList().joinAll()
                repeat(2) { assertEquals("GET", server.takeRequest().method) }
            }
            suspend fun submit(): JsonObject {
                browser.send(requireNotNull(browser.draft).command())
                coroutineContext.job.children.toList().joinAll()
                val sent = server.takeRequest()
                assertEquals("POST", sent.method)
                return Json.parseToJsonElement(sent.body.readUtf8()).jsonObject
            }
            loadGuide()
            val guide = requireNotNull(browser.guide)
            browser.plan(guide.channels.first(), null, "timer")
            val reviewed = requireNotNull(browser.draft).repeatOn(setOf(1, 2, 3, 4, 5))
            browser.draft = reviewed
            server.enqueue(MockResponse().setResponseCode(503).setBody("{}"))
            val original = submit()
            val problem = requireNotNull(browser.error)
            assertEquals(reviewed.request, original.getValue("request").jsonPrimitive.content)
            loadGuide()
            assertSame(reviewed, browser.draft)
            assertEquals(problem, browser.error)
            assertNull(browser.notice)
            server.enqueue(response("recorder"))
            assertEquals(original, submit())
            assertNull(browser.error)
            assertNull(browser.draft)
            assertNotNull(browser.notice)
            assertEquals(6, server.requestCount)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun pollsStaySilentAndCannotConsumeAFailedRecordingAction() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            val session = BroadcastTransport(this, { ChannelCredentials("test") { true } }, { true })
                .session(channelBinding(server.url("/").toString()))
            val browser = Browser(session, this, BroadcastTab.Guide)
            suspend fun refresh(status: Int, automatic: Boolean) {
                if (status == 200) {
                    server.enqueue(response("guide"))
                    server.enqueue(response("recorder"))
                } else server.enqueue(MockResponse().setResponseCode(status).setBody("{}"))
                browser.refresh(automatic = automatic)
                assertEquals(!automatic, browser.showLoading)
                coroutineContext.job.children.toList().joinAll()
                assertFalse(browser.loading)
                assertEquals(status != 200, browser.refreshFailed)
            }
            refresh(200, false)
            val original = requireNotNull(browser.guide)
            browser.error = "Couldn’t schedule recording"
            repeat(3) {
                refresh(503, true)
                assertSame(original, browser.guide)
                assertNull(browser.readError)
            }
            refresh(403, true)
            assertEquals(BroadcastAccess.Hidden, browser.access)
            assertNotNull(browser.readError)
            refresh(200, true)
            assertEquals(BroadcastAccess.Live, browser.access)
            assertNull(browser.readError)
            refresh(503, false)
            val manual = requireNotNull(browser.readError)
            refresh(500, true)
            assertEquals(manual, browser.readError)
            refresh(200, true)
            assertNull(browser.readError)
            assertEquals("Couldn’t schedule recording", browser.error)
            assertNull(browser.notice)
        } finally {
            server.shutdown()
        }
    }
}
