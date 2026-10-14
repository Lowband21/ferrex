package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ReleasedPlaybackAdaptersTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun client(server: MockWebServer, root: java.io.File) = ConnectedCompanionClient(CompanionHttpBinding(
        CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value),
        server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
    private fun issue() = CompanionRequestIdentity.issue(CompanionServiceClock.capture(request().issuedAt, 1000), 1000)
    private fun context(personal: Boolean): PlaybackContext {
        val kind = if (personal) "personal_channel" else "finite_channel"
        val raw = javaClass.getResourceAsStream("/companion/actual-sdk-$kind-omitted-lease-eof.json")!!.use { it.readBytes().toString(Charsets.UTF_8) }
        return connectedJson.decodeFromString<SubmitQueueBoundary>(raw).snapshot.context!!
    }
    private fun sample(personal: Boolean) = snapshot().copy(context = context(personal),
        capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected, ActionKind.NextItem, ActionKind.NextTurn)))
    private fun empty(personal: Boolean, generation: Long = 6, sequence: Long = 8) = sample(personal).copy(fence = sample(personal).fence.copy(localGeneration = generation),
        sequence = sequence, context = null, state = RuntimeState.Idle, position = null)

    @Test fun gatewayActionsRepairOnlyLatestUnusedSuccessorWithCurrentExplicitChoiceAndQueueCas() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val root = temporary.newFolder(); val active = client(server, root); val journal = CompanionCommandJournal(root)
            val at = request().issuedAt; val until = java.time.Instant.parse(at).plusSeconds(300).toString()
            val receiver = ReceiverKey(wireId(61).value, wireId(22).value)
            val source = snapshot().copy(fence = snapshot().fence.copy(incarnation = wireId(23)))
            val oldDestination = snapshot().copy(context = null, state = RuntimeState.Idle, position = null)
            val id = issue()
            val paired = SubmitTransfer(1, WireUuid(id.id), id.issuedAt, request().expiresAt,
                TransferEndpoint(wireId(21), 2, source.expected(), 2), TransferEndpoint(wireId(24), 2, oldDestination.expected(), 1), Placement.Now)
            journal.prepareTransfer(active.authority, paired, connectedJson.encodeToString(paired), ReceiverKey(wireId(60).value, wireId(23).value), receiver)
            val pairedReceipt = TransferReceipt(1, paired.operationId, wireId(31), 5, id.issuedAt, request().expiresAt, wireId(23), wireId(22), 2, 1,
                TransferState.DestinationStartUnknown, true, false, sourceExecutionId = wireId(50), sourceFailedBeforeEffect = null,
                destinationExecutionId = wireId(51), observed = null,
                targetFailedBeforeEffect = ReplacementTargetBeforeEffect(wireId(51), oldDestination.fence.copy(localGeneration = 5)), reason = null)
            journal.transferTransition(active.authority, paired.operationId, CompanionJournalPhase.Uncertain, pairedReceipt)
            val origin = CompanionTransferRecoveryOrigin.fromTransfer((active.recoverTransfers() as CompanionHttpResult.Success).value.single())!!
            val runtime = java.util.concurrent.atomic.AtomicReference(oldDestination.copy(fence = oldDestination.fence.copy(localGeneration = 6), sequence = 7,
                capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected))))
            val revision = java.util.concurrent.atomic.AtomicLong(3)
            val future = QueueEntry(wireId(70), wireId(71), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            val selectedFacts = java.util.concurrent.atomic.AtomicReference<ChannelStartReply.Facts?>()
            val sent = java.util.concurrent.CopyOnWriteArrayList<Pair<String, SubmitTransferRecovery>>()
            val presence = ReceiverPresence(wireId(22), wireId(61), wireId(63), "Living room", ReceiverPlatform.AndroidTv, 1, until, PresenceState.Fresh)
            val selection = SelectionGrant(wireId(80), 1, presence, emptyList(), until, SelectionState.Active)
            val grant = ConnectedGrant(wireId(81), 1, selection.grantId, wireId(22), until, listOf(ActionKind.PlaySelected))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                    "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected, ActionKind.Transfer), true, true, true, true, 64, 64, 30, 15))
                    "/api/v1/companion/targets" -> reply(listOf(presence))
                    "/api/v1/companion/grants" -> reply(selection)
                    "/api/v1/companion/connected/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(runtime.get())
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(QueueSnapshot(1, revision.get(), listOf(future), emptyList(), ContextKind.PersonalChannel, false))
                    "/api/v1/companion/connected/transfer-recoveries", "/api/v1/companion/connected/playback-recoveries" -> {
                        val intent = connectedJson.decodeFromString<SubmitTransferRecovery>(request.body.readUtf8()); sent += request.path!! to intent
                        reply(CommandReceipt(1, intent.command.operationId, 1, at, intent.command.expiresAt, intent.command.expected, intent.command.action, Execution.Pending, null, null, null))
                    }
                    else -> if (request.path?.endsWith("/selected") == true && selectedFacts.get() != null) reply<ChannelStartReply>(selectedFacts.get()!!)
                        else MockResponse().setResponseCode(404)
                }
            }
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            gateway.bind(active); assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(receiver))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 3L) delay(10) }
            val actions = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, { 1000 })
            val displayed = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertFalse(actions.stageDisplayedPlay(origin.target, displayed)); assertTrue(actions.stageDisplayedTransferRecovery(origin, displayed))
            val staleChoice = actions.playChoice.value!!; assertFalse(staleChoice.nextAvailable)
            revision.set(4); assertTrue(gateway.refresh()); val before = server.requestCount
            assertNull(actions.choosePlacement(staleChoice, com.ferrex.android.core.companion.Placement.Now)); assertEquals(before, server.requestCount)
            assertTrue(sent.isEmpty())
            assertTrue(actions.stageDisplayedTransferRecovery(origin, CompanionActionFence.capture(gateway.controller.state.value)!!))
            val accepted = actions.choosePlacement(actions.playChoice.value!!, com.ferrex.android.core.companion.Placement.Now)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { accepted.get(5, TimeUnit.SECONDS) }.status)
            val first = sent.single().second; assertEquals(origin.operationId, first.originOperationId); assertEquals(4L, first.expectedQueueRevision)
            val permit = ExecutionPermit(wireId(73), first.command.operationId, first.command.expiresAt,
                first.command.expected.copy(fence = first.command.expected.fence.copy(localGeneration = 7), snapshotSequence = 8), first.command.action,
                PreparedPlayback.Ordinary(ordinary().binding.copy(deviceId = wireId(92), deliveryId = wireId(72)), 14, 1000))
            selectedFacts.set(ChannelStartReply.Facts(CommandReceipt(1, first.command.operationId, 3, at, first.command.expiresAt,
                first.command.expected, first.command.action, Execution.Unknown, permit.executionId, null, "channel_started_load_failed_before_effect"),
                null, ReplacementTargetBeforeEffect(permit.executionId, permit.expected.fence)))
            assertTrue(gateway.controller.readback(first.command.operationId.value))
            withTimeout(5000) { while (gateway.controller.state.value.operation?.status != CompanionOperationStatus.Unknown) delay(10) }
            runtime.set(runtime.get().copy(fence = runtime.get().fence.copy(localGeneration = 8), sequence = 9)); assertTrue(gateway.refresh())
            assertTrue(paired.operationId.value in gateway.controller.state.value.consumedRepairOrigins)
            val latest = (active.recoverCommandFacts(first.command.operationId) as CompanionHttpResult.Success).value!!
            val repair = CompanionPlaybackRecoveryOrigin.fromCommand(latest, permit)!!
            val current = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertFalse(actions.stageDisplayedTransferRecovery(origin, current)); assertTrue(actions.stageDisplayedPlaybackRecovery(repair, current))
            val oldChoice = actions.playChoice.value!!
            assertTrue(gateway.chooseDestination(receiver))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.let { it.sequence == 9L && it.queueRevision == 4L } != true) delay(10) }
            val count = server.requestCount
            assertNull(actions.choosePlacement(oldChoice, com.ferrex.android.core.companion.Placement.Now)); assertEquals(count, server.requestCount)
            assertTrue(actions.stageDisplayedPlaybackRecovery(repair, CompanionActionFence.capture(gateway.controller.state.value)!!))
            val next = actions.choosePlacement(actions.playChoice.value!!, com.ferrex.android.core.companion.Placement.Now)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { next.get(5, TimeUnit.SECONDS) }.status)
            assertEquals(2, sent.size); assertEquals("/api/v1/companion/connected/playback-recoveries", sent.last().first)
            assertEquals(first.command.operationId, sent.last().second.originOperationId)
            assertEquals(receiver, gateway.controller.state.value.destination!!.key)
            assertEquals(listOf(future.entryId.value), gateway.controller.state.value.observation!!.oneOffs.map { it.id })
            assertEquals(CompanionContinuation.PersonalChannel, gateway.controller.state.value.observation!!.continuation)
            assertEquals(CompanionPlaybackStatus.Idle, gateway.controller.state.value.observation!!.status)
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }

    @Test fun pairedBeforeEffectRecoveryStoresRealDestinationAndOrdinaryResumeCanBeRepairedFromCommandWithoutReplayingTransfer() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val active = client(server, root)
            val caps = ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected, ActionKind.Transfer), true, true, true, true, 64, 64, 30, 15)
            server.enqueue(reply(caps)); active.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
            val issued = issue(); val source = snapshot()
            val destination = snapshot().copy(fence = snapshot().fence.copy(incarnation = wireId(23)), context = null, state = RuntimeState.Idle, position = null,
                capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected)))
            val transfer = SubmitTransfer(1, WireUuid(issued.id), issued.issuedAt, request().expiresAt,
                TransferEndpoint(wireId(21), 2, source.expected(), 2), TransferEndpoint(wireId(24), 2, destination.expected(), 1), Placement.Now)
            val from = ReceiverKey(wireId(60).value, wireId(22).value); val to = ReceiverKey(wireId(61).value, wireId(23).value)
            val captured = (active.prepareTransfer(transfer, from, to) as CompanionHttpResult.Success).value
            val accepted = TransferReceipt(1, transfer.operationId, wireId(31), 1, issued.issuedAt, request().expiresAt, wireId(22), wireId(23), 2, 1,
                TransferState.Accepted, false, false, null, null, null, null, null, null)
            server.enqueue(reply(accepted)); active.submitTransfer(captured); server.takeRequest(1, TimeUnit.SECONDS)
            val unknown = accepted.copy(sequence = 4, state = TransferState.DestinationStartUnknown, ownershipCommitted = true,
                sourceExecutionId = wireId(50), destinationExecutionId = wireId(51))
            val old = (active.recoverTransfers() as CompanionHttpResult.Success).value.single()
            server.enqueue(reply(unknown)); active.transferFacts(old); server.takeRequest(1, TimeUnit.SECONDS)
            assertNull(CompanionTransferRecoveryOrigin.fromTransfer((active.recoverTransfers() as CompanionHttpResult.Success).value.single()))
            val failedFence = destination.fence.copy(localGeneration = 5)
            val positive = unknown.copy(sequence = 5, targetFailedBeforeEffect = ReplacementTargetBeforeEffect(wireId(51), failedFence))
            server.enqueue(reply(positive)); active.transferFacts(old); server.takeRequest(1, TimeUnit.SECONDS)
            val cold = client(server, root); val count = server.requestCount
            val recovered = (cold.recoverTransfers() as CompanionHttpResult.Success).value.single()
            assertEquals(from, recovered.sourceReceiver); assertEquals(to, recovered.destinationReceiver); assertEquals(count, server.requestCount)
            val origin = CompanionTransferRecoveryOrigin.fromTransfer(recovered)!!
            server.enqueue(reply(caps)); cold.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
            val current = destination.copy(fence = destination.fence.copy(localGeneration = 6), sequence = 7)
            val id = issue(); val command = SubmitCommand(1, WireUuid(id.id), id.issuedAt, request().expiresAt, wireId(24), 2, current.expected(), Action.PlaySelected(origin.target.wireTarget(), Placement.Now))
            val future = QueueSnapshot(1, 3, listOf(QueueEntry(wireId(70), wireId(71), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))), emptyList(), ContextKind.FiniteChannel, false)
            val intent = SubmitTransferRecovery(command, origin.operationId, origin.sequence, future.revision)
            val before = server.requestCount
            assertTrue(cold.prepareTransferRecovery(intent.copy(expectedOriginSequence = 4), origin, to, future) is CompanionHttpResult.Failure)
            assertTrue(cold.prepareTransferRecovery(intent.copy(command = command.copy(action = Action.PlaySelected(StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, wireId(99)), StartIntent.Resume), Placement.Now))), origin, to, future) is CompanionHttpResult.Failure)
            assertEquals(before, server.requestCount)
            val fresh = (cold.prepareTransferRecovery(intent, origin, to, future) as CompanionHttpResult.Success).value
            val pending = CommandReceipt(1, command.operationId, 1, id.issuedAt, request().expiresAt, command.expected, command.action, Execution.Pending, null, null, null)
            server.enqueue(reply(pending)); assertTrue(cold.submitTransferRecovery(fresh) is CompanionHttpResult.Success)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals("/api/v1/companion/connected/transfer-recoveries", sent.path); assertEquals(connectedJson.encodeToString(intent), sent.body.readUtf8())
            assertTrue(cold.submitTransferRecovery(fresh) is CompanionHttpResult.Failure)
            val record = (cold.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            assertEquals(intent, record.transferRecoveryIntent); assertNull(record.playbackRecoveryIntent)
            val allocated = current.copy(fence = current.fence.copy(localGeneration = 7), sequence = 8)
            val prepared = PreparedPlayback.Ordinary(ordinary().binding.copy(deviceId = wireId(92), deliveryId = wireId(72)), 14, 1000)
            val permit = ExecutionPermit(wireId(73), command.operationId, command.expiresAt, allocated.expected(), command.action, prepared)
            server.enqueue(reply(permit)); val load = (cold.authorizeOrdinaryPlayNow(CommandDelivery(1, pending, "a".repeat(64)), allocated) as CompanionHttpResult.Success).value
            server.takeRequest(1, TimeUnit.SECONDS); assertNotNull(load.takeForExecutor()); assertNull(load.takeForExecutor())
            val noDispatch = pending.copy(sequence = 3, execution = Execution.Unknown, executionId = permit.executionId)
            server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(noDispatch, null, ReplacementTargetBeforeEffect(permit.executionId, permit.expected.fence))))
            assertTrue(cold.readback(record) is CompanionHttpResult.Success)
            assertEquals("/api/v1/companion/connected/commands/${command.operationId.value}/selected", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            val commandFacts = (cold.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!
            val repair = CompanionPlaybackRecoveryOrigin.fromCommand(commandFacts, permit)!!
            val next = issue(); val again = command.copy(operationId = WireUuid(next.id), issuedAt = next.issuedAt, expected = allocated.expected().copy(fence = allocated.fence.copy(localGeneration = 8), snapshotSequence = 9))
            val body = SubmitPlaybackRecovery(again, repair.operationId, repair.sequence, future.revision)
            val ready = (cold.preparePlaybackRecovery(body, repair, to, future) as CompanionHttpResult.Success).value
            server.enqueue(reply(pending.copy(operationId = again.operationId, expected = again.expected)))
            assertTrue(cold.submitPlaybackRecovery(ready) is CompanionHttpResult.Success)
            assertEquals("/api/v1/companion/connected/playback-recoveries", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            assertEquals(future.entries.single().entryId, wireId(70)); assertEquals(ContextKind.FiniteChannel, future.continuation)
            assertEquals(ordinary().binding.viewingId, prepared.binding.viewingId) // Held transferred lifetime stays the same.
        } finally { server.shutdown() }
    }

    @Test fun channelNextKeepsOriginalCheckpointOrSkipAncestryAndFirstOnlyTargetWhileUnusedCommandRepairIsSeparate() = runBlocking {
        for (personal in listOf(false, true)) {
            val server = MockWebServer(); server.start()
            try {
                val root = temporary.newFolder(); val active = client(server, root)
                server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected, ActionKind.NextItem, ActionKind.NextTurn), true, true, true, true, 64, 64, 30, 15)))
                active.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
                val id = issue(); val action = if (personal) Action.NextTurn else Action.NextItem
                val original = SubmitCommand(1, WireUuid(id.id), id.issuedAt, request().expiresAt, wireId(21), 2, sample(personal).expected(), action)
                val captured = (active.prepare(original, ReceiverKey(wireId(91).value, wireId(22).value)) as CompanionHttpResult.Success).value
                val pending = CommandReceipt(1, original.operationId, 1, original.issuedAt, original.expiresAt, original.expected, action, Execution.Pending, null, null, null)
                server.enqueue(reply(pending)); active.submit(captured); server.takeRequest(1, TimeUnit.SECONDS)
                val delivery = CommandDelivery(1, pending, "a".repeat(64))
                val sourcePermit = ExecutionPermit(wireId(201), original.operationId, original.expiresAt, sample(personal).expected(), action, null)
                server.enqueue(reply(sourcePermit)); val quiesce = (active.authorizeChannelNextSource(delivery, sample(personal)) as CompanionHttpResult.Success).value
                server.takeRequest(1, TimeUnit.SECONDS); assertNull(quiesce.permit.prepared); assertNotNull(quiesce.takeForExecutor()); assertNull(quiesce.takeForExecutor())
                val paused = sample(personal).copy(sequence = 6, state = RuntimeState.Paused)
                val ticket = when (val source = paused.context!!) { is PlaybackContext.FiniteChannel -> connectedJson.encodeToJsonElement(source.ticket); is PlaybackContext.PersonalChannel -> connectedJson.encodeToJsonElement(source.ticket); else -> error("Channel absent") }
                val reporterId = wireId(202)
                val observation = buildJsonObject {
                    put("kind", if (personal) "personal_channel" else "finite_channel")
                    put("request", buildJsonObject {
                        put("command_id", reporterId.value); put("device_id", wireId(92).value); put("expected_mode_revision", 8); put("expected_session_revision", 8); put("expected_definition_revision", 1)
                        put("command", buildJsonObject {
                            put("kind", if (personal) "skip_turn" else "checkpoint"); if (personal) put("ticket", ticket)
                            put("observation", buildJsonObject { put("ticket", ticket); put("local_engine_generation", 81); put("event_sequence", 403); put("position_ms", 30_000); put("duration_ms", 100_000) })
                        })
                    })
                }
                val issued = issue(); val packet = AuthorizeChannelNext(1, WireUuid(issued.id), issued.issuedAt, sourcePermit.executionId, 3, paused,
                    RetiredExecutorQuiescence(WireUuid(issued.id), wireId(203), 0, 0), observation, empty(personal))
                val target: PreparedPlayback = if (personal) PreparedPlayback.PersonalChannel(9, 9,
                    (paused.context as PlaybackContext.PersonalChannel).ticket.copy(directiveId = wireId(204)), 14, 1000)
                    else PreparedPlayback.FiniteChannel(9, 9, (paused.context as PlaybackContext.FiniteChannel).ticket.copy(directiveId = wireId(204)), 14, 1000)
                val load = sourcePermit.copy(executionId = wireId(205), expected = packet.runtime.expected(), prepared = target)
                val authorized = pending.copy(sequence = 3, execution = Execution.Authorized, executionId = load.executionId, reason = "canonical_channel_next_after_native_closure")
                val bytes = "\n " + connectedJson.encodeToString(packet)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Prepare(authorized, load)))
                val fresh = ((active.authorizeChannelNext(delivery, sourcePermit, bytes) as CompanionHttpResult.Success).value as ChannelSourceReplacementResult.Prepared).authorization
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}/authorize-channel-next", sent.path); assertEquals(bytes, sent.body.readUtf8())
                assertEquals(observation, connectedJson.decodeFromString<AuthorizeChannelNext>(fresh.authorizationJson).observation)
                assertEquals(action, fresh.permit.action); assertNotNull(fresh.takeForExecutor()); assertNull(fresh.takeForExecutor())
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(authorized, ChannelStartOutcome.Prepared)))
                assertTrue((active.authorizeChannelNext(delivery, sourcePermit, bytes) as CompanionHttpResult.Success).value is ChannelSourceReplacementResult.Facts); server.takeRequest(1, TimeUnit.SECONDS)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(authorized, ChannelStartOutcome.Prepared)))
                active.readback((active.recoverCommandFacts(original.operationId) as CompanionHttpResult.Success).value!!); server.takeRequest(1, TimeUnit.SECONDS)
                val unknown = authorized.copy(sequence = 4, execution = Execution.Unknown)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(unknown, ChannelStartOutcome.Prepared)))
                active.readback((active.recoverCommandFacts(original.operationId) as CompanionHttpResult.Success).value!!); server.takeRequest(1, TimeUnit.SECONDS)
                assertNull(CompanionPlaybackRecoveryOrigin.fromCommand((active.recoverCommandFacts(original.operationId) as CompanionHttpResult.Success).value!!, load))
                val proof = ReplacementTargetBeforeEffect(load.executionId, load.expected.fence)
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(unknown.copy(sequence = 5), ChannelStartOutcome.Prepared, proof)))
                active.readback((active.recoverCommandFacts(original.operationId) as CompanionHttpResult.Success).value!!); server.takeRequest(1, TimeUnit.SECONDS)
                val cold = client(server, root); val count = server.requestCount
                val facts = (cold.recoverCommandFacts(original.operationId) as CompanionHttpResult.Success).value!!
                val origin = CompanionPlaybackRecoveryOrigin.fromCommand(facts, load)!!; assertEquals(count, server.requestCount)
                server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, true, 64, 64, 30, 15))); cold.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
                val next = issue(); val command = original.copy(operationId = WireUuid(next.id), issuedAt = next.issuedAt, expected = empty(personal, 7, 9).expected(), action = Action.PlaySelected(origin.target.wireTarget(), Placement.Now))
                val intent = SubmitPlaybackRecovery(command, origin.operationId, origin.sequence, 4)
                val future = QueueSnapshot(1, 4, listOf(QueueEntry(wireId(210), wireId(211), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))), emptyList(), ContextKind.PersonalChannel, false)
                val ready = (cold.preparePlaybackRecovery(intent, origin, ReceiverKey(wireId(91).value, wireId(22).value), future) as CompanionHttpResult.Success).value
                server.enqueue(reply(pending.copy(operationId = command.operationId, expected = command.expected, action = command.action)))
                assertTrue(cold.submitPlaybackRecovery(ready) is CompanionHttpResult.Success)
                assertEquals("/api/v1/companion/connected/playback-recoveries", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
                assertEquals(intent, (cold.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!.playbackRecoveryIntent)
                assertEquals(1, future.entries.size); assertEquals(ContextKind.PersonalChannel, future.continuation)
            } finally { server.shutdown() }
        }
    }
}
