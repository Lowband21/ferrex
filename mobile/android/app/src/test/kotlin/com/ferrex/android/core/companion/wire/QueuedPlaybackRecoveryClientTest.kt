package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class QueuedPlaybackRecoveryClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt; private val until = request().expiresAt
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private val actions = listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)
    private fun empty(generation: Long = 5, sequence: Long = 6) = snapshot().copy(fence = snapshot().fence.copy(localGeneration = generation), sequence = sequence,
        context = null, state = RuntimeState.Idle, position = null, capabilities = ReceiverCapabilities(ContextKind.entries, actions))
    private fun receiver() = ReceiverKey(wireId(91).value, wireId(22).value)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun original(authority: CompanionAuthority, journal: CompanionCommandJournal): RecoveredCompanionBoundary {
        val source = snapshot().copy(state = RuntimeState.Ended, capabilities = ReceiverCapabilities(ContextKind.entries, actions))
        val request = SubmitQueueBoundary(1, id(1), at, until, 2, source.expected(), source,
            buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject {
                put("binding", connectedJson.encodeToJsonElement(ordinary().binding)); put("terminal", "eof")
                put("local_engine_generation", 81); put("event_sequence", 403); put("position_ms", 30_000); put("duration_ms", 100_000)
            }) }, RetiredExecutorQuiescence(id(20), wireId(200), 4, 4))
        journal.prepareBoundary(authority, receiver(), request, connectedJson.encodeToString(request))
        val entry = QueueEntry(wireId(30), wireId(31), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
        val chosen = QueueBoundaryReceipt(1, request.operationId, 1, at, until, request.expected, 3, QueueBoundaryChoice.StartEntry(entry),
            QueueBoundaryState.Selected, true, null, null, null)
        journal.boundaryTransition(authority, request.operationId, CompanionJournalPhase.Uncertain, chosen)
        val packet = PrepareQueueBoundary(1, id(2), at, empty())
        journal.prepareBoundaryRuntime(authority, request.operationId, connectedJson.encodeToString(packet), packet)
        val failure = ReplacementTargetBeforeEffect(wireId(50), empty().fence)
        journal.boundaryTransition(authority, request.operationId, CompanionJournalPhase.Uncertain, chosen.copy(sequence = 4,
            state = QueueBoundaryState.LoadFailedBeforeEffect, executionId = failure.executionId, targetFailedBeforeEffect = failure))
        return journal.recoverBoundaries(authority).single()
    }
    @Test fun coldUnusedIdleHeadRecoversSameSavedTargetOnlyAfterCleanupWhileFutureAndReturnRemainIntact() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            fun client() = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
            suspend fun negotiate(client: ConnectedCompanionClient) {
                server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, actions, true, true, true, false, 64, 64, 30, 15)))
                assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            }
            val active = client(); negotiate(active)
            val head = QueueEntry(wireId(80), wireId(81), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val future = listOf(QueueEntry(wireId(82), wireId(83), StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(84)), StartIntent.Resume)),
                QueueEntry(wireId(85), wireId(86), StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Episode, wireId(87)), StartIntent.ReplayFromBeginning)))
            val queue = QueueSnapshot(1, 4, listOf(head) + future, emptyList(), ContextKind.PersonalChannel, false)
            val command = SubmitCommand(1, id(80), at, until, wireId(21), 2, empty().expected(), Action.PlaySelected(head.target, Placement.Now))
            val intent = SubmitQueueReturnResume(command, queue.revision)
            val captured = (active.prepareQueuePlaybackResume(intent, receiver(), queue) as CompanionHttpResult.Success).value
            val pending = CommandReceipt(1, command.operationId, 1, at, until, command.expected, command.action, Execution.Pending, null, null, null)
            server.enqueue(reply(pending)); assertTrue(active.submitQueueReturnResume(captured) is CompanionHttpResult.Success)
            assertEquals(connectedJson.encodeToString(intent), server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            val actualAllocation = empty(6, 7)
            val prepared = PreparedPlayback.Ordinary(ordinary().binding.copy(viewingId = wireId(94), deliveryId = wireId(95), deviceId = wireId(92)), 13, 1000)
            val permit = ExecutionPermit(wireId(93), command.operationId, until, actualAllocation.expected(), command.action, prepared)
            server.enqueue(reply(permit))
            val fresh = (active.authorizeOrdinaryPlayNow(CommandDelivery(1, pending, "a".repeat(64)), actualAllocation) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS); assertNotNull(fresh.takeForExecutor()); assertNull(fresh.takeForExecutor())
            // Runtime retains these actual first-response bytes in its own store; the sender journal has no permit.
            val savedPermitJson = fresh.permitJson
            val authorized = pending.copy(sequence = 2, execution = Execution.Authorized, executionId = permit.executionId)
            val beforeFailure = (active.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            server.enqueue(reply(authorized)); active.readback(beforeFailure); server.takeRequest(1, TimeUnit.SECONDS)
            server.enqueue(MockResponse().setResponseCode(503)) // Positive no-dispatch report whose cleanup transaction did not commit.
            assertEquals(CompanionDelivery.Uncertain, (active.reportReceiverFailure(CommandDelivery(1, pending, "a".repeat(64)), permit, FailureKind.BeforeEffect) as CompanionHttpResult.Failure).delivery)
            assertEquals(connectedJson.encodeToString(ReportFailure(permit.executionId, FailureKind.BeforeEffect)), server.takeRequest(1, TimeUnit.SECONDS)!!.body.readUtf8())
            assertNull(CompanionQueuedPlaybackRecoveryOrigin.fromCommand((active.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!, permit))
            val cleaned = authorized.copy(sequence = 3, execution = Execution.FailedBeforeEffect)
            server.enqueue(reply(cleaned)); assertEquals(cleaned, (active.reportReceiverFailure(CommandDelivery(1, pending, "a".repeat(64)), permit, FailureKind.BeforeEffect) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            server.enqueue(reply(cleaned)); assertEquals(cleaned, (active.readback(beforeFailure) as CompanionHttpResult.Success).value); server.takeRequest(1, TimeUnit.SECONDS)
            val cold = client(); val count = server.requestCount
            val facts = (cold.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            assertEquals(count, server.requestCount); assertEquals(intent, facts.queueReturnIntent); assertNull(facts.queuedRecoveryIntent)
            val savedPermit = connectedJson.decodeFromString<ExecutionPermit>(savedPermitJson)
            val origin = CompanionQueuedPlaybackRecoveryOrigin.fromCommand(facts, savedPermit)!!
            assertEquals(CompanionStartTarget.Episode(ordinary().binding.mediaId.id.value, CompanionStartIntent.Resume), origin.target)
            assertEquals(command.operationId, origin.operationId); assertEquals(cleaned.sequence, origin.sequence)
            assertNull(CompanionQueuedPlaybackRecoveryOrigin.fromCommand(facts, savedPermit.copy(executionId = wireId(999))))
            fun other(factualCommand: SubmitCommand, typedReturn: SubmitQueueReturnResume?) = RecoveredCompanionCommand(
                facts.operationId, facts.authority, facts.phase, factualCommand, facts.originalAuthSessionId, facts.originalDeviceSessionId,
                facts.originalClientDeviceId, cleaned.copy(action = factualCommand.action), originalReceiverDeviceSessionId = facts.originalReceiverDeviceSessionId,
                queueReturnIntent = typedReturn)
            assertNull(CompanionQueuedPlaybackRecoveryOrigin.fromCommand(other(command, null), savedPermit)) // Permanent Play/Now has no typed queue issuance.
            val channel = command.copy(action = Action.PlaySelected(StartTarget.PersonalChannel(wireId(101)), Placement.Now))
            assertNull(CompanionQueuedPlaybackRecoveryOrigin.fromCommand(other(channel, SubmitQueueReturnResume(channel, 4)), savedPermit.copy(action = channel.action)))
            negotiate(cold)
            val grant = ConnectedGrant(wireId(21), 2, wireId(20), wireId(22), until, actions)
            val remaining = queue.copy(revision = 5, entries = future)
            val current = empty(7, 8)
            server.enqueue(reply(remaining)); server.enqueue(reply(current))
            val actualQueue = ConnectedQueuePort(cold).read(grant, current)!!
            server.takeRequest(1, TimeUnit.SECONDS); server.takeRequest(1, TimeUnit.SECONDS)
            val retryCommand = command.copy(operationId = id(81), expected = current.expected())
            assertEquals(CompanionDelivery.NotDispatched, (cold.prepareQueuePlaybackResume(SubmitQueueReturnResume(retryCommand, 5), receiver(), actualQueue.originalQueue!!) as CompanionHttpResult.Failure).delivery)
            val recovery = SubmitQueuedPlaybackRecovery(retryCommand, origin.operationId, origin.sequence, actualQueue.revision)
            val recovered = (cold.prepareQueuedPlaybackRecovery(recovery, origin, receiver(), actualQueue.originalQueue!!) as CompanionHttpResult.Success).value
            val accepted = pending.copy(operationId = retryCommand.operationId, expected = retryCommand.expected)
            server.enqueue(reply(accepted)); assertTrue(cold.submitQueuedPlaybackRecovery(recovered) is CompanionHttpResult.Success)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queued-playback-recoveries", sent.path); assertEquals(connectedJson.encodeToString(recovery), sent.body.readUtf8())
            assertEquals(command.action, recovery.command.action)
            server.enqueue(reply(remaining)); assertEquals(remaining, (cold.queue(grant) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS); assertEquals(future, remaining.entries); assertEquals(ContextKind.PersonalChannel, remaining.continuation)
        } finally { server.shutdown() }
    }
    @Test fun knownUnusedQueuedEntryGetsFreshExactIntentWhileEofFutureQueueReturnAndColdAuthorityStayFactual() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            val journal = CompanionCommandJournal(root)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), journal)
            server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, actions, true, true, true, false, 64, 64, 30, 15)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val original = original(authority, journal); val origin = CompanionQueuedPlaybackRecoveryOrigin.fromBoundary(original)!!
            val target = (original.lastReceipt!!.choice as QueueBoundaryChoice.StartEntry).entry.target
            val command = SubmitCommand(1, id(3), at, until, wireId(21), 2, empty(6, 7).expected(), Action.PlaySelected(target, Placement.Now))
            val intent = SubmitQueuedPlaybackRecovery(command, origin.operationId, origin.sequence, 4)
            val future = QueueEntry(wireId(40), wireId(41), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val queue = QueueSnapshot(1, 4, listOf(future), emptyList(), ContextKind.FiniteChannel, false)
            val before = server.requestCount
            for (bad in listOf(intent.copy(expectedOriginSequence = 3), intent.copy(command = command.copy(expected = empty().expected())),
                intent.copy(command = command.copy(action = Action.PlaySelected((target as StartTarget.OrdinaryMedia).copy(intent = StartIntent.ReplayFromBeginning), Placement.Now)))))
                assertTrue(client.prepareQueuedPlaybackRecovery(bad, origin, receiver(), queue) is CompanionHttpResult.Failure)
            val freshIncarnation = command.expected.fence.copy(incarnation = wireId(23))
            val oldQueue = client.prepareQueuedPlaybackRecovery(intent.copy(command = command.copy(expected = command.expected.copy(fence = freshIncarnation))), origin,
                receiver().copy(incarnation = wireId(23).value), queue) as CompanionHttpResult.Failure
            assertEquals("old_queue_recovery_required", oldQueue.code); assertEquals(before, server.requestCount)
            val captured = (client.prepareQueuedPlaybackRecovery(intent, origin, receiver(), queue) as CompanionHttpResult.Success).value
            val pending = CommandReceipt(1, command.operationId, 1, at, until, command.expected, command.action, Execution.Pending, null, null, null)
            server.enqueue(reply(pending)); assertEquals(pending, (client.submitQueuedPlaybackRecovery(captured) as CompanionHttpResult.Success).value)
            val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("/api/v1/companion/connected/queued-playback-recoveries", posted.path); assertArrayEquals(captured.originalBytes(), posted.body.readByteArray())
            assertTrue(client.submitQueuedPlaybackRecovery(captured) is CompanionHttpResult.Failure)
            val cold = (client.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            assertEquals(intent, cold.queuedRecoveryIntent); assertEquals(receiver().deviceSessionId, cold.originalReceiverDeviceSessionId!!.value)
            server.enqueue(reply(pending)); assertEquals(pending, (client.readback(cold) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val runtime = empty(7, 8)
            val prepared = PreparedPlayback.Ordinary(ordinary().binding.copy(viewingId = wireId(60), deliveryId = wireId(61), deviceId = wireId(92)), 13, 1000)
            val permit = ExecutionPermit(wireId(51), command.operationId, until, runtime.expected(), command.action, prepared)
            server.enqueue(reply(permit))
            val token = (client.authorizeOrdinaryPlayNow(CommandDelivery(1, pending, "a".repeat(64)), runtime) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS); assertEquals(ReceiverAuthorizationPurpose.IdleOrdinaryLoad, token.purpose)
            assertEquals(13L, (token.permit.prepared as PreparedPlayback.Ordinary).initialViewingRevision); assertNotNull(token.takeForExecutor()); assertNull(token.takeForExecutor())
            val failed = pending.copy(sequence = 4, execution = Execution.FailedBeforeEffect, executionId = permit.executionId)
            server.enqueue(reply(failed)); assertEquals(failed, (client.readback(cold) as CompanionHttpResult.Success).value)
            server.takeRequest(1, TimeUnit.SECONDS)
            assertTrue((client.recover() as CompanionHttpResult.Success).value.none { it.operationId == command.operationId })
            val settled = (client.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            assertEquals(CompanionJournalPhase.Settled, settled.phase); assertEquals(intent, settled.queuedRecoveryIntent)
            val retry = CompanionQueuedPlaybackRecoveryOrigin.fromCommand(settled, permit)!!
            assertEquals(command.operationId, retry.operationId); assertEquals(runtime.fence, retry.targetFailure.expected)
            assertEquals(origin.target, retry.target)
            assertNull(CompanionQueuedPlaybackRecoveryOrigin.fromCommand(settled, permit.copy(executionId = wireId(999))))
            assertEquals(original.lastReceipt, journal.recoverBoundaries(authority).single().lastReceipt)
            assertEquals(original.preparation, journal.recoverBoundaries(authority).single().preparation)
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { it.readText().contains("\"permit\"") || it.readText().contains("continuation_id") })
        } finally { server.shutdown() }
    }
    @Test fun originalUnusedTargetAndDisplayedQueueFrameRemainPinnedThroughExistingGatewayChoiceAndSubmit() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val revision = java.util.concurrent.atomic.AtomicLong(4)
        val submitted = java.util.concurrent.CopyOnWriteArrayList<SubmitQueuedPlaybackRecovery>()
        try {
            val root = temporary.newFolder()
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            val journal = CompanionCommandJournal(root); val original = original(authority, journal)
            val origin = CompanionQueuedPlaybackRecoveryOrigin.fromBoundary(original)!!
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), journal)
            val presence = ReceiverPresence(wireId(22), wireId(91), wireId(92), "This phone", ReceiverPlatform.AndroidPhone, 1,
                Instant.parse(at).plusSeconds(300).toString(), PresenceState.Fresh)
            val selected = SelectionGrant(wireId(70), 1, presence, emptyList(), presence.expiresAt, SelectionState.Active)
            val grant = ConnectedGrant(wireId(71), 1, selected.grantId, presence.incarnation, presence.expiresAt, actions)
            val future = QueueEntry(wireId(40), wireId(41), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                    "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, ContextKind.entries, actions, true, true, true, false, 64, 64, 30, 15))
                    "/api/v1/companion/targets" -> reply(listOf(presence))
                    "/api/v1/companion/grants" -> reply(selected)
                    "/api/v1/companion/connected/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(empty(6, 7))
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(QueueSnapshot(1, revision.get(), listOf(future), emptyList(), ContextKind.FiniteChannel, false))
                    "/api/v1/companion/connected/queued-playback-recoveries" -> {
                        val intent = connectedJson.decodeFromString<SubmitQueuedPlaybackRecovery>(request.body.readUtf8()); submitted += intent
                        reply(CommandReceipt(1, intent.command.operationId, 1, at, until, intent.command.expected, intent.command.action, Execution.Pending, null, null, null))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            gateway.bind(client); assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(receiver()))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 4L) delay(10) }
            val actions = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, { 1000 })
            assertTrue(actions.stageDisplayedQueuedPlaybackRecovery(origin, CompanionActionFence.capture(gateway.controller.state.value)!!))
            val oldChoice = actions.playChoice.value!!; assertFalse(oldChoice.nextAvailable)
            revision.set(5); assertTrue(gateway.refresh()); val before = server.requestCount
            assertNull(actions.choosePlacement(oldChoice, com.ferrex.android.core.companion.Placement.Now))
            assertEquals(before, server.requestCount); assertTrue(submitted.isEmpty())
            assertTrue(actions.stageDisplayedQueuedPlaybackRecovery(origin, CompanionActionFence.capture(gateway.controller.state.value)!!))
            val result = actions.choosePlacement(actions.playChoice.value!!, com.ferrex.android.core.companion.Placement.Now)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            val intent = submitted.single(); assertEquals(origin.operationId, intent.originOperationId); assertEquals(origin.sequence, intent.expectedOriginSequence)
            assertEquals(5L, intent.expectedQueueRevision); assertEquals(empty(6, 7).expected(), intent.command.expected)
            assertEquals((original.lastReceipt!!.choice as QueueBoundaryChoice.StartEntry).entry.target, (intent.command.action as Action.PlaySelected).target)
            assertEquals(listOf(future.entryId.value), gateway.controller.state.value.observation!!.oneOffs.map { it.id })
            assertEquals(CompanionContinuation.FiniteChannel, gateway.controller.state.value.observation!!.continuation)
            assertEquals(CompanionPlaybackStatus.Idle, gateway.controller.state.value.observation!!.status)
            assertEquals(original.lastReceipt, journal.recoverBoundaries(authority).single().lastReceipt)
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }
    @Test fun retiredQueuedCarryRequiresActualRetiredFactsAndExplicitOldAndEmptyDestinationCasWithoutOptimisticQueueMove() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder()
            val originalAuthority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "old", wireId(90).value, wireId(91).value, wireId(92).value)
            val current = originalAuthority.copy(credentialPublication = "new", serverAuthSessionId = wireId(99).value)
            val journal = CompanionCommandJournal(root); val original = original(originalAuthority, journal)
            val client = ConnectedCompanionClient(CompanionHttpBinding(current, server.url("/").toString(), "fixture", { true }), OkHttpClient(), journal)
            server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, actions, true, true, true, false, 64, 64, 30, 15)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val future = QueueEntry(wireId(40), wireId(41), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val oldQueue = QueueSnapshot(1, 4, listOf(future), emptyList(), ContextKind.FiniteChannel, false)
            val retired = RetiredQueueBoundaryFacts(1, wireId(90), true, true, original.lastReceipt!!.copy(sequence = 5, state = QueueBoundaryState.Superseded), oldQueue, false)
            server.enqueue(reply(retired)); assertTrue(client.retiredQueueBoundaryFacts(original) is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            val old = (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single()
            val origin = CompanionQueuedPlaybackRecoveryOrigin.fromBoundary(old)!!
            val newReceiver = receiver().copy(incarnation = wireId(23).value)
            val native = empty(1, 1).copy(fence = ReceiverFence(wireId(23), 3, 1))
            val target = (original.lastReceipt.choice as QueueBoundaryChoice.StartEntry).entry.target
            val command = SubmitCommand(1, id(8), at, until, wireId(21), 2, native.expected(), Action.PlaySelected(target, Placement.Now))
            val intent = SubmitQueuedPlaybackRecovery(command, origin.operationId, origin.sequence, 1, 4)
            val destination = QueueSnapshot(1, 1, emptyList(), emptyList(), null, false)
            val count = server.requestCount
            assertTrue(client.prepareQueuedPlaybackRecovery(intent.copy(retiredQueueRevision = null), origin, newReceiver, destination) is CompanionHttpResult.Failure)
            for ((bad, q) in listOf(intent.copy(retiredQueueRevision = 3) to destination, intent.copy(retiredQueueRevision = null) to destination,
                intent to destination.copy(entries = listOf(future)), intent to destination.copy(continuation = ContextKind.PersonalChannel), intent to destination.copy(revision = 2)))
                assertTrue(client.prepareRetiredQueuedPlaybackRecovery(bad, origin, newReceiver, q) is CompanionHttpResult.Failure)
            assertEquals(count, server.requestCount)
            assertFalse(connectedJson.encodeToJsonElement(intent.copy(retiredQueueRevision = null)).jsonObject.containsKey("retired_queue_revision"))
            val prepared = (client.prepareRetiredQueuedPlaybackRecovery(intent, origin, newReceiver, destination) as CompanionHttpResult.Success).value
            val pending = CommandReceipt(1, command.operationId, 1, at, until, command.expected, command.action, Execution.Pending, null, null, null)
            server.enqueue(reply(pending)); assertTrue(client.submitQueuedPlaybackRecovery(prepared) is CompanionHttpResult.Success)
            val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals(intent, connectedJson.decodeFromString<SubmitQueuedPlaybackRecovery>(posted.body.readUtf8()))
            assertEquals(4L, prepared.original.retiredQueueRevision); assertEquals(1L, prepared.original.expectedQueueRevision)
            assertTrue(client.submitQueuedPlaybackRecovery(prepared) is CompanionHttpResult.Failure)
            assertEquals(oldQueue, (client.recoverQueueBoundaries() as CompanionHttpResult.Success).value.single().retiredFacts!!.queue)
            assertEquals(intent, (client.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!.queuedRecoveryIntent)
        } finally { server.shutdown() }
    }
}
