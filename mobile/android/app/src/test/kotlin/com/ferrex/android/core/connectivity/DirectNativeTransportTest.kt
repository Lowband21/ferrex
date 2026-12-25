@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.connectivity

import android.app.Application
import android.net.Uri
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.okhttp.OkHttpDataSource
import com.ferrex.android.core.api.*
import com.ferrex.android.core.companion.CompanionHttpBinding
import com.ferrex.android.core.image.artworkBase
import com.ferrex.android.core.image.directArtworkClient
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.DiscoveryReviewCredentials
import com.ferrex.android.core.search.OkHttpMediaSearchTransport
import com.ferrex.android.core.remote.RemoteLink
import java.util.UUID
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicket
import java.net.*
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okhttp3.*
import org.junit.Assert.*
import org.junit.Assume.assumeNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Real JNI + QUIC peer. The check starts ferrex-connect's native-client-fixture example. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class DirectNativeTransportTest {
    @Test fun apiMedia3SeekArtworkAndSocketsUseOnePinnedPeerAndLogoutRevokesItsRoute() = runBlocking {
        val link = System.getenv("FERREX_NATIVE_FIXTURE_LINK")
        assumeNotNull(link)
        // The UniFFI async resolver is polled by Kotlin, with no caller-owned Tokio runtime.
        val resolved = com.ferrex.connectivity.resolveConnectionLink(link!!)
        assertEquals(com.ferrex.connectivity.connectionProfile(link).identity, resolved.identity)
        assertTrue(resolved.direct)
        val previous = ProxySelector.getDefault()
        ProxySelector.setDefault(object : ProxySelector() {
            override fun select(uri: URI) = listOf(Proxy(Proxy.Type.HTTP, InetSocketAddress("127.0.0.1", 1)))
            override fun connectFailed(uri: URI, address: SocketAddress, failure: java.io.IOException) = Unit
        })
        val config = ServerConfig()
        var socket: WebSocket? = null
        var remote: RemoteLink? = null
        val client = OkHttpClient.Builder().ferrexTransport().callTimeout(15, TimeUnit.SECONDS).build()
        try {
            config.setUrl(resolved.savedEndpoint)
            val identity = config.identity
            val route = config.requireUrl()
            assertEquals(identity, ServerCacheScope.canonicalizeServerUrl(link))
            assertFalse(identity.contains("127.0.0.1"))
            assertFalse(config.serverUrl.contains("__ferrex_connect"))
            val auth = AuthInterceptor().apply { beginAuthOperation(identity); setAccessToken("fixture") }
            val http = client.newBuilder().addInterceptor(auth).build()
            val api = FerrexApiClient(http, config)
            assertTrue((api.getSetupStatus(identity) as ApiResult.Success).data.canUsePasswordLogin)
            // This peer intentionally has no draft endpoint. A real 404 proves
            // the request cleared the direct route fence and reached the peer.
            val drafts = OkHttpMediaSearchTransport(client, config, captureReview = {
                DiscoveryReviewCredentials("fixture") { true }
            })
            val draftScope = ServerCacheScope.from(identity, "fixture-account")
            val requestId = UUID.randomUUID().toString()
            val status = drafts.readDiscoveryOperation(draftScope, requestId)
            assertEquals(404, (status as? ApiResult.HttpError)?.code)
            val external = okhttp3.mockwebserver.MockWebServer()
            external.start()
            try {
                var refreshReads = 0
                val refresher = TokenRefreshAuthenticator(config, auth).apply {
                    refreshTokenProvider = { refreshReads++; "never-send" }
                }
                external.enqueue(okhttp3.mockwebserver.MockResponse().setResponseCode(401))
                http.newBuilder().authenticator(refresher).build().newCall(Request.Builder().url(external.url("/provider-image").newBuilder().host("127.0.0.1").build()).build()).execute().use {
                    assertEquals(401, it.code)
                }
                assertNull(external.takeRequest(1, TimeUnit.SECONDS)!!.getHeader("Authorization"))
                assertEquals(0, refreshReads)
            } finally { external.shutdown() }
            val frozenClient = http.fenceDirectRequests(identity) { true }
            val bound = auth.bindAuthRequest(identity)
            assertEquals("fixture", (api.currentUser(bound) as ApiResult.Success).data.username)

            val media = OkHttpDataSource.Factory(http).createDataSource()
            try {
                val uri = Uri.parse(PlaybackStreamUrlFactory(config).streamUrl("fixture", PlaybackTicket("fixture-ticket", 30)))
                assertEquals(4L, media.open(DataSpec.Builder().setUri(uri).setPosition(4).setLength(4).build()))
                val bytes = ByteArray(4)
                assertEquals(4, media.read(bytes, 0, 4)); assertEquals("4567", bytes.decodeToString())
                assertEquals("bytes 4-7/16", media.responseHeaders["content-range"]?.single())
            } finally { media.close() }

            var current = true
            val publicImage = artworkBase(identity) + "/api/v1/images/fixture"
            val images = directArtworkClient(http, identity, route) { current }
            images.newCall(Request.Builder().url(publicImage).build()).execute().use {
                assertEquals(200, it.code); assertEquals("fixture-image-bytes", it.body!!.string())
                assertEquals(publicImage, it.request.url.toString())
                assertFalse(it.request.url.toString().contains("__ferrex_connect"))
            }
            current = false
            assertTrue(runCatching { images.newCall(Request.Builder().url(publicImage).build()).execute() }.exceptionOrNull() is RequestFenced)

            val companion = requireNotNull(CompanionHttpBinding.capture(auth, identity, "account", "login") { true })
            assertEquals(identity, companion.authority.serverOrigin)
            val opened = CountDownLatch(1)
            socket = http.newWebSocket(companion.request("/api/v1/companion/live").build(), object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) { opened.countDown() }
            })
            assertTrue("companion upgrade", opened.await(10, TimeUnit.SECONDS))
            remote = RemoteLink(http) { 1L }
            val account = UUID.randomUUID().toString()
            remote.connect(identity, "fixture", com.ferrex.remote.core.RemoteContext(identity, account, 1u, 1u),
                com.ferrex.remote.core.DeviceKey(account, UUID.randomUUID().toString()))
            assertEquals(RemoteLink.Event.Open, withTimeout(10_000) { remote.events.receive() }.event)

            auth.clearAccessToken()
            config.restartDirect()
            auth.beginAuthOperation(identity)
            assertEquals(identity, config.identity)
            assertNotEquals(route, config.requireUrl())
            assertFalse(auth.isCurrent(bound)); assertFalse(companion.current())
            assertTrue(runCatching {
                frozenClient.newCall(Request.Builder().url(config.requireUrl() + "/api/v1/setup/status").build()).execute()
            }.exceptionOrNull() is RequestFenced)
            // Old captured URLs fail locally instead of following the new account/route.
            assertTrue(runCatching { client.newCall(Request.Builder().url("$route/api/v1/setup/status").build()).execute() }.isFailure)
            assertTrue(api.getSetupStatus(identity) is ApiResult.Success)
        } finally {
            remote?.close(); socket?.cancel(); config.close()
            client.dispatcher.executorService.shutdownNow(); client.connectionPool.evictAll()
            ProxySelector.setDefault(previous)
        }
    }
}
