package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class OrdinaryViewingHttpTransportTest {
    @Test fun existingWatchRoutesUseCapturedFullSessionAndImmutableIssuedBinding() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val origin = server.url("/").toString().trimEnd('/')
            val scope = rxEndpoint().copy(serverOrigin = origin)
            var current = true
            val authority = CompanionAuthority(origin, scope.accountId.value, "fixture-login", "fixture-publication",
                scope.serverAuthSessionId.value, scope.deviceSessionId.value, scope.clientDeviceId.value)
            val httpBinding = CompanionHttpBinding(authority, origin, "fixture-never-live") { current }
            val client = OrdinaryViewingHttpTransport(scope, httpBinding, OkHttpClient.Builder().addInterceptor { chain ->
                throw AssertionError("An unrelated mutable auth interceptor must be removed")
            }.build())
            val binding = (rxContext() as PlaybackContext.Ordinary).binding.copy(revision = 7)
            server.enqueue(MockResponse().setBody("{\"status\":\"success\",\"data\":" + connectedJson.encodeToString(binding) + ",\"error\":null}"))
            val begin = BeginOrdinaryViewingRequest(StartIntent.Resume, rxId(20), binding.mediaId, null)
            assertTrue(client.begin(connectedJson.encodeToString(begin)) is OrdinaryHttpResult.Success)
            val recorded = server.takeRequest()
            assertEquals("/api/v1/watch/viewings", recorded.path)
            assertEquals("Bearer fixture-never-live", recorded.getHeader("Authorization"))
            assertEquals(begin, connectedJson.decodeFromString<BeginOrdinaryViewingRequest>(recorded.body.readUtf8()))
            val observation = OrdinaryViewingObservationRequest(rxId(21), binding, 3, 1, 12000, 100000, OrdinaryTerminal.Heartbeat, 7)
            val receipt = OrdinaryViewingReceipt(rxId(21), binding.viewingId, 1, 8, 12, 13, false, false)
            server.enqueue(MockResponse().setBody("{\"status\":\"success\",\"data\":" + connectedJson.encodeToString(receipt) + ",\"error\":null}"))
            assertTrue(client.observe(binding.viewingId, connectedJson.encodeToString(observation)) is OrdinaryHttpResult.Success)
            val progress = server.takeRequest()
            assertEquals("/api/v1/watch/viewings/${binding.viewingId.value}/observations", progress.path)
            assertEquals(observation, connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(progress.body.readUtf8()))
            val occurrence = rxId(22)
            server.enqueue(MockResponse().setResponseCode(409)
                .setBody("""{"error":{"code":"watch_channel_play_changed","message":"watch_channel_play_changed","status":409,"delivery":"rejected"}}"""))
            val stale = client.begin(connectedJson.encodeToString(begin), occurrence) as OrdinaryHttpResult.Failure
            assertEquals(CompanionDelivery.Rejected, stale.delivery)
            assertEquals("watch_channel_play_changed", stale.code)
            assertEquals("/api/v1/watch/viewings?channel_occurrence=${occurrence.value}", server.takeRequest().path)
            current = false
            assertEquals(CompanionDelivery.NotDispatched, (client.begin(connectedJson.encodeToString(begin)) as OrdinaryHttpResult.Failure).delivery)
            assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }    @Test fun ordinaryReporterKeepsLoginAcrossRotationAndUsesCurrentBearer()=runBlocking {
        val server=MockWebServer();server.start()
        try {
            val origin=server.url("/").toString().trimEnd('/')
            val scope=rxEndpoint().copy(serverOrigin=origin)
            var token="first";var login=true
            val binding=OrdinaryHttpBinding(scope,{login}) { path -> okhttp3.Request.Builder().url(origin+path).header("Authorization","Bearer $token") }
            val client=OrdinaryViewingHttpTransport(scope,binding,OkHttpClient())
            val issued=(rxContext() as PlaybackContext.Ordinary).binding
            val body=connectedJson.encodeToString(BeginOrdinaryViewingRequest(StartIntent.Resume,rxId(20),issued.mediaId,null))
            val reply="{\"status\":\"success\",\"data\":"+connectedJson.encodeToString(issued)+",\"error\":null}"
            server.enqueue(MockResponse().setBody(reply));assertTrue(client.begin(body) is OrdinaryHttpResult.Success)
            assertEquals("Bearer first",server.takeRequest().getHeader("Authorization"))
            token="rotated";assertTrue(client.current())
            server.enqueue(MockResponse().setBody(reply));assertTrue(client.begin(body) is OrdinaryHttpResult.Success)
            assertEquals("Bearer rotated",server.takeRequest().getHeader("Authorization"))
            login=false;assertFalse(client.current())
            assertEquals(CompanionDelivery.NotDispatched,(client.begin(body) as OrdinaryHttpResult.Failure).delivery)
            assertEquals(2,server.requestCount)
        } finally { server.shutdown() }
    }

    /** A gateway answers for a server that restarts, and knows nothing of the request. What the server says itself is signed. */
    @Test fun onlyWhatTheServerSaysItselfIsAnAnswer() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val origin = server.url("/").toString().trimEnd('/')
            val scope = rxEndpoint().copy(serverOrigin = origin)
            val client = OrdinaryViewingHttpTransport(scope, OrdinaryHttpBinding(scope, { true }) { path -> okhttp3.Request.Builder().url(origin + path) }, OkHttpClient())
            val media = (rxContext() as PlaybackContext.Ordinary).binding.mediaId
            val body = connectedJson.encodeToString(BeginOrdinaryViewingRequest(StartIntent.Resume, rxId(20), media, null))
            suspend fun answer(status: Int, signed: Boolean): OrdinaryHttpResult.Failure {
                server.enqueue(MockResponse().setResponseCode(status).apply { if (signed) setHeader("X-Ferrex-Boot", "run") })
                return client.begin(body) as OrdinaryHttpResult.Failure
            }
            for (status in 502..504) {
                assertEquals(OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, status, absent = true), answer(status, signed = false))
                assertFalse("$status", answer(status, signed = true).absent)
            }
            for (status in listOf(401, 409, 429, 500)) assertFalse("$status", answer(status, signed = false).absent)
            server.shutdown()
            assertEquals(OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, absent = true), client.begin(body))
        } finally { server.shutdown() }
    }
}
