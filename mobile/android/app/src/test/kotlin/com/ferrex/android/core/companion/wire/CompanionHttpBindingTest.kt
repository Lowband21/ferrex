package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class CompanionHttpBindingTest {
    @get:Rule val temporary = TemporaryFolder()
    @Test fun serviceAliasRetainsItsCapturedHostAndSessionAndCannotSendThroughAnObsoleteOrigin() = runTest {
        val server = MockWebServer(); server.start()
        try {
            val alias = server.url("/").newBuilder().host("ferrex.fixture.ts.net").build().toString().trimEnd('/')
            val auth = AuthInterceptor().apply { beginAuthOperation(alias); setAccessToken("alias-fixture") }
            val binding = requireNotNull(CompanionHttpBinding.capture(auth, alias, "account", "login", wireId(90).value,
                wireId(91).value, wireId(92).value) { true })
            val transport = OkHttpClient.Builder().dns(object : okhttp3.Dns {
                override fun lookup(hostname: String): List<java.net.InetAddress> {
                    check(hostname == "ferrex.fixture.ts.net")
                    return listOf(java.net.InetAddress.getByName("127.0.0.1"))
                }
            }).build()
            val client = ConnectedCompanionClient(binding, transport, CompanionCommandJournal(temporary.newFolder()))
            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":{"code":"receiver_busy","delivery":"rejected"}}"""))
            val response = client.targets() as CompanionHttpResult.Failure
            assertEquals(CompanionDelivery.ReadOnly, response.delivery); assertEquals("receiver_busy", response.code)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("ferrex.fixture.ts.net:${server.port}", sent.getHeader("Host"))
            assertEquals("Bearer alias-fixture", sent.getHeader("Authorization"))
            assertEquals("/api/v1/companion/targets", sent.path)
            val live = binding.request("/api/v1/companion/live").build()
            assertEquals("ferrex.fixture.ts.net", live.url.host)
            assertEquals(sent.getHeader("Authorization"), live.header("Authorization"))
            val direct = server.url("/").toString().trimEnd('/')
            auth.beginAuthOperation(direct); auth.setAccessToken("direct-fixture")
            val replacement = requireNotNull(CompanionHttpBinding.capture(auth, direct, "account", "login", wireId(90).value,
                wireId(91).value, wireId(92).value) { true })
            assertEquals(binding.authority.controllerDeviceSessionId, replacement.authority.controllerDeviceSessionId)
            assertEquals(binding.authority.controllerClientDeviceId, replacement.authority.controllerClientDeviceId)
            assertNotEquals(binding.authority.recoveryScope, replacement.authority.recoveryScope)
            assertFalse(binding.current())
            assertEquals(CompanionHttpFailure.BindingChanged, (client.targets() as CompanionHttpResult.Failure).reason)
            assertEquals(1, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun refreshPreservesLocalUncertaintyWhenActualSessionReceiptReadbackReturnsNotFound() = runTest {
        val server = MockWebServer(); server.start()
        try {
            val url = server.url("/").toString().trimEnd('/')
            val auth = AuthInterceptor()
            auth.beginAuthOperation(url); auth.setAccessToken("first")
            val bound = requireNotNull(CompanionHttpBinding.capture(auth, url, "account", "login", wireId(90).value, wireId(91).value, wireId(92).value) { true })
            val root = temporary.newFolder()
            val old = ConnectedCompanionClient(bound, OkHttpClient(), CompanionCommandJournal(root))
            val original = request()
            val prepared = (old.prepare(original) as CompanionHttpResult.Success).value
            // Controlled transport fixture only: the released server still gates live commands off.
            val capabilities = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Seek),
                true, true, false, false, 64, 64, 30, 15)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(capabilities)}}"""))
            old.capabilities()
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            assertEquals(CompanionDelivery.Uncertain, (old.submit(prepared) as CompanionHttpResult.Failure).delivery)
            val epoch = auth.sessionEpoch
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.path == "/api/v1/companion/targets") {
                        check(auth.setRefreshedAccessToken("second", epoch))
                        return MockResponse().setBody("""{"status":"success","data":[]}""")
                    }
                    // Services363d9a4c requires the original actual auth-session ID for receipt GET.
                    return MockResponse().setResponseCode(404).setBody("""{"error":{"code":"not_found","delivery":"rejected"}}""")
                }
            }
            // This request was sent using first, but its response arrives after the refresh.
            val stale = old.targets() as CompanionHttpResult.Failure
            assertEquals(CompanionHttpFailure.BindingChanged, stale.reason)
            assertEquals(CompanionDelivery.ReadOnly, stale.delivery)
            assertEquals(epoch, auth.sessionEpoch)
            val refreshed = requireNotNull(CompanionHttpBinding.capture(auth, url, "account", "login", wireId(93).value, wireId(91).value, wireId(92).value) { true })
            assertNotEquals(bound.authority, refreshed.authority)
            assertEquals(bound.authority.recoveryScope, refreshed.authority.recoveryScope)
            val current = ConnectedCompanionClient(refreshed, OkHttpClient(), CompanionCommandJournal(root))
            val recovered = (current.recover() as CompanionHttpResult.Success).value.single()
            assertEquals(original, recovered.original)
            assertEquals(original.operationId, recovered.operationId)
            assertEquals(CompanionJournalPhase.Uncertain, recovered.phase)
            assertEquals(3, server.requestCount) // Local recovery made no extra request or selection.
            // An old prepared mutation cannot be rebound to the refreshed bearer.
            assertEquals(CompanionHttpFailure.BindingChanged, (current.submit(prepared) as CompanionHttpResult.Failure).reason)
            val unavailable = current.readback(recovered) as CompanionHttpResult.Failure
            assertEquals(404, unavailable.status)
            assertEquals(CompanionDelivery.ReadOnly, unavailable.delivery)
            assertEquals("Bearer first", server.takeRequest(1, TimeUnit.SECONDS)!!.getHeader("Authorization"))
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("POST", sent.method)
            assertArrayEquals(prepared.originalBytes(), sent.body.readByteArray())
            assertEquals("Bearer first", server.takeRequest(1, TimeUnit.SECONDS)!!.getHeader("Authorization"))
            val readback = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("GET", readback.method)
            assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}", readback.path)
            assertEquals("Bearer second", readback.getHeader("Authorization"))
            val stillUncertain = (current.recover() as CompanionHttpResult.Success).value.single()
            assertEquals(CompanionJournalPhase.Uncertain, stillUncertain.phase)
            assertEquals(original, stillUncertain.original)
            assertEquals(original.operationId, stillUncertain.operationId)
            val anotherLogin = requireNotNull(CompanionHttpBinding.capture(auth, url, "account", "different-login", wireId(94).value, wireId(91).value, wireId(92).value) { true })
            val foreign = ConnectedCompanionClient(anotherLogin, OkHttpClient(), CompanionCommandJournal(root))
            assertTrue((foreign.recover() as CompanionHttpResult.Success).value.isEmpty())
            assertEquals(CompanionDelivery.NotDispatched, (foreign.readback(recovered) as CompanionHttpResult.Failure).delivery)
            assertEquals(4, server.requestCount) // Exactly the initial POST; refresh/404 caused no replay.
            assertFalse(root.walkTopDown().filter { it.isFile }.any { it.readText().contains("credentialPublication") })
            assertFalse(bound.toString().contains("first"))
            assertFalse(refreshed.toString().contains("second"))
        } finally { server.shutdown() }
    }
}
