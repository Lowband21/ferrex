package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectedQueuePortTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun authority(server: MockWebServer) = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
        wireId(90).value, wireId(91).value, wireId(92).value)
    private fun client(server: MockWebServer, native: Boolean = false, modern: Boolean = false) = ConnectedCompanionClient(
        CompanionHttpBinding(authority(server), server.url("/").toString(), "fixture", { true }), OkHttpClient(),
        CompanionCommandJournal(temporary.newFolder()), nativeObservationRequested = native,
        reliablePlaybackRequested = modern, playbackSessionRequested = modern, monotonicMicros = { 1000 })

    @Test fun stampedQueueReadRetainsOriginalCursorAndRejectsEveryChangedNativeFact() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, true, true)
            server.enqueue(reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer), true, true, true, true,
                64, 64, 30, 15, reliableTransferVersion = 2, nativeObservationVersion = 1, playbackSessionVersion = 1)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success)
            assertTrue(client.nativeObservationAvailable())
            val before = snapshot().copy(nativeObservationRevision = 42)
            val later = before.copy(sequence = before.sequence + 1)
            val queue = QueueSnapshot(1, 3, emptyList(), emptyList(), null, false)
            val grant = ConnectedGrant(wireId(21), 1, wireId(70), wireId(22), request().expiresAt, emptyList())
            fun observed(after: ReceiverSnapshot, queueRevision: Long = queue.revision): MockResponse {
                val session = PlaybackSession(wireId(99), 1, wireId(3), after.fence.incarnation, after.context!!, queueRevision)
                return reply(SessionPlaybackProjection(1, session, PlaybackOutputBinding(wireId(3), after.fence.incarnation,
                    null, after.fence, 1), after, null, null, PlaybackClockSample(wireId(98), 100, 200)))
            }
            server.enqueue(reply(queue)); server.enqueue(observed(later))
            val facts = ConnectedQueuePort(client).read(grant, before)!!
            assertEquals(before.expected(), facts.expected)
            assertEquals(queue, facts.originalQueue)
            val changed = listOf(
                later.copy(nativeObservationRevision = 43), later.copy(nativeObservationRevision = null),
                later.copy(fence = later.fence.copy(controlEpoch = later.fence.controlEpoch + 1)),
                later.copy(fence = later.fence.copy(localGeneration = later.fence.localGeneration + 1)),
                later.copy(fence = later.fence.copy(incarnation = wireId(23))),
                later.copy(context = ordinary().copy(binding = ordinary().binding.copy(revision = ordinary().binding.revision + 1))),
                later.copy(state = RuntimeState.Paused), later.copy(position = later.position!!.copy(positionMs = 1)),
                later.copy(volume = PlayerVolume(1, false)), later.copy(capabilities = later.capabilities.copy(actions = listOf(ActionKind.Seek))),
                later.copy(audioTracks = later.audioTracks.map { it.copy(label = "Changed track") }),
                later.copy(selectedSubtitle = later.subtitleTracks.single().id),
                later.copy(sequence = before.sequence - 1),
            )
            for (after in changed) {
                server.enqueue(reply(queue)); server.enqueue(observed(after))
                assertNull("A changed native fact must not borrow the original queue: $after", ConnectedQueuePort(client).read(grant, before))
            }
            server.enqueue(reply(queue)); server.enqueue(observed(later, 4))
            assertNull(ConnectedQueuePort(client).read(grant, before))
        } finally { server.shutdown() }
    }

    @Test fun queueReadRefusesChangedPlaybackAndNeverLooksUpRevokedLabelsOrAdvancesBoundary() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server)
            val titles = AtomicInteger()
            val port = ConnectedQueuePort(client, CompanionQueueDisplayCache { titles.incrementAndGet(); "private cached title" })
            val grant = ConnectedGrant(wireId(21), 1, wireId(70), wireId(22), request().expiresAt, emptyList())
            val queue = QueueSnapshot(1, 3, listOf(QueueEntry(wireId(100), wireId(20), StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Episode, wireId(2)), StartIntent.Resume))),
                listOf(wireId(100)), ContextKind.PersonalChannel, true)
            server.enqueue(reply(queue))
            server.enqueue(reply(snapshot().copy(sequence = 6)))
            assertNull(port.read(grant, snapshot()))
            assertEquals(0, titles.get())
            // A stamp arriving without negotiation cannot relax the legacy sequence fence.
            val unnegotiated = snapshot().copy(nativeObservationRevision = 42)
            server.enqueue(reply(queue)); server.enqueue(reply(unnegotiated.copy(sequence = 6)))
            assertNull(port.read(grant, unnegotiated))
            server.enqueue(reply(queue)); server.enqueue(reply(snapshot()))
            val facts = port.read(grant, snapshot())!!
            assertEquals(snapshot().expected(), facts.expected)
            assertEquals(listOf(CompanionOneOff(wireId(100).value, "Unavailable item", false)), facts.entries)
            assertEquals(CompanionContinuation.PersonalChannel, facts.continuation)
            assertTrue(facts.boundaryPending)
            assertEquals(0, titles.get())
            repeat(6) { assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method) }
            assertEquals(6, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun serverConfirmedEnqueueWithoutNativeExecutionSettlesButNeverRewritesPlaybackOrOptimisticQueue() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val client = client(server)
            server.enqueue(reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)))
            client.capabilities()
            val submitted = request().copy(action = Action.PlaySelected(StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(101)), StartIntent.Resume), Placement.Next))
            val receipt = CommandReceipt(1, submitted.operationId, 1, submitted.issuedAt, submitted.expiresAt, submitted.expected, submitted.action,
                Execution.Observed, null, ObservedEffect.QueueChanged(2, wireId(100)), null)
            server.enqueue(reply(receipt))
            val transport = ConnectedOperationTransport(scope, client) { operation -> captureConnectedCommand(operation, submitted.expected, submitted.issuedAt, submitted.expiresAt) }
            val now = 1000L
            val controller = CompanionController(transport, { now }, { wireId(20).value })
            controller.bindAuthority(authority(server))
            val target = CompanionTarget(ReceiverKey(wireId(60).value, wireId(22).value), "TV", CompanionPlatform.AndroidTv, 10_000, setOf(CompanionCapability.PlayNext, CompanionCapability.RemoveOneOff))
            controller.publishTargets(controller.readFence()!!, listOf(target))
            val fence = controller.chooseDestination(target.key)!!
            controller.publishSelection(fence, CompanionSelection(authority(server), target, wireId(21).value, 2, 10_000, target.capabilities))
            val playing = CompanionObservation(target.key, 5, wireId(1).value, 6, 3, "actual-context", "Series", status = CompanionPlaybackStatus.Playing,
                positionMillis = 30_000, durationMillis = 100_000, observedAtMillis = now, freshUntilMillis = 8000, capabilities = target.capabilities, localGeneration = 4)
            controller.publishObservation(fence, playing)
            assertEquals(CompanionOperationStatus.Observed, controller.request(CompanionCommand.PlayItem(CompanionStartTarget.Movie(wireId(101).value, CompanionStartIntent.Resume), com.ferrex.android.core.companion.Placement.Next)).get(5, TimeUnit.SECONDS).status)
            assertEquals(playing, controller.state.value.observation)
            assertTrue((client.recover() as CompanionHttpResult.Success).value.isEmpty())
            assertTrue(controller.publishQueue(fence, target.key, playing.sessionId, 2, listOf(CompanionOneOff(wireId(100).value, "Movie")), CompanionContinuation.PersonalChannel, true))
            assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.RemoveOneOff(wireId(100).value), now))
            assertTrue(controller.publishQueue(fence, target.key, playing.sessionId, 2, listOf(CompanionOneOff(wireId(100).value, "Unavailable item", false)), CompanionContinuation.PersonalChannel, false))
            assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.RemoveOneOff(wireId(100).value), now))
            assertEquals(CompanionPlaybackStatus.Playing, controller.state.value.observation!!.status)
            assertEquals(2, server.requestCount)
        } finally { scope.cancel(); server.shutdown() }
    }
}
