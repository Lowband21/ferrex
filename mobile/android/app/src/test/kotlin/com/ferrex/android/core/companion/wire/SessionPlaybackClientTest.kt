package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SessionPlaybackClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private fun capabilities() = ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected),
        true, true, true, false, 64, 64, 30, 15, playbackSessionVersion = 1)
    private inline fun <reified T> response(value: T) = MockResponse().setBody(
        """{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun projection() = SessionPlaybackProjection(1,
        PlaybackSession(wireId(80), 2, wireId(92), wireId(22), ordinary(), 1),
        PlaybackOutputBinding(wireId(92), wireId(22), wireId(81), snapshot().fence, 2), snapshot(),
        PlaybackTimeline(3, wireId(82), 100, 12_000_000, 1_000_000, null), null,
        PlaybackClockSample(wireId(82), 200, 300))
    private fun grant() = ConnectedGrant(wireId(71), 1, wireId(70), wireId(22), request().expiresAt, listOf(ActionKind.PlaySelected))
    private fun client(server: MockWebServer, now: AtomicLong, reliable: Boolean = false, native: Boolean = false, passive: Boolean = false) = ConnectedCompanionClient(
        CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login",
            serverAuthSessionId = wireId(90).value, controllerDeviceSessionId = wireId(91).value,
            controllerClientDeviceId = wireId(92).value), server.url("/").toString(), "fixture", { true }),
        OkHttpClient(), CompanionCommandJournal(temporary.newFolder()), reliablePlaybackRequested = reliable,
        playbackSessionRequested = true, nativeObservationRequested = native, passiveQuiescenceRequested = passive, monotonicMicros = { now.getAndAdd(600) })

    @Test fun passiveQuiescenceOptInIsCapabilityOnlyAndOlderServersKeepNativeSupport() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val modern = client(server, AtomicLong(1_000), reliable = true, native = true, passive = true)
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2, nativeObservationVersion = 1, passiveQuiescenceVersion = 1)))
            assertTrue(modern.capabilities() is CompanionHttpResult.Success)
            assertTrue(modern.passiveQuiescenceAvailable())
            assertTrue(server.takeRequest().path!!.endsWith("&passive_quiescence_version=1"))
            val frame = projection().observation.copy(nativeObservationRevision = 44)
            server.enqueue(response(frame)); assertTrue(modern.publish(frame.fence.incarnation, frame) is CompanionHttpResult.Success)
            assertFalse(server.takeRequest().path!!.contains("passive_quiescence_version"))
            val older = client(server, AtomicLong(1_000), reliable = true, native = true, passive = true)
            server.enqueue(MockResponse().setResponseCode(400))
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2, nativeObservationVersion = 1)))
            assertTrue(older.capabilities() is CompanionHttpResult.Success)
            assertTrue(server.takeRequest().path!!.contains("passive_quiescence_version=1"))
            val fallback = server.takeRequest().path!!
            assertFalse(fallback.contains("passive_quiescence_version")); assertTrue(fallback.contains("native_observation_version=1"))
            assertTrue(older.nativeObservationAvailable()); assertFalse(older.passiveQuiescenceAvailable())
        } finally { server.shutdown() }
    }

    @Test fun nativeHttpSupportSurvivesSocketReconnectAndTransientErrorsWithoutDispatchingOnLegacyBindings() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, AtomicLong(1_000), reliable = true, native = true)
            client.liveProtocol(3)
            server.enqueue(MockResponse().setResponseCode(503))
            assertTrue(client.capabilities() is CompanionHttpResult.Failure)
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2, nativeObservationVersion = 1)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            repeat(2) { assertEquals("/api/v1/companion/connected/capabilities?reliable_transfer_version=2&playback_session_version=1&native_observation_version=1", server.takeRequest().path) }
            assertTrue(client.nativeObservationAvailable()); assertTrue(client.reliableAvailable())
            val frame = projection().copy(observation = projection().observation.copy(nativeObservationRevision = 44))
            server.enqueue(response(frame))
            assertEquals(44L, (client.playback(grant()) as CompanionHttpResult.Success).value.observation!!.nativeObservationRevision)
            assertTrue(server.takeRequest().path!!.endsWith("playback_session_version=1&native_observation_version=1"))
            client.liveProtocol(0)
            assertTrue(client.nativeObservationAvailable()); assertFalse(client.reliableAvailable())
            val count = server.requestCount
            assertEquals(3, client.receiverSocketProtocol()) // Cached support does not need another HTTP success.
            assertEquals(count, server.requestCount)
            server.enqueue(response(frame.observation))
            assertTrue(client.publish(frame.observation.fence.incarnation, frame.observation) is CompanionHttpResult.Success)
            assertTrue(server.takeRequest().path!!.contains("native_observation_version=1"))
            server.enqueue(MockResponse().setResponseCode(503))
            assertTrue(client.capabilities() is CompanionHttpResult.Failure)
            assertTrue(client.nativeObservationAvailable())
            assertTrue(server.takeRequest().path!!.contains("native_observation_version=1"))
            val older = client(server, AtomicLong(1_000), reliable = true, native = true)
            older.liveProtocol(3)
            server.enqueue(MockResponse().setResponseCode(400))
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2)))
            assertTrue(older.capabilities() is CompanionHttpResult.Success)
            assertFalse(older.nativeObservationAvailable()); assertTrue(older.reliableAvailable())
            assertTrue(server.takeRequest().path!!.contains("native_observation_version=1"))
            assertFalse(server.takeRequest().path!!.contains("native_observation_version"))
            val beforeRefusal = server.requestCount
            val refused = older.publish(frame.observation.fence.incarnation, frame.observation) as CompanionHttpResult.Failure
            assertEquals(CompanionDelivery.NotDispatched, refused.delivery)
            assertEquals(beforeRefusal, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun controllerAndOwnRuntimeReadOneProjectionWithoutHostingReliableReceiver() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, AtomicLong(1_000))
            server.enqueue(response(capabilities())); assertTrue(client.capabilities() is CompanionHttpResult.Success)
            assertTrue(client.sessionProjectionAvailable()); assertFalse(client.reliableControllerAvailable())
            client.liveProtocol(1) // This HTTP capability is independent of WebSocket and local executor negotiation.
            server.enqueue(response(projection()))
            val read = (client.playback(grant()) as CompanionHttpResult.Success).value
            assertEquals(projection().observation, read.observation)
            assertEquals(projection().session, read.session)
            assertEquals(1_000L, read.received!!.sentAtUs); assertEquals(1_600L, read.received!!.receivedAtUs)
            assertNull(read.received!!.projection.timeline!!.uncertaintyUs)
            server.enqueue(response(projection()))
            val own = (client.receiverPlayback(ReceiverKey(wireId(91).value, wireId(22).value)) as CompanionHttpResult.Success).value
            assertEquals(projection().session!!.fence(), own.projection.authority().session)
            val paths = (0 until 3).map { server.takeRequest(1, TimeUnit.SECONDS)!!.path }
            assertEquals(listOf("/api/v1/companion/connected/capabilities?playback_session_version=1",
                "/api/v1/companion/connected/grants/${wireId(71).value}/playback?playback_session_version=1",
                "/api/v1/companion/connected/receivers/${wireId(22).value}/playback?playback_session_version=1"), paths)
        } finally { server.shutdown() }
    }

    @Test fun transientCapabilityFailureKeepsNegotiationAndProjectionFailureNeverFallsBackToSplitReads() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, AtomicLong(1_000), reliable = true)
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            server.enqueue(MockResponse().setResponseCode(503))
            assertTrue(client.capabilities() is CompanionHttpResult.Failure)
            assertTrue(client.sessionProjectionAvailable()); assertTrue(client.reliableControllerAvailable())
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            server.enqueue(MockResponse().setResponseCode(404))
            assertTrue(client.playback(grant()) is CompanionHttpResult.Failure)
            assertTrue(client.sessionProjectionAvailable())
            assertEquals(4, server.requestCount)
            repeat(3) { assertEquals("/api/v1/companion/connected/capabilities?reliable_transfer_version=2&playback_session_version=1", server.takeRequest().path) }
            assertTrue(server.takeRequest().path!!.contains("/playback?"))
        } finally { server.shutdown() }
    }

    @Test fun olderServerCanRejectOnlyProjectionOptInWhileRetainingReliableControl() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, AtomicLong(1_000), reliable = true)
            server.enqueue(MockResponse().setResponseCode(400))
            server.enqueue(response(capabilities().copy(reliableTransferVersion = 2, playbackSessionVersion = null)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            assertFalse(client.sessionProjectionAvailable()); assertTrue(client.reliableControllerAvailable())
            assertEquals("/api/v1/companion/connected/capabilities?reliable_transfer_version=2&playback_session_version=1", server.takeRequest().path)
            assertEquals("/api/v1/companion/connected/capabilities?reliable_transfer_version=2", server.takeRequest().path)
        } finally { server.shutdown() }
    }

    @Test fun mismatchedOutputFenceOrClockEpochCannotBecomeAnAcceptedProjection() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, AtomicLong(1_000))
            server.enqueue(response(capabilities())); client.capabilities()
            server.enqueue(response(projection().copy(output = projection().output.copy(fence = snapshot().fence.copy(localGeneration = 99)))))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.playback(grant()) as CompanionHttpResult.Failure).reason)
            server.enqueue(response(projection().copy(timeline = projection().timeline!!.copy(clockId = wireId(83)))))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.playback(grant()) as CompanionHttpResult.Failure).reason)
            assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun timelineMathPreservesPausedStateEpochAndCheckedIntegerPrecision() {
        val timeline = projection().timeline!!
        assertEquals(12_000_017L, timeline.positionAt(timeline.clockId, 117))
        assertEquals(12_000_000L, timeline.copy(ratePpm = 0).positionAt(timeline.clockId, Long.MAX_VALUE))
        assertNull(timeline.positionAt(wireId(83), 117)); assertNull(timeline.positionAt(timeline.clockId, 99))
        assertNull(timeline.copy(positionUs = Long.MAX_VALUE).positionAt(timeline.clockId, 101))
        assertEquals(8_000_000_012_000_000L, timeline.positionAt(timeline.clockId, 8_000_000_000_000_100L))
    }
}
