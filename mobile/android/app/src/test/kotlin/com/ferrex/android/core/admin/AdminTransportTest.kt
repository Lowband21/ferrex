package com.ferrex.android.core.admin

import com.ferrex.android.core.api.AuthInterceptor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonNull
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.TimeUnit

class AdminTransportTest {
    @Test fun oversizedHistoryIsRejectedBeforeAllocatingItsDeclaredBody() = runTest {
        MockWebServer().use { server ->
            server.start()
            val identity = AdminIdentity(server.url("/").toString().trimEnd('/'), "account", "session")
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            val client = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }
            server.enqueue(MockResponse().setBody("{}").setHeader("Content-Length", 150232240))
            val failure = runCatching { client.request(identity, "/scan/scan/events") }.exceptionOrNull() as AdminFailure
            assertFalse(failure.uncertain)
            assertTrue(failure.message!!.contains("too large"))
            assertEquals(1, server.requestCount)
        }
    }
    @Test fun oversizedChunkedWriteResponseIsUncertainAndNeverReplayed() = runTest {
        MockWebServer().use { server ->
            server.start()
            val identity = AdminIdentity(server.url("/").toString().trimEnd('/'), "account", "session")
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            val client = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }
            server.enqueue(MockResponse().setChunkedBody(" ".repeat(AdminTransport.MAX_RESPONSE_BYTES.toInt() + 1), 8192))
            val failure = runCatching { client.request(identity, "/libraries/library", "PUT", payload("name" to "Draft")) }.exceptionOrNull() as AdminFailure
            assertTrue(failure.uncertain)
            assertTrue(failure.message!!.contains("Refresh to check what was saved"))
            assertEquals(1, server.requestCount)
            assertEquals("PUT", server.takeRequest().method)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"name":"Draft"}}"""))
            assertEquals("Draft", client.request(identity, "/libraries/library").objectValue().text("name"))
            assertEquals(2, server.requestCount)
            assertEquals("GET", server.takeRequest().method)
        }
    }
    @Test fun libraryErrorEnvelopeIsNotSuccessAndMutationIsNotReplayed() = runTest {
        MockWebServer().use { server ->
            server.start()
            val identity = AdminIdentity(server.url("/").toString().trimEnd('/'), "account", "session")
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            val client = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }
            server.enqueue(MockResponse().setBody("""{"status":"error","error":"failed_to_refresh_library_scan_runtime"}"""))
            val failure = runCatching { client.request(identity, "/libraries/library", "PUT", payload("name" to "Draft")) }.exceptionOrNull() as AdminFailure
            assertTrue(failure.uncertain)
            assertEquals("failed_to_refresh_library_scan_runtime", failure.message)
            assertEquals(1, server.requestCount)
            assertEquals("Bearer test-bearer", server.takeRequest().getHeader("Authorization"))
        }
    }
    @Test fun passwordWriteNeverInvokesRefreshAuthenticatorOrRetriesDisconnect() = runTest {
        MockWebServer().use { server ->
            server.start()
            val identity = AdminIdentity(server.url("/").toString().trimEnd('/'), "account", "session")
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            var refreshes = 0
            val http = OkHttpClient.Builder().addInterceptor(auth).authenticator { _, response -> refreshes++; response.request }.build()
            val client = AdminTransport(http, auth) { identity }
            server.enqueue(MockResponse().setResponseCode(401))
            assertTrue(runCatching { client.request(identity, "/users/me", "PUT", payload("new_password" to "secret")) }.exceptionOrNull() is AdminFailure)
            assertEquals(0, refreshes); assertEquals(1, server.requestCount)
            server.takeRequest()
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            val failure = runCatching { client.request(identity, "/users/me", "PUT", payload("new_password" to "secret")) }.exceptionOrNull() as AdminFailure
            assertTrue(failure.uncertain); assertEquals(2, server.requestCount)
        }
    }
    @Test fun changedAccountCannotReceivePendingResponseOrDispatchAnotherRequest() = runTest {
        MockWebServer().use { server ->
            server.start()
            val original = AdminIdentity(server.url("/").toString().trimEnd('/'), "first", "session")
            var identity: AdminIdentity? = original
            val auth = AuthInterceptor().apply { beginAuthOperation(original.origin); setAccessToken("test-bearer") }
            val client = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }
            server.enqueue(MockResponse().setBody("""{"status":"success","data":[]}""").setBodyDelay(250, TimeUnit.MILLISECONDS))
            val pending = async(Dispatchers.Default) { runCatching { client.request(original, "/users") } }
            assertNotNull(server.takeRequest(5, TimeUnit.SECONDS))
            identity = original.copy(userId = "second", sessionKey = "second-session")
            assertTrue(pending.await().exceptionOrNull() is AdminFailure)
            assertTrue(runCatching { client.request(original, "/users") }.exceptionOrNull() is AdminFailure)
            assertEquals(1, server.requestCount)
        }
    }
    @Test fun rawSessionListsAndEmptyDeleteResponsesAreAccepted() = runTest {
        MockWebServer().use { server ->
            server.start()
            val identity = AdminIdentity(server.url("/").toString().trimEnd('/'), "account", "session")
            val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }
            val client = AdminTransport(OkHttpClient.Builder().addInterceptor(auth).build(), auth) { identity }
            server.enqueue(MockResponse().setBody("""[{"id":"session-id","user_id":"account","device_name":"Phone","last_active":123}]"""))
            assertEquals("Phone", client.read<List<AdminSession>>(identity, "/users/sessions").single().device_name)
            server.enqueue(MockResponse().setResponseCode(204))
            assertEquals(JsonNull, client.request(identity, "/users/sessions/session-id", "DELETE"))
        }
    }
}
