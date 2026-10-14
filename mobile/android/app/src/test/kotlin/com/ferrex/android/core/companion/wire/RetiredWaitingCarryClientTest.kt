package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import com.ferrex.android.ui.companion.PhoneCompanionActions
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class RetiredWaitingCarryClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = request().issuedAt
    private val until = request().expiresAt
    private fun issue() = CompanionRequestIdentity.issue(CompanionServiceClock.capture(at, 1000), 1000)
    private fun authority(server: MockWebServer, session: Int = 99) = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub-$session",
        wireId(session).value, wireId(91).value, wireId(92).value)
    private fun client(server: MockWebServer, root: java.io.File = temporary.newFolder()) = ConnectedCompanionClient(
        CompanionHttpBinding(authority(server), server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(root))
    private fun idle() = snapshot().copy(fence = snapshot().fence.copy(incarnation = wireId(23)), context = null, state = RuntimeState.Idle, position = null,
        capabilities = ReceiverCapabilities(ContextKind.entries, listOf(ActionKind.PlaySelected)))
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
    private fun caps() = ConnectedServiceCapabilities(1, ContextKind.entries, listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15)
    private fun source(server: MockWebServer, queue: QueueSnapshot): RecoveredCompanionBoundary {
        val id = issue(); val ended = snapshot().copy(state = RuntimeState.Ended)
        val original = SubmitQueueBoundary(1, WireUuid(id.id), id.issuedAt, until, 2, ended.expected(), ended,
            buildJsonObject { put("kind", "ordinary"); put("request", buildJsonObject { put("terminal", "eof") }) })
        val waiting = QueueBoundaryReceipt(1, original.operationId, 3, at, until, original.expected, 3,
            QueueBoundaryChoice.ResumeContinuation(queue.continuation!!), QueueBoundaryState.Waiting, true, null, null, null)
        val retired = RetiredQueueBoundaryFacts(1, wireId(90), true, true, waiting, queue, false)
        return RecoveredCompanionBoundary(original.operationId, authority(server, 90), wireId(90), wireId(92), ReceiverKey(wireId(91).value, wireId(22).value),
            CompanionJournalPhase.Retired, original, connectedJson.encodeToString(original), waiting, retiredFacts = retired)
    }
    private fun command(target: StartTarget): SubmitCommand {
        val id = issue()
        return SubmitCommand(1, WireUuid(id.id), id.issuedAt, until, wireId(21), 1, idle().expected(), Action.PlaySelected(target, Placement.Now))
    }
    private fun receipt(command: SubmitCommand) = CommandReceipt(1, command.operationId, 1, at, until, command.expected, command.action, Execution.Pending, null, null, null)

    @Test fun explicitWaitingOrAcceptedHeadCarryUsesTwoQueueCasAndColdNoLoadFactsNeverMintPermit() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            for (kind in ContextKind.entries) {
                val root = temporary.newFolder(); val client = client(server, root)
                server.enqueue(reply(caps())); client.capabilities(); server.takeRequest(1, TimeUnit.SECONDS)
                val head = StartTarget.OrdinaryMedia(ordinary().binding.mediaId, StartIntent.Resume)
                val entries = if (kind == ContextKind.Ordinary) listOf(QueueEntry(wireId(40), wireId(41), head), QueueEntry(wireId(42), wireId(43), head)) else emptyList()
                val oldQueue = QueueSnapshot(1, 7, entries, emptyList(), if (kind == ContextKind.PersonalChannel) kind else ContextKind.FiniteChannel, false)
                val original = source(server, oldQueue)
                val origin = CompanionRetiredWaitingOrigin.fromBoundary(original)!!
                val target = when (kind) { ContextKind.Ordinary -> head; ContextKind.FiniteChannel -> StartTarget.FiniteChannel(wireId(101)); ContextKind.PersonalChannel -> StartTarget.PersonalChannel(wireId(101)) }
                val command = command(target); val destination = QueueSnapshot(1, 2, emptyList(), emptyList(), null, false)
                val intent = SubmitQueueReturnResume(command, destination.revision, RetiredWaitingQueue(origin.operationId, oldQueue.revision))
                val receiver = ReceiverKey(wireId(91).value, wireId(23).value); val before = server.requestCount
                assertEquals(CompanionDelivery.NotDispatched, (client.prepareQueueReturnResume(intent, receiver, destination) as CompanionHttpResult.Failure).delivery)
                assertEquals(CompanionDelivery.NotDispatched, (client.prepareRetiredQueuePlaybackResume(intent.copy(retiredQueue = intent.retiredQueue!!.copy(expectedQueueRevision = 6)), origin, receiver, destination) as CompanionHttpResult.Failure).delivery)
                assertEquals(CompanionDelivery.NotDispatched, (client.prepareRetiredQueuePlaybackResume(intent, origin, receiver, destination.copy(continuation = ContextKind.FiniteChannel)) as CompanionHttpResult.Failure).delivery)
                assertEquals(before, server.requestCount)
                val prepared = (client.prepareRetiredQueuePlaybackResume(intent, origin, receiver, destination) as CompanionHttpResult.Success).value
                server.enqueue(reply(receipt(command))); assertTrue(client.submitQueueReturnResume(prepared) is CompanionHttpResult.Success)
                val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
                assertEquals(if (kind == ContextKind.Ordinary) "/api/v1/companion/connected/queue-playback-resumes" else "/api/v1/companion/connected/queue-return-resumes", sent.path)
                assertEquals(connectedJson.encodeToString(intent), sent.body.readUtf8()); assertEquals(entries, origin.queue.entries)
                assertEquals(CompanionDelivery.NotDispatched, (client.submitQueueReturnResume(prepared) as CompanionHttpResult.Failure).delivery)
                val cold = client(server, root); val count = server.requestCount
                assertEquals(intent, (cold.recoverCommandFacts(command.operationId) as CompanionHttpResult.Success).value!!.queueReturnIntent)
                assertEquals(count, server.requestCount)
            }
            val client = client(server)
            val old = command(StartTarget.FiniteChannel(wireId(101))).copy(expected = idle().expected().copy(fence = snapshot().fence))
            val noLoad = ChannelStartReply.Facts(receipt(old).copy(sequence = 2, execution = Execution.Observed), ChannelStartOutcome.Waiting)
            val retired = RetiredCommandFacts(1, wireId(90), RecoveredEndpoint.Receiver, true, true, noLoad.receipt, false)
            server.enqueue(reply(retired.copy(lastReceipt = retired.lastReceipt.copy(action = Action.PlaySelected(StartTarget.FiniteChannel(wireId(999)), Placement.Now)))))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.retiredReceiverNoLoadFacts(client.authority.serverOrigin, wireId(90), noLoad) as CompanionHttpResult.Failure).reason)
            server.takeRequest(1, TimeUnit.SECONDS)
            server.enqueue(reply(retired)); assertEquals(retired, (client.retiredReceiverNoLoadFacts(client.authority.serverOrigin, wireId(90), noLoad) as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val knownQueue = QueueSnapshot(1, 9, emptyList(), emptyList(), ContextKind.FiniteChannel, false)
            assertNotNull(CompanionRetiredWaitingOrigin.fromQueueReturn(authority(server, 90), ReceiverKey(wireId(91).value, wireId(22).value), SubmitQueueReturnResume(old, 7), noLoad, retired, knownQueue))
            assertNull(CompanionRetiredWaitingOrigin.fromQueueReturn(authority(server, 90), ReceiverKey(wireId(91).value, wireId(22).value), SubmitQueueReturnResume(old, 7), noLoad.copy(outcome = null), retired, knownQueue))
        } finally { server.shutdown() }
    }

    @Test fun gatewayExplicitRestorationKeepsCurrentDestinationAndRefusesStaleDisplayedQueueBeforeSubmit() = runBlocking {
        val server = MockWebServer(); server.start(); val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val revision = AtomicLong(2); val submitted = java.util.concurrent.CopyOnWriteArrayList<SubmitQueueReturnResume>()
        try {
            val receiver = ReceiverPresence(wireId(23), wireId(91), wireId(92), "This phone", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T02:05:00Z", PresenceState.Fresh)
            val selected = SelectionGrant(wireId(70), 1, receiver, emptyList(), receiver.expiresAt, SelectionState.Active)
            val grant = ConnectedGrant(wireId(71), 1, selected.grantId, receiver.incarnation, receiver.expiresAt, listOf(ActionKind.PlaySelected))
            val origin = CompanionRetiredWaitingOrigin.fromBoundary(source(server, QueueSnapshot(1, 7, emptyList(), emptyList(), ContextKind.FiniteChannel, false)))!!
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                    "/api/v1/companion/connected/capabilities" -> reply(caps())
                    "/api/v1/companion/targets" -> reply(listOf(receiver))
                    "/api/v1/companion/grants" -> reply(selected)
                    "/api/v1/companion/connected/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(idle())
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(QueueSnapshot(1, revision.get(), emptyList(), emptyList(), null, false))
                    "/api/v1/companion/connected/grants/${grant.grantId.value}/queue/return-target?origin_operation_id=${origin.operationId.value}" ->
                        reply<QueueReturnTargetFacts?>(QueueReturnTargetFacts(1, revision.get(), StartTarget.FiniteChannel(wireId(101)), origin.locator()))
                    "/api/v1/companion/connected/queue-return-resumes" -> {
                        val intent = connectedJson.decodeFromString<SubmitQueueReturnResume>(request.body.readUtf8()); submitted += intent; reply(receipt(intent.command))
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) }); gateway.bind(client(server))
            assertTrue(gateway.refresh()); assertTrue(gateway.chooseDestination(ReceiverKey(wireId(91).value, wireId(23).value)))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 2L) delay(10) }
            val actions = PhoneCompanionActions(gateway, { 1000 }); val target = CompanionStartTarget.FiniteChannel(wireId(101).value)
            val displayed = CompanionActionFence.capture(gateway.controller.state.value)!!
            assertFalse(actions.stageDisplayedRetiredQueuePlaybackResume(origin, target, displayed))
            assertTrue(actions.stageDisplayedResolvedQueueReturn(displayed, origin)); assertFalse(actions.playChoice.value!!.nextAvailable)
            val choice = actions.playChoice.value!!; revision.set(3); assertTrue(gateway.refresh())
            val count = server.requestCount
            assertNull(actions.choosePlacement(choice, com.ferrex.android.core.companion.Placement.Now)); assertEquals(count, server.requestCount); assertTrue(submitted.isEmpty())
            assertTrue(actions.stageDisplayedResolvedQueueReturn(CompanionActionFence.capture(gateway.controller.state.value)!!, origin))
            assertNotNull(actions.choosePlacement(com.ferrex.android.core.companion.Placement.Now))
            withTimeout(5000) { while (submitted.isEmpty()) delay(10) }
            assertEquals(3L, submitted.single().expectedQueueRevision); assertEquals(origin.locator(), submitted.single().retiredQueue)
            assertEquals(ReceiverKey(wireId(91).value, wireId(23).value), gateway.controller.state.value.destination!!.key)
            assertNull(gateway.controller.state.value.observation!!.sessionId); gateway.close()
        } finally { scope.cancel(); server.shutdown() }
    }
}
