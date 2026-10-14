package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class QueueBoundaryCaptureTest {
    @get:Rule val temporary = TemporaryFolder()
    private fun boundary() = SubmitQueueBoundary(1, wireId(30), request().issuedAt, request().expiresAt, 2,
        snapshot().expected(), snapshot().copy(state = RuntimeState.Ended), buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject {
            put("command_id", wireId(31).value); put("binding", connectedJson.encodeToJsonElement(ordinary().binding))
            put("local_engine_generation", 4); put("event_sequence", 9); put("position_ms", 30_000); put("duration_ms", 100_000)
            put("terminal", "eof"); put("expected_viewing_revision", 12)
        }) })
    private fun receipt(original: SubmitQueueBoundary) = QueueBoundaryReceipt(1, original.operationId, 1, original.issuedAt, original.expiresAt,
        original.expected, 3, QueueBoundaryChoice.AdvanceNormally, QueueBoundaryState.CompletedNormally, true, null, null, null)

    @Test fun receiverBoundaryAndCommandShareOneDurableStoreButColdAndRetryFactsNeverReturnDirectiveOrOuterReply() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value)
            fun client(session: String = wireId(90).value) = ConnectedCompanionClient(CompanionHttpBinding(authority.copy(serverAuthSessionId = session), server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(root))
            val current = client()
            assertTrue(current.prepare(request()) is CompanionHttpResult.Success)
            val original = boundary()
            val captured = (current.captureQueueBoundary(ReceiverKey(wireId(91).value, wireId(22).value), original) as CompanionHttpResult.Success).value
            assertArrayEquals(connectedJson.encodeToString(original).toByteArray(), captured.originalBytes())
            val fact = receipt(original)
            val prepared = PreparedPlayback.Ordinary(ordinary().binding, 13, 0)
            val permit = QueueBoundaryPermit(wireId(32), original.operationId, original.expiresAt, original.expected, prepared)
            val first = QueueBoundaryReply.Prepare(fact.copy(state = QueueBoundaryState.LoadAuthorized, executionId = permit.executionId), permit)
            val returned = (current.admitQueueBoundaryFacts(captured, first) as CompanionHttpResult.Success).value
            assertEquals(1, returned.getValue("version").jsonPrimitive.int)
            assertEquals(original.operationId.value, returned.getValue("operation_id").jsonPrimitive.content)
            assertTrue(returned.getValue("eof_accepted").jsonPrimitive.boolean)
            assertFalse(returned.containsKey("kind")); assertFalse(returned.containsKey("permit")); assertFalse(returned.containsKey("prepared"))
            val cold = (client().recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            assertEquals(original, cold.original)
            assertEquals(first.receipt, cold.lastReceipt)
            assertEquals(1, (client().recover() as CompanionHttpResult.Success).value.size) // Only the original controller command.
            assertTrue((current.captureQueueBoundary(captured.receiver, original) as CompanionHttpResult.Failure).delivery == CompanionDelivery.NotDispatched)
            assertEquals(CompanionHttpFailure.BindingChanged, (client(wireId(93).value).admitQueueBoundaryFacts(cold, first) as CompanionHttpResult.Failure).reason)
            assertEquals(0, server.requestCount) // No guessed boundary HTTP route or execution installation.
            val disk = root.walkTopDown().filter { it.isFile && it.extension == "json" }.map { it.readText() }.toList()
            assertEquals(2, disk.size)
            assertTrue(disk.none { it.contains("\"permit\"") || it.contains("\"prepared\"") })
        } finally { server.shutdown() }
    }

    @Test fun newerEofAcceptedFactsSurviveDelayedOlderPacketAndConflictingAcceptanceRefuses() {
        val authority = CompanionAuthority("https://server.test", "account", "login", serverAuthSessionId = wireId(90).value,
            controllerDeviceSessionId = wireId(91).value, controllerClientDeviceId = wireId(92).value)
        val root = temporary.newFolder(); val first = CompanionCommandJournal(root); val second = CompanionCommandJournal(root)
        val original = boundary(); first.prepareBoundary(authority, ReceiverKey(wireId(91).value, wireId(22).value), original, connectedJson.encodeToString(original))
        val newer = receipt(original).copy(sequence = 3)
        assertEquals(newer, second.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, newer))
        assertEquals(newer, first.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, newer.copy(sequence = 2, eofAccepted = false)))
        assertEquals(newer, first.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain))
        assertThrows(CompanionJournalConflict::class.java) { first.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, newer.copy(sequence = 4, eofAccepted = false)) }
        assertEquals(newer, CompanionCommandJournal(root).recoverBoundaries(authority).single().lastReceipt)
    }
}
