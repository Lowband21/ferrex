package com.ferrex.android.core.appearance

import com.ferrex.android.core.api.AuthInterceptor
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.mockwebserver.SocketPolicy
import okio.Buffer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class LookTransportTest {
    private val path = "/api/v1/users/me/look"
    private val server = MockWebServer()
    private val interceptor = AuthInterceptor()
    private lateinit var anna: LookSession
    @Volatile private var signedIn: LookSession? = null

    /** How long the last answer could have taken, in nanoseconds. */
    @Volatile private var limit = 0L
    private val http = OkHttpClient.Builder().addInterceptor(interceptor).addInterceptor { chain ->
        limit = chain.call().timeout().timeoutNanos()
        chain.proceed(chain.request())
    }.build()
    private val transport = OkHttpLookTransport(http, interceptor) { signedIn }
    private val reported = mutableListOf<String>()

    @Before
    fun signIn() {
        server.start()
        val address = server.url("/").toString().trimEnd('/')
        interceptor.beginAuthOperation(address)
        interceptor.setAccessToken("secret")
        interceptor.onRefused = { _, status -> reported += "refused with $status" }
        interceptor.onUnreachable = { reported += "unreachable" }
        anna = LookSession(address, "anna", "first", confirmed = true)
        signedIn = anna
    }

    @After
    fun stop() = server.shutdown()

    private fun get(session: LookSession = anna): LookReply = runBlocking { transport.get(session, path) }

    @Test
    fun itAsksForTheAccountThatIsSignedIn() {
        server.enqueue(MockResponse().setBody("a look"))
        assertEquals("a look", (get() as LookReply.Found).body.decodeToString())
        val request = server.takeRequest()
        assertEquals(path, request.path)
        assertEquals("Bearer secret", request.getHeader("Authorization"))
    }

    @Test
    fun nobodyHearsOfAFailure() {
        for (status in listOf(302, 401, 403, 500)) {
            server.enqueue(MockResponse().setResponseCode(status).setHeader("Location", "/elsewhere"))
            assertEquals("$status", LookReply.Failed, get())
        }
        assertEquals("nothing is asked twice", 4, server.requestCount)
        server.enqueue(MockResponse().setResponseCode(404))
        assertEquals(LookReply.Missing, get())
        repeat(2) { server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)) }
        assertEquals(LookReply.Failed, get())
        assertEquals(emptyList<String>(), reported)
    }

    @Test
    fun anAnswerHasAnEnd() {
        val most = 8 * 1024 * 1024
        server.enqueue(MockResponse().setBody(Buffer().write(ByteArray(most))))
        assertEquals(most, (get() as LookReply.Found).body.size)
        server.enqueue(MockResponse().setBody(Buffer().write(ByteArray(most + 1))))
        assertEquals(LookReply.Failed, get())
    }

    /** A picture has up to two megabytes, which take a minute at 270 kilobits a second. */
    @Test
    fun aPictureHasTheTimeThatASlowConnectionNeeds() {
        server.enqueue(MockResponse().setBody("a picture"))
        assertEquals("a picture", (get() as LookReply.Found).body.decodeToString())
        assertTrue("$limit", limit >= TimeUnit.SECONDS.toNanos(60))
    }

    @Test
    fun theAnswerIsOnlyForTheOneWhoIsStillSignedIn() {
        for (now in listOf(null, anna.copy(key = "second"), anna.copy(user = "ben", key = "third"))) {
            signedIn = now
            assertEquals(LookReply.Failed, get())
        }
        signedIn = anna
        assertEquals(LookReply.Failed, get(anna.copy(server = "https://office.invalid")))
        assertEquals("nobody was asked", 0, server.requestCount)

        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest) = MockResponse().setBody("a look").also { signedIn = null }
        }
        assertEquals("signed out while the server was thinking", LookReply.Failed, get())
        assertEquals(1, server.requestCount)
    }

    @Test
    fun anAccountHasOneNameHoweverItsServerIsWritten() {
        val home = LookSession("https://home.invalid", "anna", "first", confirmed = true)
        assertEquals(home.account, home.copy(server = "https://home.invalid/", key = "second", confirmed = false).account)
        assertNotEquals(home.account, home.copy(server = "https://office.invalid").account)
        assertNotEquals(home.account, home.copy(user = "ben").account)
    }
}
