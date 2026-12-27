package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ReliableTransferWireTest {
    @get:Rule val temporary = TemporaryFolder()
    private fun original() = SubmitReliableTransfer(SubmitTransfer(2, WireUuid(java.util.UUID((java.time.Instant.parse(request().issuedAt).toEpochMilli() shl 16) or 0x7000, Long.MIN_VALUE or 7).toString()), request().issuedAt, request().expiresAt,
        TransferEndpoint(wireId(70), 1, snapshot().expected(), 1),
        TransferEndpoint(wireId(71), 1, snapshot().copy(fence = ReceiverFence(wireId(23), 1, 4), context = null,
            state = RuntimeState.Idle, position = null).expected(), 1), Placement.Now), PlaybackSessionFence(wireId(100), 1),
        RuntimeState.Paused, SemanticTrackPreferences("ja", "en", false), true, null)
    private fun client(server: MockWebServer, journal: CompanionCommandJournal) = ConnectedCompanionClient(
        CompanionHttpBinding(CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value,
            wireId(91).value, wireId(92).value), server.url("/").toString(), "fixture", { true }), OkHttpClient(), journal,
        reliablePlaybackRequested = true)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun capabilities() = ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.Transfer), true, true,
        true, true, 64, 64, 30, 15, 2)

    @Test fun lostMoveAcknowledgementRecoversExactConsentAndOnlyReadsOriginalFacts() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, CompanionCommandJournal(root)); client.liveProtocol(2)
            server.enqueue(reply(capabilities())); assertTrue(client.capabilities() is CompanionHttpResult.Success)
            assertEquals("/api/v1/companion/connected/capabilities?reliable_transfer_version=2", server.takeRequest().path)
            val intent = original(); intent.validate()
            val source = ReceiverKey(wireId(60).value, intent.transfer.source.expected.fence.incarnation.value)
            val destination = ReceiverKey(wireId(61).value, intent.transfer.destination.expected.fence.incarnation.value)
            val prepared = (client.prepareReliableTransfer(intent, source, destination) as CompanionHttpResult.Success).value
            val blocker = PlaybackBlocker(intent.transfer.operationId, wireId(92), intent.transfer.source.expected.fence.incarnation,
                listOf(PlaybackRecoveryAction.WaitForSourceClosure))
            server.enqueue(MockResponse().setResponseCode(503).setBody("""{"error":{"code":"source_pause_unconfirmed","delivery":"uncertain","blocker":${connectedJson.encodeToString(blocker)}}}"""))
            val failed = client.submitTransfer(prepared) as CompanionHttpResult.Failure
            assertEquals(CompanionDelivery.Uncertain, failed.delivery); assertEquals(blocker, failed.blocker)
            val submitted = server.takeRequest(); assertEquals("/api/v1/companion/connected/moves", submitted.path)
            assertArrayEquals(prepared.originalBytes(), submitted.body.readByteArray())
            assertTrue(client.submitTransfer(prepared) is CompanionHttpResult.Failure); assertEquals(2, server.requestCount)
            val restored = client(server, CompanionCommandJournal(root))
            val recovered = (restored.recoverTransfers() as CompanionHttpResult.Success).value.single()
            assertEquals(intent, recovered.reliable); assertArrayEquals(prepared.originalBytes(), recovered.originalBytes())
            val facts = TransferReceipt(1, intent.transfer.operationId, wireId(120), 1, intent.transfer.issuedAt, intent.transfer.expiresAt,
                intent.transfer.source.expected.fence.incarnation, intent.transfer.destination.expected.fence.incarnation, 1, 1,
                TransferState.Accepted, false, false, null, null, null, null, null, null,
                ReliableTransferFacts(PlaybackSession(intent.sourceSession.id, 1, wireId(92), intent.transfer.source.expected.fence.incarnation,
                    intent.transfer.source.expected.context!!, 1), false, intent.desiredState, intent.trackPreferences, TransferRecovery.None))
            server.enqueue(reply(facts)); assertEquals(facts, (restored.transferFacts(recovered) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest().method); assertEquals(3, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun downgradeDisablesReliableSubmissionWithoutBroadeningTheLegacyDecoder() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val active = client(server, CompanionCommandJournal(temporary.newFolder())); active.liveProtocol(1)
            server.enqueue(MockResponse().setResponseCode(400)); server.enqueue(reply(capabilities().copy(reliableTransferVersion = null)))
            assertTrue(active.capabilities() is CompanionHttpResult.Success)
            assertFalse(active.reliableAvailable())
            assertTrue(active.prepareReliableTransfer(original()) is CompanionHttpResult.Failure)
            assertEquals(2, server.requestCount)
            assertEquals("/api/v1/companion/connected/capabilities?reliable_transfer_version=2", server.takeRequest().path)
            assertEquals("/api/v1/companion/connected/capabilities", server.takeRequest().path)
            val legacy = connectedJson.encodeToString(capabilities().copy(reliableTransferVersion = null))
            assertFalse(legacy.contains("reliable_transfer_version"))
            assertTrue(runCatching { connectedJson.decodeFromString<ConnectedServiceCapabilities>(legacy.dropLast(1) + ",\"unexpected\":true}") }.isFailure)
        } finally { server.shutdown() }
    }

    @Test fun separateStartJournalsItsConsentAndFreshIdAndNeverReplaysTheBlockedOperation() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val active = client(server, CompanionCommandJournal(root)); active.liveProtocol(2)
            server.enqueue(reply(capabilities().copy(actions = listOf(ActionKind.PlaySelected))))
            assertTrue(active.capabilities() is CompanionHttpResult.Success); server.takeRequest()
            val operation = original().transfer.operationId
            val expected = snapshot().copy(context = null, state = RuntimeState.Idle, position = null).expected()
            val command = request().copy(operationId = operation, expected = expected, action = Action.PlaySelected(
                StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(111)), StartIntent.Resume), Placement.Now))
            val wrapper = SubmitSeparatePlayback(command, wireId(112), 7, true)
            val receiver = ReceiverKey(wireId(60).value, expected.fence.incarnation.value)
            val frame = CompanionSeparatePlaybackFrame(active.authority, receiver, "original-rejected-play", wrapper.blockerOperationId,
                wrapper.expectedBlockerSequence, expected, 1, CompanionReadFence(active.authority, 1, 1))
            assertTrue(active.prepareSeparatePlayback(wrapper.copy(acknowledgePreviousOutputMayContinue = false), frame) is CompanionHttpResult.Failure)
            val prepared = (active.prepareSeparatePlayback(wrapper, frame) as CompanionHttpResult.Success).value
            server.enqueue(MockResponse().setResponseCode(503))
            assertEquals(CompanionDelivery.Uncertain, (active.submit(prepared) as CompanionHttpResult.Failure).delivery)
            val submitted = server.takeRequest()
            assertEquals("/api/v1/companion/connected/separate-starts", submitted.path)
            assertEquals(wrapper, connectedJson.decodeFromString<SubmitSeparatePlayback>(submitted.body.readUtf8()))
            assertTrue(active.submit(prepared) is CompanionHttpResult.Failure)
            val recovered = (client(server, CompanionCommandJournal(root)).recover() as CompanionHttpResult.Success).value.single()
            assertEquals(command, recovered.original); assertEquals(wrapper, recovered.separateIntent)
            assertNotEquals(wrapper.blockerOperationId, recovered.original.operationId)
            assertEquals(2, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun busyRejectionsKeepTheirExactBlockerAndNeverTurnRefreshOrRecoveryIntoAnotherPlaybackIntent() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val active = client(server, CompanionCommandJournal(temporary.newFolder())); active.liveProtocol(2)
            server.enqueue(reply(capabilities().copy(actions = listOf(ActionKind.PlaySelected))))
            assertTrue(active.capabilities() is CompanionHttpResult.Success); server.takeRequest()
            val blocked = PlaybackBlocker(wireId(112), wireId(113), wireId(114), listOf(PlaybackRecoveryAction.WaitForSourceClosure), 7)
            val cases = listOf(null, blocked, blocked.copy(recoveryActions = listOf(PlaybackRecoveryAction.WaitForDestinationClosure)),
                blocked.copy(recoveryActions = listOf(PlaybackRecoveryAction.ChooseFreshPlayback)),
                blocked.copy(recoveryActions = listOf(PlaybackRecoveryAction.ConfirmReplacement)))
            for ((index, blocker) in cases.withIndex()) {
                val base = original().transfer.operationId.let { java.util.UUID.fromString(it.value) }
                val id = WireUuid(java.util.UUID(base.mostSignificantBits, base.leastSignificantBits + index).toString())
                val wire = request().copy(operationId = id, action = Action.PlaySelected(
                    StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(111)), StartIntent.Resume), Placement.Now))
                val target = CompanionTarget(ReceiverKey(wireId(60).value, wire.expected.fence.incarnation.value), "Fixture", CompanionPlatform.AndroidTv, 10_000)
                val selection = CompanionSelection(active.authority, target, wire.grantId.value, wire.grantRevision, 10_000, emptySet())
                val operation = CompanionOperation(id.value, active.authority, 1, selection, null, null, null, null,
                    CompanionCommand.PlayItem(CompanionStartTarget.Movie(wireId(111).value, CompanionStartIntent.Resume),
                        com.ferrex.android.core.companion.Placement.Now), null, 1)
                val body = """{"error":{"code":"receiver_busy","delivery":"rejected"${blocker?.let { ",\"blocker\":${connectedJson.encodeToString(it)}" } ?: ""}}}"""
                server.enqueue(MockResponse().setResponseCode(409).setBody(body))
                val completion = kotlinx.coroutines.CompletableDeferred<CompanionReceipt>()
                val transport = ConnectedOperationTransport(this, active, capture = { wire })
                transport.submit(operation) { completion.complete(it) }
                val receipt = kotlinx.coroutines.withTimeout(5_000) { completion.await() }
                assertEquals(CompanionOperationStatus.Rejected, receipt.status)
                assertEquals(id.value, receipt.operationId)
                assertEquals(blocker, receipt.failure!!.blocker)
                assertEquals("receiver_busy", receipt.failure.reasonCode)
                assertEquals(if (index in 1..3) CompanionProblemKind.PreviousPlaybackUnresolved else CompanionProblemKind.ReceiverBusy, receipt.failure.kind)
                assertEquals(when (index) { 3 -> CompanionRecoveryAction.StartSeparately; 4 -> CompanionRecoveryAction.ChooseDevice; else -> CompanionRecoveryAction.Refresh }, receipt.failure.recovery)
                val sent = server.takeRequest(); assertEquals("POST", sent.method)
                assertEquals("/api/v1/companion/connected/commands?reliable_transfer_version=2", sent.path)
                assertEquals(wire, connectedJson.decodeFromString<SubmitCommand>(sent.body.readUtf8()))
                assertEquals(index + 2, server.requestCount) // Neither a blocker GET nor a replacement POST was inferred.
            }
        } finally { server.shutdown() }
    }

    @Test fun httpCapabilityNegotiatesCommandsAndAuthorityReadsBeforeWelcomeAndAfterLegacyWelcome() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            for ((supported, live) in listOf(false to 0, true to 0, true to 1)) {
                val active = client(server, CompanionCommandJournal(temporary.newFolder())); active.liveProtocol(live)
                server.enqueue(reply(capabilities().copy(actions = listOf(ActionKind.Seek), reliableTransferVersion = if (supported) 2 else null)))
                assertTrue(active.capabilities() is CompanionHttpResult.Success); server.takeRequest()
                val prepared = (active.prepare(request()) as CompanionHttpResult.Success).value
                server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":{"code":"receiver_busy","delivery":"rejected"}}"""))
                assertTrue(active.submit(prepared) is CompanionHttpResult.Failure)
                val sent = server.takeRequest()
                assertEquals("/api/v1/companion/connected/commands" + if (supported) "?reliable_transfer_version=2" else "", sent.path)
                assertEquals(supported, active.reliableControllerAvailable()); assertFalse(active.reliableAvailable())
                // Its own authority is a plain HTTP read; only the capability gates it, not the socket.
                val count = server.requestCount
                if (supported) server.enqueue(MockResponse().setResponseCode(404))
                assertTrue(active.receiverAuthority(ReceiverKey(active.authority.controllerDeviceSessionId!!, wireId(22).value)) is CompanionHttpResult.Failure)
                if (supported) assertEquals("/api/v1/companion/connected/receivers/${wireId(22).value}/authority", server.takeRequest().path)
                assertEquals(count + if (supported) 1 else 0, server.requestCount)
                assertArrayEquals(prepared.originalBytes(), sent.body.readByteArray())
            }
            assertEquals(8, server.requestCount)
        } finally { server.shutdown() }
    }

    @Test fun replacementConsentMustMatchTheExactDestinationSessionFrameAndQueue() {
        val start = original(); val busy = start.transfer.destination.copy(expected = start.transfer.destination.expected.copy(context = ordinary()))
        val transfer = start.transfer.copy(destination = busy)
        val consent = ReplacePlaybackConsent(PlaybackSessionFence(wireId(130), 4), busy.expected, busy.expectedQueueRevision)
        start.copy(transfer = transfer, replacement = consent).validate()
        assertTrue(runCatching { start.copy(transfer = transfer).validate() }.isFailure)
        assertTrue(runCatching { start.copy(transfer = transfer, replacement = consent.copy(expectedQueueRevision = 9)).validate() }.isFailure)
    }
}
