package com.ferrex.android.ui.detail

import android.app.Application
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.ui.RenderedScreen
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Which source plays a title: what the server is asked, and when. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h780dp-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PlaysFromLineTest {
    @Test fun theServerSaysItInWords() = runTest {
        MockWebServer().use { server ->
            val client = FerrexApiClient(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
            suspend fun answer(response: MockResponse): ApiResult<PlaysFrom> {
                server.enqueue(response)
                return client.playsFrom("a0000000-0000-0000-0000-000000000001").also {
                    assertEquals("/api/v1/media/a0000000-0000-0000-0000-000000000001/from", server.takeRequest().path)
                }
            }
            fun saying(data: String) = MockResponse().setBody("{\"status\":\"success\",\"data\":$data}")
            assertEquals(ApiResult.Success(PlaysFrom("From North TV")), answer(saying("{\"words\":\"From North TV\",\"is_away\":false}")))
            assertEquals(ApiResult.Success(PlaysFrom("North TV does not answer", isAway = true)),
                answer(saying("{\"words\":\"North TV does not answer\",\"is_away\":true}")))
            assertEquals("a file of its own", ApiResult.Success(PlaysFrom()), answer(saying("{\"words\":null,\"is_away\":false}")))
            assertTrue("an older server", answer(MockResponse().setResponseCode(404)) is ApiResult.HttpError)
        }
    }

    private val asked = mutableListOf<String>()
    private var answers: suspend (String) -> ApiResult<PlaysFrom> = { ApiResult.EmptyBody }
    private val server = PlaysFromTransport { id -> asked += id; answers(id) }
    private var title by mutableStateOf<String?>(null)
    private var reachable by mutableStateOf(true)

    private fun visit(steps: RenderedScreen.() -> Unit) = RenderedScreen(1080, 2340, television = false) {
        Text("says: " + rememberPlaysFrom(server, "session", title, reachable)?.words)
    }.use(steps)

    @Test(timeout = 120_000) fun aPageAsksWhenItOpensAndAgainAfterThePlayer() = visit {
        assertTrue("no page is open", asked.isEmpty())
        answers = { ApiResult.Success(PlaysFrom("From North TV")) }
        title = "film"
        settle()
        assertTrue(visible("says: From North TV"))
        assertEquals(listOf("film"), asked)

        reachable = false
        settle()
        assertEquals("not while it plays", 1, asked.size)
        answers = { ApiResult.Success(PlaysFrom("North TV does not answer", isAway = true)) }
        reachable = true
        settle()
        assertTrue(visible("says: North TV does not answer"))
        assertEquals(listOf("film", "film"), asked)

        title = null
        settle()
        title = "film"
        settle()
        assertEquals("each opening", 3, asked.size)
    }

    @Test(timeout = 120_000) fun withoutAnAnswerWhatWasSaidOfThisTitleStaysAndNothingIsSaidOfAnother() = visit {
        answers = { ApiResult.Success(PlaysFrom("From North TV")) }
        title = "film"
        settle()
        answers = { ApiResult.HttpError(404, "Not Found") }
        reachable = false
        settle()
        reachable = true
        settle()
        assertTrue(visible("says: From North TV"))

        val late = CompletableDeferred<ApiResult<PlaysFrom>>()
        answers = { late.await() }
        title = "series"
        settle()
        assertFalse("of the film", visible("says: From North TV"))
        answers = { ApiResult.EmptyBody }
        title = "episode"
        settle()
        late.complete(ApiResult.Success(PlaysFrom("Some episodes from North TV")))
        settle()
        assertTrue("an answer that comes after its page", visible("says: null"))
    }
}
