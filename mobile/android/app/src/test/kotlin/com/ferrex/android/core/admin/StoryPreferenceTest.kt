package com.ferrex.android.core.admin

import com.ferrex.android.core.admin.StoryPreference.State
import com.ferrex.android.core.api.AuthInterceptor
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test

class StoryPreferenceTest {
    private val server = MockWebServer()
    private lateinit var initial: AdminIdentity
    @Volatile private var signedIn: AdminIdentity? = null
    private lateinit var transport: AdminTransport
    private lateinit var preference: StoryPreference

    @Before fun start() {
        server.start()
        initial = AdminIdentity(server.url("/home").toString(), "viewer", "first")
        signedIn = initial
        val auth = AuthInterceptor().apply { beginAuthOperation(initial.origin); setAccessToken("test") }
        transport = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { signedIn }
        preference = StoryPreference(transport, initial)
    }

    @After fun stop() = server.shutdown()

    private fun reply(value: Boolean) = MockResponse().setBody(
        """{"status":"success","data":{"enabled":$value}}""")

    private fun request(method: String, setting: Boolean? = null) {
        val call = requireNotNull(server.takeRequest(3, TimeUnit.SECONDS))
        assertEquals("/home/api/v1/story/settings", call.path)
        assertEquals("Bearer test", call.getHeader("Authorization"))
        assertEquals(method, call.method)
        assertEquals(if (setting == null) "" else """{"enabled":$setting}""", call.body.readUtf8())
    }

    @Test fun noVideoRequiredAndOnlyExplicitConfirmationCanErase() = runBlocking {
        assertFalse(preference.visible)
        preference.enable()
        preference.askErase()
        preference.erase()
        assertEquals(0, server.requestCount)
        server.enqueue(reply(false))
        preference.read()
        request("GET")
        assertEquals(State.Off, preference.state)
        server.enqueue(reply(true))
        preference.enable()
        request("PUT", true)
        assertEquals(State.On, preference.state)
        preference.erase()
        preference.askErase()
        assertEquals(State.Confirm, preference.state)
        preference.keep()
        preference.erase()
        assertEquals(2, server.requestCount)
        preference.askErase()
        server.enqueue(reply(false))
        preference.erase()
        request("PUT", false)
        assertEquals(State.Off, preference.state)
        assertEquals(3, server.requestCount)
    }

    @Test fun aPinAnOlderServerAndMalformedSettingsNeverOfferAnAction() = runBlocking {
        val responses = listOf(401, 403, 404, 405, 500).map { MockResponse().setResponseCode(it) } +
            listOf(MockResponse().setBody("{}"),
                MockResponse().setBody("""{"status":"success","data":{"enabled":"false"}}"""))
        for (response in responses) {
            server.enqueue(response)
            preference.read()
            request("GET")
            assertFalse(preference.visible)
            preference.enable()
            preference.askErase()
            preference.erase()
        }
        assertEquals(responses.size, server.requestCount)
    }

    @Test fun uncertainWritesRequireAReadBeforeAnyNewDecision() = runBlocking {
        server.enqueue(reply(true))
        preference.read()
        request("GET")
        for (failure in listOf(MockResponse().setResponseCode(503), reply(true))) {
            preference.askErase()
            server.enqueue(failure)
            preference.erase()
            request("PUT", false)
            assertEquals(State.Uncertain, preference.state)
            preference.askErase()
            preference.erase()
            preference.enable()
            server.enqueue(reply(true))
            preference.read()
            request("GET")
            assertEquals(State.On, preference.state)
        }
        assertEquals(5, server.requestCount)
    }

    @Test fun aDifferentLoginCannotAdoptAResponseOrAnEraseConfirmation() = runBlocking {
        server.enqueue(reply(true))
        preference.read()
        request("GET")
        preference.askErase()
        signedIn = initial.copy(sessionKey = "second")
        preference.erase()
        assertFalse(preference.visible)
        assertEquals(1, server.requestCount)
        val next = StoryPreference(transport, requireNotNull(signedIn))
        server.enqueue(reply(true).setBodyDelay(300, TimeUnit.MILLISECONDS))
        val pending = async(Dispatchers.Default) { next.read() }
        request("GET")
        signedIn = initial.copy(userId = "another viewer", sessionKey = "third")
        pending.await()
        assertEquals(State.Hidden, next.state)
        assertFalse(next.visible)
        assertEquals(2, server.requestCount)
    }

    @Test fun closingTheAccountPageDiscardsAnInFlightUpdate() = runBlocking {
        server.enqueue(reply(false))
        preference.read()
        request("GET")
        server.enqueue(reply(true).setBodyDelay(300, TimeUnit.MILLISECONDS))
        val pending = async(Dispatchers.Default) { preference.enable() }
        request("PUT", true)
        preference.close()
        pending.await()
        assertEquals(State.Hidden, preference.state)
        preference.read()
        assertEquals(2, server.requestCount)
    }
}
