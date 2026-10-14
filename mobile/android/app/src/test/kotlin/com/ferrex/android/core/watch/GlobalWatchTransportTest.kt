package com.ferrex.android.core.watch

import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.TimeUnit

class GlobalWatchTransportTest {
    private fun id(n: Int) = WireUuid("00000000-0000-0000-0000-${n.toString().padStart(12, '0')}")
    @Test fun capturedV2ReadAndIdentifiedManualBodyDoNotRetryOrFallbackAfterLostResponse() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val channel = channelBinding(server.url("/").toString().trimEnd('/'))
            val binding = GlobalWatchBinding(channel.route, channel.policyRevision, channel.corpusRevision)
            var current = true
            val transport = OkHttpGlobalWatchTransport(OkHttpClient()) { expected ->
                if (expected == binding && current) GlobalWatchCredentials("fixture-never-live") { current } else null
            }
            val target = MediaId(MediaId.Kind.Episode, id(10))
            val item = GlobalWatchItem(target, CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 999, 2, 4), true, 9, 17, 100)
            val query = GlobalWatchQuery(mediaIds = listOf(target))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${globalWatchJson.encodeToString(GlobalWatchResponse(2, listOf(item), 88))}}"""))
            val read = transport.query(binding, query) as GlobalWatchReply.Success
            assertEquals(9L, read.value.items.single().completionCount)
            assertEquals(17L, read.value.items.single().revision)
            assertEquals(88L, read.value.watchRevision)
            val readRequest = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("POST", readRequest.method); assertEquals("/api/v1/watch/global/query", readRequest.path)
            assertEquals("Bearer fixture-never-live", readRequest.getHeader("Authorization"))
            assertEquals("""{"version":2,"media_ids":[{"Episode":"${target.id.value}"}]}""", readRequest.body.readUtf8())
            val manual = ManualWatchRequest(commandId = id(20), command = ManualWatchCommand.MarkUnwatched(target, item.revision))
            val body = manualWatchStrictJson.encodeToString(manual)
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            val lost = transport.command(binding, manual, body) as GlobalWatchReply.Failure
            assertEquals(GlobalWatchDelivery.Uncertain, lost.delivery)
            val original = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/watch/commands", original.path); assertEquals("POST", original.method)
            assertEquals(body, original.body.readUtf8())
            assertEquals(2, server.requestCount) // No ordinary watched DELETE, new ID, authenticator or implicit POST retry.
            assertNull(server.takeRequest(100, TimeUnit.MILLISECONDS))
            current = false
            assertEquals(GlobalWatchDelivery.NotDispatched, (transport.command(binding, manual, body) as GlobalWatchReply.Failure).delivery)
            assertEquals(2, server.requestCount)
            current = true
            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":{"code":"watch_revision_changed","status":409,"delivery":"rejected"}}"""))
            val rejection = transport.command(binding, manual, body) as GlobalWatchReply.Failure
            assertEquals(GlobalWatchDelivery.Rejected, rejection.delivery); assertEquals("watch_revision_changed", rejection.code)
            assertEquals(body, server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            val invalid = query.copy(mediaIds = listOf(MediaId(MediaId.Kind.Series, id(30))))
            assertEquals(GlobalWatchDelivery.NotDispatched, (transport.query(binding, invalid) as GlobalWatchReply.Failure).delivery)
            assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }
}
