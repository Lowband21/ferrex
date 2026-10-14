@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path

class ServiceReceiverSessionTest {
    @Test fun factoryValueCannotPublishBeforeEnrollmentOrAfterFenceEvenWhenItsEndpointRemainsCurrent() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "service-admission-")
        val changes = MutableStateFlow(0)
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes, { error("No media allocation during publication") }, ownerScope = backgroundScope)
        var session: ServiceReceiverSession? = null
        try {
            val facts = ReceiverEnrollmentFacts(rxEndpoint(), ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            val bound = ServiceReceiverSession(host, rxScope(), facts, ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined),
                backgroundScope, { true }, { 100 }, null, { null })
            session = bound; runCurrent()
            assertNull(bound.publicationSnapshot())
            assertNull(bound.authorizationSnapshot())
            assertTrue(bound.executor.initialize())
            assertNotNull(bound.publicationSnapshot())
            bound.executor.fence()
            assertNull(bound.publicationSnapshot())
            assertNull(bound.authorizationSnapshot())
            assertEquals(0L, bound.executor.drain().dispatchBarrier)
        } finally { session?.closePublication(); host.close(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }

    @Test fun actualFullAndDeviceIdentityFenceFreshAdmissionBeforeConsumptionAndTheMatchingHandoffIsConsumedOnlyOnce() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "service-binding-")
        val changes = MutableStateFlow(0)
        var loads = 0
        val host = PlaybackSessionHost({ error("No legacy authority") }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null // Unsupported native engine must stay Unknown, never BeforeEffect.
                override val positionMs = 0L
                override val durationMs = 0L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { loads++ }
                override fun listen(value: SessionPlayer.Events) {}
                override fun release() {}
            }
        }, ownerScope = backgroundScope)
        var session: ServiceReceiverSession? = null
        try {
            val endpoint = rxEndpoint()
            val transport = object : OrdinaryViewingTransport {
                override val scope = endpoint
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> = error("No Begin from receiver binding")
                override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> = error("No observation from receiver binding")
            }
            val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
            val ordinary = OrdinaryPlaybackOwner(host, endpoint, transport, OrdinaryViewingFileStore({ root.resolve("watch") }, Dispatchers.Unconfined),
                backgroundScope, changes, { true }, { _, _ -> true }, { issued, position ->
                    ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/unused", position ?: 60000, 60))
                }, { 60000 }, {}, {})
            val store = ReceiverExecutionFileStore({ root.resolve("execution") }, Dispatchers.Unconfined)
            val facts = ReceiverEnrollmentFacts(endpoint, ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:30Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T12:00:00Z")
            var current = true
            val bound = ServiceReceiverSession(host, rxScope(), facts, store, backgroundScope, { current }, { 100 }, ordinary, { route }, { true })
            session = bound; assertTrue(bound.executor.initialize()); runCurrent()
            val idle = bound.authorizationSnapshot()!!.snapshot
            val action = Action.PlaySelected(StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, rxId(10)), StartIntent.Resume),
                com.ferrex.android.core.companion.wire.Placement.Now)
            val delivered = CommandReceipt(1, rxId(13), 1, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", idle.expected(), action, Execution.Pending, null, null, null)
            assertNotNull(bound.allocateIdle(CommandDelivery(1, delivered, "digest")))
            assertNull(bound.publicationSnapshot())
            val captured = bound.authorizationSnapshot()!!
            val prepared = com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(
                binding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding, initialViewingRevision = 13, resumePositionMs = 60000)
            val permit = ExecutionPermit(rxId(12), rxId(13), "2026-10-14T12:00:15Z", captured.snapshot.expected(), action, prepared)
            val authority = CompanionAuthority(endpoint.serverOrigin, endpoint.accountId.value, "same-logical-login", "publication",
                endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
            fun fresh(value: CompanionAuthority) = FreshReceiverAuthorization.captured(value, permit, "digest",
                connectedJson.encodeToString(AuthorizeCommand("digest", captured.snapshot)), connectedJson.encodeToString(permit), idle.expected(), { true },
                ReceiverAuthorizationPurpose.IdleOrdinaryLoad)
            val otherFull = fresh(authority.copy(serverAuthSessionId = rxId(16).value))
            assertNull(bound.enqueueFresh(otherFull, captured, 1000).await())
            assertNotNull(otherFull.takeForExecutor()) // Wrong Runtime scope did not consume another Full session's capability.
            val otherDevice = fresh(authority.copy(controllerDeviceSessionId = rxId(17).value))
            assertNull(bound.enqueueFresh(otherDevice, captured, 1000).await())
            assertNotNull(otherDevice.takeForExecutor())
            assertEquals(0L, store.read(rxScope()).lastDispatchSequence)
            current = false
            val stale = fresh(authority)
            assertNull(bound.enqueueFresh(stale, captured, 1000).await())
            assertNull(bound.publicationSnapshot())
            current = true
            val matching = fresh(authority)
            val result = bound.enqueueFresh(matching, captured, 1000); runCurrent()
            val record = result.await()!!
            assertEquals(ReceiverExecutionStage.Unknown, record.stage)
            assertEquals(idle.expected(), record.originalExpected)
            assertNull(bound.enqueueFresh(matching, captured, 1000).await())
            assertEquals(1L, store.read(rxScope()).lastDispatchSequence)
            assertEquals(0, loads)
            assertFalse(bound.confirmStarted(record, delivered.copy(execution = Execution.Observed, executionId = permit.executionId,
                observed = ObservedEffect.Started(com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary(prepared.binding), null))))
            bound.executor.fence(); bound.executor.drain()
        } finally { session?.closePublication(); host.close(); root.toFile().deleteRecursively(); Dispatchers.resetMain() }
    }
}
