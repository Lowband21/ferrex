package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.util.concurrent.TimeUnit

class TransferAuthorityRetirementTest {
    @get:Rule val temporary = TemporaryFolder()
    private enum class Outcome { Retired, WaitingForSource, DestinationIssued, Legacy }
    @Test fun expiredUncommittedMoveRetiresItsControllerFenceWithoutErasingUnknownSourceHistory() = exercise(Outcome.Retired)
    @Test fun expiredMoveWaitingForSourceClosureStillBlocksBothParticipants() = exercise(Outcome.WaitingForSource)
    @Test fun expiredIssuedDestinationStaysUncertainDespiteFreshPlaybackAdvice() = exercise(Outcome.DestinationIssued)
    @Test fun legacyExpiryWithAnIssuedSourceHasNoRetirementProof() = exercise(Outcome.Legacy)

    private fun exercise(outcome: Outcome) = runBlocking {
        val f = Fixture(temporary.newFolder(), this, outcome == Outcome.Legacy)
        try {
            f.negotiate()
            f.server.enqueue(reply(f.uncertain))
            val sent = f.controller.request(CompanionCommand.Transfer(f.destinationGrant, f.sourceGrant, f.observation))
            assertEquals(CompanionOperationStatus.Unknown, withContext(Dispatchers.IO) { sent.get(5, TimeUnit.SECONDS) }.status)
            val post = f.server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("POST", post.method)
            if (outcome == Outcome.Legacy) assertEquals(f.transfer, connectedJson.decodeFromString<SubmitTransfer>(post.body.clone().readUtf8()))
            else assertEquals(f.intent, connectedJson.decodeFromString<SubmitReliableTransfer>(post.body.clone().readUtf8()))
            val original = f.recovered()
            assertEquals(CompanionJournalPhase.Uncertain, original.phase)
            assertFalse(CompanionController.canRequest(f.controller.state.value, CompanionCommand.Pause, 100))

            val facts = f.uncertain.copy(sequence = 5, state = TransferState.Expired,
                ownershipCommitted = outcome == Outcome.DestinationIssued,
                destinationExecutionId = wireId(51).takeIf { outcome == Outcome.DestinationIssued },
                reliable = f.uncertain.reliable?.let { reliable -> reliable.copy(
                    recovery = if (outcome == Outcome.WaitingForSource) TransferRecovery.WaitForSourceClosure else TransferRecovery.ChooseFreshPlayback,
                    session = if (outcome == Outcome.DestinationIssued) reliable.session.copy(ownershipRevision = 2,
                        ownerIncarnation = f.intent.transfer.destination.expected.fence.incarnation) else reliable.session) })
            f.server.enqueue(reply(facts))
            assertTrue(f.controller.readback(f.intent.transfer.operationId.value))
            withTimeout(5000) { while (f.controller.state.value.operation?.serverSequence != 5L) delay(5) }
            val get = f.server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("GET", get.method)
            assertEquals("/api/v1/companion/connected/transfers/${original.operationId.value}", get.path)
            val retired = outcome == Outcome.Retired
            val active = f.controller.state.value.operation!!
            assertEquals(if (retired) CompanionOperationStatus.Superseded else CompanionOperationStatus.Unknown, active.status)
            assertNull(active.transferCompletion)
            assertEquals(f.source.key, f.controller.state.value.destination!!.key)
            assertEquals(f.observation, f.controller.state.value.observation)
            assertEquals(retired, CompanionController.canRequest(f.controller.state.value, CompanionCommand.Pause, 100))
            assertEquals(retired, CompanionController.canRequest(f.controller.state.value,
                CompanionCommand.Transfer(f.destinationGrant, f.sourceGrant, f.observation), 100))
            assertEquals(if (retired) CompanionRecoveryAction.ChooseDevice else CompanionRecoveryAction.CheckOriginal, active.failure!!.recovery)
            if (retired) { assertNull(f.controller.state.value.activeMoveOwner()); assertNull(f.controller.state.value.pendingMoveSource()) }

            val restored = f.recovered(f.client())
            assertEquals(if (retired) CompanionJournalPhase.Retired else CompanionJournalPhase.Uncertain, restored.phase)
            assertArrayEquals(original.originalBytes(), restored.originalBytes())
            assertEquals(original.operationId, restored.operationId)
            assertEquals(facts, restored.lastReceipt)
            assertEquals(wireId(50), restored.lastReceipt!!.sourceExecutionId)
            assertNull(restored.lastReceipt.sourceFailedBeforeEffect)
            assertFalse(restored.lastReceipt.sourceOwnershipVerifiedAtClose)
            assertEquals(3, f.server.requestCount) // Negotiation, one move, one readback. No retry or fresh start.
            if (retired) {
                val reopened = f.uncertain.copy(sequence = 6, state = TransferState.SourcePauseAuthorized)
                f.server.enqueue(reply(reopened))
                assertEquals(CompanionHttpFailure.InvalidResponse, (f.client.transferFacts(restored) as CompanionHttpResult.Failure).reason)
                assertEquals(CompanionJournalPhase.Retired, f.recovered().phase)
                assertEquals(facts, f.recovered().lastReceipt)
            }
        } finally { f.server.shutdown() }
    }

    private class Fixture(val root: java.io.File, scope: CoroutineScope, private val legacy: Boolean) {
        val server = MockWebServer().apply { start() }
        val client = client()
        val intent = SubmitReliableTransfer(SubmitTransfer(2,
            WireUuid(java.util.UUID((java.time.Instant.parse(request().issuedAt).toEpochMilli() shl 16) or 0x7000, Long.MIN_VALUE or 7).toString()),
            request().issuedAt, request().expiresAt, TransferEndpoint(wireId(70), 1, snapshot().expected(), 1),
            TransferEndpoint(wireId(71), 1, snapshot().copy(fence = ReceiverFence(wireId(23), 1, 4), context = null,
                state = RuntimeState.Idle, position = null).expected(), 1), Placement.Now), PlaybackSessionFence(wireId(100), 1),
            RuntimeState.Paused, SemanticTrackPreferences("en", null, true), true, null)
        val transfer = intent.transfer.copy(version = if (legacy) 1 else 2)
        val uncertain = TransferReceipt(1, intent.transfer.operationId, wireId(120), 3, intent.transfer.issuedAt, intent.transfer.expiresAt,
            intent.transfer.source.expected.fence.incarnation, intent.transfer.destination.expected.fence.incarnation, 1, 1,
            TransferState.SourcePauseUnknown, false, false, wireId(50), null, null, null, null, null,
            ReliableTransferFacts(PlaybackSession(intent.sourceSession.id, 1, wireId(92), intent.transfer.source.expected.fence.incarnation,
                intent.transfer.source.expected.context!!, 1), true, intent.desiredState, intent.trackPreferences, TransferRecovery.WaitForSourceClosure).takeUnless { legacy })
        private val capabilities = CompanionCapability.entries.toSet()
        val source = CompanionTarget(ReceiverKey(wireId(60).value, intent.transfer.source.expected.fence.incarnation.value),
            "Phone", CompanionPlatform.AndroidPhone, 10000, capabilities)
        private val destination = CompanionTarget(ReceiverKey(wireId(61).value, intent.transfer.destination.expected.fence.incarnation.value),
            "Desktop", CompanionPlatform.Iced, 10000, capabilities)
        val sourceGrant = CompanionSelection(client.authority, source, wireId(70).value, 1, 10000, capabilities)
        val destinationGrant = CompanionSelection(client.authority, destination, wireId(71).value, 1, 10000, capabilities)
        val observation = CompanionObservation(source.key, 5, "viewing", 1, 3, "context", "Fixture", status = CompanionPlaybackStatus.Paused,
            positionMillis = 12000, durationMillis = 100000, observedAtMillis = 100, freshUntilMillis = 10000,
            capabilities = capabilities, queueRevision = 1, localGeneration = 4, logicalSession = intent.sourceSession)
        private val transport = ConnectedTransferTransport(scope, client, { transfer },
            confirmed = { _, _ -> error("Expired moves cannot follow a destination") }, followCurrent = { true }, captureReliable = { _, _ -> intent })
        val controller = CompanionController(transport, { 100 }, { intent.transfer.operationId.value })
        fun client() = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'),
            "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(root), reliablePlaybackRequested = !legacy)
        suspend fun recovered(active: ConnectedCompanionClient = client) = (active.recoverTransfers() as CompanionHttpResult.Success).value.single()
        suspend fun negotiate() {
            client.liveProtocol(2)
            server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.Transfer), true, true, true, true, 64, 64, 30, 15, 2)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            controller.bindAuthority(client.authority)
            assertTrue(controller.publishTargets(controller.readFence()!!, listOf(source, destination)))
            val choice = controller.chooseDestination(source.key)!!
            assertTrue(controller.publishSelection(choice, sourceGrant)); assertTrue(controller.publishObservation(choice, observation))
        }
    }
    companion object {
        private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    }
}
