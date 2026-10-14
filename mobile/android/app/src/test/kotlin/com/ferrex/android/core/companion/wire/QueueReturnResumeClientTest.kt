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

class QueueReturnResumeClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt; private val until = request().expiresAt
    private fun id(n: Int) = WireUuid(UUID((Instant.parse(at).toEpochMilli() shl 16) or 0x7000L or n.toLong(), Long.MIN_VALUE or n.toLong()).toString())
    private fun empty(generation: Long = 4, sequence: Long = 5) = snapshot().copy(fence = snapshot().fence.copy(localGeneration = generation), sequence = sequence,
        context = null, position = null, state = RuntimeState.Idle, capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected)))
    private fun receiver() = ReceiverKey(wireId(60).value, wireId(22).value)
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun client(server: MockWebServer, root: java.io.File) = ConnectedCompanionClient(CompanionHttpBinding(
        CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value),
        server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
    @Test fun waitingReturnIsNewExactOnceIntentWithFactualColdReadbackAndNoEofReplayOrNativePermit() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val root = temporary.newFolder(); val client = client(server, root)
            server.enqueue(reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)))
            assertTrue(client.capabilities() is CompanionHttpResult.Success); server.takeRequest(1, TimeUnit.SECONDS)
            for (personal in listOf(false, true)) {
                val target = if (personal) StartTarget.PersonalChannel(wireId(101)) else StartTarget.FiniteChannel(wireId(101))
                val kind = if (personal) ContextKind.PersonalChannel else ContextKind.FiniteChannel
                val command = SubmitCommand(1, id(if (personal) 2 else 1), at, until, wireId(21), 2, empty().expected(), Action.PlaySelected(target, Placement.Now))
                val intent = SubmitQueueReturnResume(command, 3)
                val queue = QueueSnapshot(1, 3, emptyList(), emptyList(), kind, false)
                val before = server.requestCount
                val future = QueueEntry(wireId(80), wireId(81), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
                for (bad in listOf(queue.copy(entries = listOf(future)), queue.copy(boundaryPending = true), queue.copy(revision = 4), queue.copy(continuation = ContextKind.Ordinary)))
                    assertTrue(client.prepareQueueReturnResume(intent, receiver(), bad) is CompanionHttpResult.Failure)
                assertTrue(client.prepareQueueReturnResume(intent.copy(command = command.copy(expected = snapshot().expected())), receiver(), queue) is CompanionHttpResult.Failure)
                assertEquals(before, server.requestCount)
                val prepared = (client.prepareQueueReturnResume(intent, receiver(), queue) as CompanionHttpResult.Success).value
                val pending = CommandReceipt(1, command.operationId, 1, at, until, command.expected, command.action, Execution.Pending, null, null, null)
                server.enqueue(reply(pending)); assertEquals(pending, (client.submitQueueReturnResume(prepared) as CompanionHttpResult.Success).value)
                val posted = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals("/api/v1/companion/connected/queue-return-resumes", posted.path); assertArrayEquals(prepared.originalBytes(), posted.body.readByteArray())
                assertTrue(client.submitQueueReturnResume(prepared) is CompanionHttpResult.Failure)
                val cold = (client(server, root).recover() as CompanionHttpResult.Success).value.single { it.operationId == command.operationId }
                assertEquals(intent, cold.queueReturnIntent); assertEquals(wireId(60), cold.originalReceiverDeviceSessionId)
                val waiting = pending.copy(sequence = 2, execution = Execution.Observed, reason = "arbitrary reason")
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(waiting, ChannelStartOutcome.Waiting)))
                assertEquals(waiting, (client.readback(cold) as CompanionHttpResult.Success).value)
                val get = server.takeRequest(1, TimeUnit.SECONDS)!!; assertEquals("GET", get.method); assertTrue(get.path!!.endsWith("/channel-start"))
                assertTrue((client.recover() as CompanionHttpResult.Success).value.none { it.operationId == command.operationId })
                // A later explicit intent uses the successor queue CAS, never the settled Waiting operation.
                val newCommand = command.copy(operationId = id(if (personal) 4 else 3), expected = empty(6, 7).expected())
                val newIntent = SubmitQueueReturnResume(newCommand, 4)
                val successor = queue.copy(revision = 4)
                val capturedNew = (client.prepareQueueReturnResume(newIntent, receiver(), successor) as CompanionHttpResult.Success).value
                val newPending = pending.copy(operationId = newCommand.operationId, expected = newCommand.expected)
                server.enqueue(reply(newPending)); assertEquals(newPending, (client.submitQueueReturnResume(capturedNew) as CompanionHttpResult.Success).value)
                server.takeRequest(1, TimeUnit.SECONDS)
                // A new canonical first reply uses the existing idle channel pipeline, never an old Prepared ticket.
                val ticket = ChannelPlaybackTicket(wireId(100), wireId(101), wireId(102), wireId(103), 7, null, ordinary().binding.mediaId, 1000)
                val p: PreparedPlayback = if (!personal) PreparedPlayback.FiniteChannel(8, 9, ticket, 13, 1000) else PreparedPlayback.PersonalChannel(8, 9,
                    PersonalChannelPlaybackTicket(ticket.directiveId, ticket.channelId, ticket.sessionId, ticket.occurrenceId, ticket.serverGeneration, null,
                        ticket.mediaId, ticket.resumePositionMs, ChannelViewingBinding(1, wireId(110), wireId(111), wireId(112), ordinary().binding.canonicalMediaKey,
                            ProgressPolicy.Independent, wireId(113), 2)), 13, 1000)
                val runtime = empty(7, 8); val permit = ExecutionPermit(wireId(50), newCommand.operationId, until, runtime.expected(), newCommand.action, p)
                val authorized = newPending.copy(sequence = 2, execution = Execution.Authorized, executionId = permit.executionId)
                val delivery = CommandDelivery(1, newPending, "a".repeat(64))
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Prepare(authorized, permit)))
                val token = ((client.authorizeChannelStart(delivery, runtime) as CompanionHttpResult.Success).value as ChannelStartResult.Prepared).authorization
                server.takeRequest(1, TimeUnit.SECONDS); assertEquals(13L, when (val preparedPlayback = token.permit.prepared!!) {
                    is PreparedPlayback.FiniteChannel -> preparedPlayback.initialViewingRevision
                    is PreparedPlayback.PersonalChannel -> preparedPlayback.initialViewingRevision
                    is PreparedPlayback.Ordinary -> error("Wrong fixture")
                })
                assertNotNull(token.takeForExecutor()); assertNull(token.takeForExecutor())
                server.enqueue(reply<ChannelStartReply>(ChannelStartReply.Facts(authorized, ChannelStartOutcome.Prepared)))
                assertTrue((client.authorizeChannelStart(delivery, runtime) as CompanionHttpResult.Success).value is ChannelStartResult.Facts)
                server.takeRequest(1, TimeUnit.SECONDS)
            }
            assertTrue(root.walkTopDown().filter { it.extension == "json" }.none { val text = it.readText(); text.contains("\"permit\"") || text.contains("\"eof\"") || text.contains("continuation_id") })
        } finally { server.shutdown() }
    }
    @Test fun actualGatewayQueueFrameRefusesFutureEntryAndStaleChoiceThenCapturesLatestExplicitReturn() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val queueRevision = java.util.concurrent.atomic.AtomicLong(3)
        val futurePresent = java.util.concurrent.atomic.AtomicBoolean(true)
        val submitted = java.util.concurrent.CopyOnWriteArrayList<SubmitQueueReturnResume>()
        try {
            val client = client(server, temporary.newFolder()); val base = Instant.parse(at)
            val presence = ReceiverPresence(wireId(22), wireId(60), wireId(63), "Living room", ReceiverPlatform.AndroidTv, 1, base.plusSeconds(300).toString(), PresenceState.Fresh)
            val selected = SelectionGrant(wireId(70), 1, presence, emptyList(), base.plusSeconds(300).toString(), SelectionState.Active)
            val grant = ConnectedGrant(wireId(71), 1, selected.grantId, wireId(22), base.plusSeconds(300).toString(), listOf(ActionKind.PlaySelected))
            val future = QueueEntry(wireId(80), wireId(81), StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                    "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15))
                    "/api/v1/companion/targets" -> reply(listOf(presence))
                    "/api/v1/companion/grants" -> reply(selected)
                    "/api/v1/companion/connected/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(empty())
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(QueueSnapshot(1, queueRevision.get(), if (futurePresent.get()) listOf(future) else emptyList(), emptyList(), ContextKind.PersonalChannel, false))
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue/return-target" -> reply<QueueReturnTargetFacts?>(QueueReturnTargetFacts(1, queueRevision.get(), StartTarget.PersonalChannel(wireId(101))))
                    "/api/v1/companion/connected/queue-return-resumes" -> {
                        val intent = connectedJson.decodeFromString<SubmitQueueReturnResume>(request.body.readUtf8()); submitted += intent
                        reply(CommandReceipt(1, intent.command.operationId, 1, at, until, intent.command.expected, intent.command.action, Execution.Pending, null, null, null))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
            gateway.bind(client); assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(receiver()))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 3L) delay(10) }
            val actions = com.ferrex.android.ui.companion.PhoneCompanionActions(gateway, { 1000 })
            val target = CompanionStartTarget.PersonalChannel(wireId(101).value)
            val first = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertFalse(actions.stageDisplayedQueueReturnResume(target, first)); assertTrue(submitted.isEmpty())
            futurePresent.set(false); queueRevision.set(4); assertTrue(gateway.refresh())
            val displayed = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertFalse(actions.stageDisplayedQueueReturnResume(CompanionStartTarget.FiniteChannel(wireId(101).value), displayed))
            assertFalse(actions.stageDisplayedQueueReturnResume(CompanionStartTarget.PersonalChannel(wireId(102).value), displayed))
            assertTrue(actions.stageDisplayedQueueReturnResume(target, displayed)); val oldChoice = actions.playChoice.value!!
            assertFalse(oldChoice.nextAvailable)
            queueRevision.set(5); assertTrue(gateway.refresh()); val before = server.requestCount
            assertNull(actions.choosePlacement(oldChoice, com.ferrex.android.core.companion.Placement.Now))
            assertEquals(before, server.requestCount); assertTrue(submitted.isEmpty())
            assertTrue(actions.stageDisplayedQueueReturnResume(target, CompanionActionFence.capture(gateway.controller.state.value)!!))
            val result = actions.choosePlacement(actions.playChoice.value!!, com.ferrex.android.core.companion.Placement.Now)!!
            assertEquals(CompanionOperationStatus.Accepted, withContext(Dispatchers.IO) { result.get(5, TimeUnit.SECONDS) }.status)
            val intent = submitted.single(); assertEquals(5L, intent.expectedQueueRevision); assertEquals(empty().expected(), intent.command.expected)
            val cold = (client.recover() as CompanionHttpResult.Success).value.single { it.operationId == intent.command.operationId }
            assertEquals(intent, cold.queueReturnIntent)
            assertEquals(receiver(), gateway.controller.state.value.destination!!.key)
            assertEquals(CompanionPlaybackStatus.Idle, gateway.controller.state.value.observation!!.status)
            assertEquals(5L, gateway.controller.state.value.observation!!.queueRevision)
            gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }
}
