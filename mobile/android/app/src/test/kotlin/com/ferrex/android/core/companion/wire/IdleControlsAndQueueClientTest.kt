package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class IdleControlsAndQueueClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt; private val until = request().expiresAt
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    @Test fun realIdleVolumeAndFutureQueueIntentsNeedNoSyntheticBindingAndPreserveEntryIdentityAndQueueCas() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
            val actions = listOf(ActionKind.Play, ActionKind.Pause, ActionKind.Seek, ActionKind.SetVolume, ActionKind.SetMuted, ActionKind.SelectAudio,
                ActionKind.SelectSubtitle, ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)
            server.enqueue(reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), actions, true, true, true, false, 64, 64, 30, 15)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            var idle = snapshot().copy(context = null, state = RuntimeState.Idle, position = null, capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), actions))
            var op = 1
            fun receipt(action: Action) = CommandReceipt(1, id(op++), 1, at, until, idle.expected(), action, Execution.Pending, null, null, null)
            val before = server.requestCount
            for (action in listOf<Action>(Action.Play, Action.Pause, Action.Seek(1), Action.SelectAudio("audio:1"), Action.SelectSubtitle(null))) {
                val rejected = receipt(action)
                assertEquals(CompanionHttpFailure.InvalidRequest, (client.authorizeReceiver(CommandDelivery(1, rejected, "a".repeat(64)), idle) as CompanionHttpResult.Failure).reason)
            }
            assertEquals(before, server.requestCount)
            for (action in listOf<Action>(Action.SetVolume(600), Action.SetMuted(true))) {
                val pending = receipt(action); val delivery = CommandDelivery(1, pending, "a".repeat(64))
                val permit = ExecutionPermit(wireId(200 + op), pending.operationId, until, idle.expected(), action, null)
                server.enqueue(reply(permit)); val token = (client.authorizeReceiver(delivery, idle) as CompanionHttpResult.Success).value
                val authorization = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertNull(connectedJson.decodeFromString<AuthorizeCommand>(authorization.body.readUtf8()).snapshot.context)
                assertEquals(ReceiverAuthorizationPurpose.Control, token.purpose); assertNull(token.permit.prepared); assertNotNull(token.takeForExecutor())
                val volume = when (action) { is Action.SetVolume -> PlayerVolume(action.level, idle.volume!!.muted); is Action.SetMuted -> PlayerVolume(idle.volume!!.level, action.muted); else -> error("Wrong fixture") }
                val actual = idle.copy(sequence = idle.sequence + 1, volume = volume)
                val packet = ObservedCommand(permit.executionId, null, ObservedEffect.Volume(volume), actual)
                server.enqueue(reply(pending.copy(sequence = 3, execution = Execution.Observed, executionId = permit.executionId, observed = packet.effect)))
                assertTrue(client.observeReceiver(delivery, permit, packet) is CompanionHttpResult.Success)
                val posted = connectedJson.decodeFromString<ObservedCommand>(server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
                assertNull(posted.snapshot.context); assertNull(posted.snapshot.position); assertNull(posted.progress)
                idle = actual
            }
            val target = StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume)
            val entries = mutableListOf<QueueEntry>()
            suspend fun submitQueue(action: Action, entry: WireUuid, revision: Long): CommandReceipt {
                val pending = receipt(action)
                val request = SubmitCommand(1, pending.operationId, at, until, wireId(21), 2, pending.expected, action)
                val captured = (client.prepare(request, ReceiverKey(wireId(60).value, wireId(22).value)) as CompanionHttpResult.Success).value
                val observed = pending.copy(sequence = 2, execution = Execution.Observed, observed = ObservedEffect.QueueChanged(revision, entry))
                server.enqueue(reply(observed)); assertEquals(observed, (client.submit(captured) as CompanionHttpResult.Success).value)
                val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/commands", posted.path)
                assertNull(connectedJson.decodeFromString<SubmitCommand>(posted.body.readUtf8()).expected.context)
                assertNull(observed.executionId)
                if (action is Action.PlaySelected) entries += QueueEntry(entry, request.operationId, target)
                return observed
            }
            submitQueue(Action.PlaySelected(target, Placement.Next), wireId(301), 2)
            submitQueue(Action.PlaySelected(target, Placement.Next), wireId(302), 3)
            assertEquals(2, entries.size); assertNotEquals(entries[0].entryId, entries[1].entryId); assertNotEquals(entries[0].operationId, entries[1].operationId)
            val moved = submitQueue(Action.QueueMove(entries[0].entryId, null, 3), entries[0].entryId, 4)
            assertEquals(ObservedEffect.QueueChanged(4, entries[0].entryId), moved.observed)
            val ordered = listOf(entries[1], entries[0])
            val grant = ConnectedGrant(wireId(21), 2, wireId(20), wireId(22), until, actions)
            server.enqueue(reply(QueueSnapshot(1, 4, ordered, emptyList(), null, false))); server.enqueue(reply(idle))
            val queue = ConnectedQueuePort(client).read(grant, idle)!!
            val queueGet = server.takeRequest(1, TimeUnit.SECONDS)!!; val bracket = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("GET", queueGet.method); assertEquals("GET", bracket.method)
            assertEquals(ordered, queue.originalQueue!!.entries); assertEquals(idle.expected(), queue.expected)
            val staleAction = Action.QueueRemove(entries[1].entryId, 3); val stalePending = receipt(staleAction)
            val staleRequest = SubmitCommand(1, stalePending.operationId, at, until, wireId(21), 2, stalePending.expected, staleAction)
            val stale = (client.prepare(staleRequest) as CompanionHttpResult.Success).value
            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"status":"error","message":"queue changed","error":{"code":"queue_changed"}}"""))
            assertTrue(client.submit(stale) is CompanionHttpResult.Failure); server.takeRequest(1, TimeUnit.SECONDS)
            submitQueue(Action.QueueRemove(entries[1].entryId, 4), entries[1].entryId, 5)
            server.enqueue(reply(QueueSnapshot(1, 5, listOf(entries[0]), emptyList(), null, false))); server.enqueue(reply(idle))
            val remaining = ConnectedQueuePort(client).read(grant, idle)!!
            server.takeRequest(1, TimeUnit.SECONDS); server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(listOf(entries[0]), remaining.originalQueue!!.entries)
            assertTrue((client.recover() as CompanionHttpResult.Success).value.isEmpty())
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.all { !it.readText().contains("viewing_id") && !it.readText().contains("\"permit\"") })
        } finally { server.shutdown() }
    }
}
