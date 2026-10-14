package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ChannelRecoveryClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt; private val until = request().expiresAt
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private fun empty(generation: Long = 4, sequence: Long = 5) = snapshot().copy(fence = snapshot().fence.copy(localGeneration = generation), sequence = sequence,
        context = null, position = null, state = RuntimeState.Idle, capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected)))
    private fun request(n: Int) = SubmitCommand(1, id(n), at, until, wireId(21), 2, empty().expected(), Action.PlaySelected(StartTarget.FiniteChannel(wireId(101)), Placement.Now))
    private fun receipt(request: SubmitCommand) = CommandReceipt(1, request.operationId, 1, at, until, request.expected, request.action, Execution.Pending, null, null, null)
    private val target = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
    private fun receiver() = ReceiverKey(wireId(60).value, wireId(22).value)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun client(server: MockWebServer, root: java.io.File, session: Int = 90) = ConnectedCompanionClient(CompanionHttpBinding(
        CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub-$session", wireId(session).value, wireId(91).value, wireId(92).value),
        server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
    private suspend fun negotiated(server: MockWebServer, client: ConnectedCompanionClient) {
        server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)))
        assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
    }
    private suspend fun failedOriginal(server: MockWebServer, client: ConnectedCompanionClient, n: Int, withReceiver: Boolean = true): RecoveredCompanionCommand {
        val request = request(n); val prepared = (client.prepare(request, if (withReceiver) receiver() else null) as CompanionHttpResult.Success).value
        server.enqueue(reply(receipt(request))); assertTrue(client.submit(prepared) is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
        val positive = ReplacementTargetBeforeEffect(wireId(50), empty(5, 6).fence)
        val unknown = receipt(request).copy(sequence = 4, execution = Execution.Unknown, executionId = positive.executionId, reason = "arbitrary recorded reason")
        server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(unknown, ChannelStartOutcome.Prepared, positive)))
        assertEquals(unknown, (client.readback(prepared) as CompanionHttpResult.Success).value); server.takeRequest(1, TimeUnit.SECONDS)
        return (client.recover() as CompanionHttpResult.Success).value.single { it.operationId == request.operationId }
    }

    @Test fun explicitRecoveryCapturesNewOperationAndOriginalPositiveFactOnceWhileColdReadbackCannotResubmitOrLoad() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, root); negotiated(server, client)
            val old = failedOriginal(server, client, 1)
            val origin = CompanionChannelRecoveryOrigin.fromCommand(old)!!
            assertEquals(wireId(60), origin.receiverDeviceSessionId); assertNotEquals(old.originalDeviceSessionId, origin.receiverDeviceSessionId)
            val command = request(2).copy(expected = empty(6, 7).expected())
            val intent = SubmitChannelRecovery(command, origin.operationId, origin.sequence, 3)
            val count = server.requestCount
            for ((bad, receiver) in listOf(intent.copy(expectedOriginSequence = 3) to receiver(),
                intent.copy(command = command.copy(operationId = origin.operationId)) to receiver(),
                intent.copy(command = command.copy(action = Action.PlaySelected(StartTarget.FiniteChannel(wireId(104)), Placement.Now))) to receiver(),
                intent to receiver().copy(deviceSessionId = wireId(61).value),
                intent.copy(command = command.copy(expected = empty(5, 6).expected())) to receiver()))
                assertTrue(client.prepareChannelRecovery(bad, origin, receiver) is CompanionHttpResult.Failure)
            assertEquals(count, server.requestCount)
            val prepared = (client.prepareChannelRecovery(intent, origin, receiver()) as CompanionHttpResult.Success).value
            val pending = receipt(command)
            server.enqueue(reply(pending)); assertEquals(pending, (client.submitChannelRecovery(prepared) as CompanionHttpResult.Success).value)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/channel-recoveries", sent.path); assertArrayEquals(prepared.originalBytes(), sent.body.readByteArray())
            assertEquals(CompanionHttpFailure.AlreadyConsumed, (client.submitChannelRecovery(prepared) as CompanionHttpResult.Failure).reason)
            val cold = (client(server, root).recover() as CompanionHttpResult.Success).value.single { it.operationId == command.operationId }
            assertEquals(intent, cold.recoveryIntent)
            assertEquals(origin.operationId, cold.recoveryIntent!!.originOperationId); assertEquals(3L, cold.recoveryIntent.expectedQueueRevision)
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(pending, null)))
            assertEquals(pending, (client.readback(cold) as CompanionHttpResult.Success).value)
            val get = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals("GET", get.method); assertTrue(get.path!!.endsWith("/channel-start"))
            val delivery = CommandDelivery(1, pending, "a".repeat(64))
            val runtime = empty(7, 8); val p = PreparedPlayback.FiniteChannel(8, 9, target.copy(directiveId = wireId(105), serverGeneration = 8), 13, 1000)
            val permit = ExecutionPermit(wireId(51), command.operationId, until, runtime.expected(), command.action, p)
            val authorized = pending.copy(sequence = 2, execution = Execution.Authorized, executionId = permit.executionId)
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Prepare(authorized, permit)))
            val native = ((client.authorizeChannelStart(delivery, runtime) as CompanionHttpResult.Success).value as ChannelStartResult.Prepared).authorization
            server.takeRequest(1, TimeUnit.SECONDS); assertEquals(ReceiverAuthorizationPurpose.IdleChannelLoad, native.purpose)
            assertNotNull(native.takeForExecutor()); assertNull(native.takeForExecutor())
            server.enqueue(reply(authorized.copy(sequence = 3, execution = Execution.Unknown)))
            assertTrue(client.reportReceiverFailure(delivery, permit, FailureKind.BeforeEffect) is CompanionHttpResult.Success)
            server.takeRequest(1, TimeUnit.SECONDS) // Aggregate Unknown is not a fabricated whole-operation no-effect.
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(old.lastReceipt!!.copy(sequence = 5), ChannelStartOutcome.Prepared)))
            assertTrue(client.readback(old) is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val known = (client.recover() as CompanionHttpResult.Success).value.single { it.operationId == origin.operationId }
            assertEquals(origin.targetFailure, known.channelFacts!!.targetFailedBeforeEffect)
            assertEquals(5L, CompanionChannelRecoveryOrigin.fromCommand(known)!!.sequence)
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") })
            val legacy = failedOriginal(server, client, 3, false)
            assertNull(CompanionChannelRecoveryOrigin.fromCommand(legacy))
            Unit
        } finally { server.shutdown() }
    }

    @Test fun originalUnknownExceptionIsNarrowAndDisplayedQueueOrNewIntentCannotAcquireRecoveryAuthority() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val client = client(server, temporary.newFolder()); negotiated(server, client)
            val old = failedOriginal(server, client, 4); val origin = CompanionChannelRecoveryOrigin.fromCommand(old)!!
            val authority = client.authority
            val capabilities = setOf(CompanionCapability.PlayNow)
            val target = CompanionTarget(receiver(), "Living room", CompanionPlatform.AndroidTv, 20_000, capabilities, origin)
            val selection = CompanionSelection(authority, target, wireId(21).value, 2, 20_000, capabilities)
            val observation = CompanionObservation(receiver(), 7, null, 0, 3, null, "No playback observed", status = CompanionPlaybackStatus.Idle,
                positionMillis = null, durationMillis = null, observedAtMillis = 1000, freshUntilMillis = 20_000, capabilities = capabilities,
                queueRevision = 3, localGeneration = 6)
            val oldOperation = CompanionOperation(old.operationId.value, authority, 1, selection, null, 0, 3, 2,
                CompanionCommand.PlayItem(origin.target, com.ferrex.android.core.companion.Placement.Now), observation, 1)
            val pending = CompanionPendingOperation(oldOperation, CompanionOperationStatus.Unknown)
            val state = CompanionState(authority, 1, listOf(target), DestinationIntent(receiver(), target.label), DestinationStatus.Selected,
                selection, observation, true, pending, operationJournal = listOf(pending), selectionSequence = 1)
            val command = CompanionCommand.PlayItem(origin.target, com.ferrex.android.core.companion.Placement.Now, origin)
            assertTrue(CompanionController.canRequest(state, command, 1000))
            assertFalse(CompanionController.canRequest(state, command.copy(recovery = null), 1000))
            assertFalse(CompanionController.canRequest(state.copy(operation = pending.copy(operation = oldOperation.copy(id = id(99).value))), command, 1000))
            assertFalse(CompanionController.canRequest(state.copy(operationJournal = listOf(pending, pending.copy(operation = oldOperation.copy(id = id(99).value)))), command, 1000))
            val displayed = CompanionActionFence.capture(state)!!
            assertTrue(displayed.matches(state, command)); assertFalse(displayed.matches(state.copy(observation = observation.copy(queueRevision = 4)), command))
            assertFalse(CompanionController.canRequest(state.copy(observation = observation.copy(continuation = CompanionContinuation.FiniteChannel)), command, 1000))
            assertFalse(CompanionController.canRequest(state.copy(observation = observation.copy(status = CompanionPlaybackStatus.Playing, sessionId = wireId(1).value)), command, 1000))
        } finally { server.shutdown() }
    }
    @Test fun existingGatewayStagesOnlyKnownChannelRecoveryAndQueueChangeFencesOldChoiceBeforeFreshSubmit() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val queueRevision = java.util.concurrent.atomic.AtomicLong(3)
        val submitted = java.util.concurrent.CopyOnWriteArrayList<SubmitChannelRecovery>()
        try {
            val client = client(server, temporary.newFolder()); negotiated(server, client)
            val old = failedOriginal(server, client, 5); val origin = CompanionChannelRecoveryOrigin.fromCommand(old)!!
            val base = Instant.parse(at)
            val presence = ReceiverPresence(wireId(22), wireId(60), wireId(63), "Living room", ReceiverPlatform.AndroidTv, 1, base.plusSeconds(300).toString(), PresenceState.Fresh)
            val selected = SelectionGrant(wireId(70), 1, presence, emptyList(), base.plusSeconds(300).toString(), SelectionState.Active)
            val grant = ConnectedGrant(wireId(71), 1, selected.grantId, wireId(22), base.plusSeconds(300).toString(), listOf(ActionKind.PlaySelected))
            val capabilities = ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)
            val future = QueueEntry(wireId(80), wireId(81), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                    "/api/v1/companion/connected/capabilities" -> reply(capabilities)
                    "/api/v1/companion/targets" -> reply(listOf(presence))
                    "/api/v1/companion/grants" -> reply(selected)
                    "/api/v1/companion/connected/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(empty(6, 7))
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(QueueSnapshot(1, queueRevision.get(), listOf(future), emptyList(), null, false))
                    "/api/v1/companion/connected/channel-recoveries" -> {
                        val intent = connectedJson.decodeFromString<SubmitChannelRecovery>(request.body.readUtf8()); submitted += intent
                        reply(receipt(intent.command))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            gateway.bind(client); assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(receiver()))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 3L) delay(10) }
            val actions = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, { 1000 })
            val displayed = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertFalse(actions.stageDisplayedPlay(origin.target, displayed))
            assertTrue(actions.stageDisplayedChannelRecovery(origin, displayed, "Original channel"))
            val oldChoice = actions.playChoice.value!!; assertFalse(oldChoice.nextAvailable)
            queueRevision.set(4); assertTrue(gateway.refresh())
            val before = server.requestCount
            assertFalse(actions.placementAvailable(com.ferrex.android.core.companion.Placement.Now))
            assertNull(actions.choosePlacement(oldChoice, com.ferrex.android.core.companion.Placement.Now))
            assertEquals(before, server.requestCount); assertTrue(submitted.isEmpty())
            val fresh = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertTrue(actions.stageDisplayedChannelRecovery(origin, fresh))
            val choice = actions.playChoice.value!!
            val result = actions.choosePlacement(choice, com.ferrex.android.core.companion.Placement.Now)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            val intent = submitted.single()
            assertEquals(origin.operationId, intent.originOperationId); assertEquals(origin.sequence, intent.expectedOriginSequence)
            assertEquals(4L, intent.expectedQueueRevision); assertEquals(empty(6, 7).expected(), intent.command.expected)
            assertNotEquals(origin.operationId, intent.command.operationId)
            assertEquals(receiver(), gateway.controller.state.value.destination!!.key)
            assertEquals(CompanionPlaybackStatus.Idle, gateway.controller.state.value.observation!!.status)
            assertEquals(listOf(future.entryId.value), gateway.controller.state.value.observation!!.oneOffs.map { it.id })
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }
}
