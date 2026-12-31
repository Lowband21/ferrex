package com.ferrex.android.ui.broadcast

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
            assertNotNull(browser.readError)
            refresh(200, true)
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
