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
    @Test
    fun pollsStaySilentAndCannotConsumeAFailedRecordingAction() = runBlocking {
        val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
            .bufferedReader().use { Json.parseToJsonElement(it.readText()).jsonObject }
        val server = MockWebServer()
        server.start()
        try {
            val session = BroadcastTransport(this, { ChannelCredentials("test") { true } }, { true })
                .session(channelBinding(server.url("/").toString()))
            val browser = Browser(session, this, BroadcastTab.Guide)
            suspend fun refresh(status: Int, automatic: Boolean) {
                if (status == 200) {
                    for (name in listOf("guide", "recorder")) {
                        val data = buildJsonObject { put("data", fixture.getValue(name)) }
                        server.enqueue(MockResponse().setBody(data.toString()))
                    }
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
