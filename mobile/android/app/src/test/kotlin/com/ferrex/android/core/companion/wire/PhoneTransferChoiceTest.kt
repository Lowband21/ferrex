package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import com.ferrex.android.ui.companion.PhoneCompanionActions
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class PhoneTransferChoiceTest {
    @get:Rule val temporary = TemporaryFolder()
    private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")

    @Test fun optedInRejectedPlayCarriesExactBlockerThroughExplicitConsentAndFencesStaleOrChangedChoices() = runBlocking {
        for (mode in listOf("accepted", "stale_blocker", "changed_selection")) {
            val server = MockWebServer(); server.start()
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
            val requests = java.util.concurrent.CopyOnWriteArrayList<String>()
            val plays = java.util.concurrent.CopyOnWriteArrayList<SubmitCommand>()
            val separate = java.util.concurrent.CopyOnWriteArrayList<SubmitSeparatePlayback>()
            try {
                val at = "2026-10-14T02:00:00Z"; val until = "2026-10-14T02:05:00Z"
                val presence = ReceiverPresence(wireId(22), wireId(60), wireId(63), "Living room", ReceiverPlatform.AndroidTv, 1, until, PresenceState.Fresh)
                val other = presence.copy(incarnation = wireId(23), deviceSessionId = wireId(61), clientDeviceId = wireId(64))
                val selected = SelectionGrant(wireId(70), 1, presence, emptyList(), until, SelectionState.Active)
                val grant = ConnectedGrant(wireId(71), 1, selected.grantId, presence.incarnation, until, listOf(ActionKind.PlaySelected))
                val idle = snapshot().copy(context = null, position = null, state = RuntimeState.Idle,
                    capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
                val blocker = PlaybackBlocker(wireId(112), presence.clientDeviceId, wireId(114), listOf(PlaybackRecoveryAction.ChooseFreshPlayback), 7)
                fun receipt(command: SubmitCommand) = CommandReceipt(1, command.operationId, 1, command.issuedAt,
                    command.expiresAt, command.expected, command.action, Execution.Pending, null, null, null)
                server.dispatcher = object : Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        requests += "${request.method} ${request.path}"
                        return when (request.path) {
                            "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, at))
                            "/api/v1/companion/connected/capabilities?reliable_transfer_version=2" -> reply(ConnectedServiceCapabilities(1,
                                listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected), true, true, true, false, 64, 64, 30, 15, 2))
                            "/api/v1/companion/targets" -> reply(listOf(presence, other))
                            "/api/v1/companion/grants" -> reply(selected)
                            "/api/v1/companion/connected/grants" -> reply(grant)
                            "/api/v1/companion/connected/grants/${grant.grantId.value}/state" -> reply(idle)
                            "/api/v1/companion/connected/grants/${grant.grantId.value}/session" -> reply<PlaybackSession?>(null)
                            "/api/v1/companion/connected/grants/${grant.grantId.value}/queue" -> reply(QueueSnapshot(1, 1, emptyList(), emptyList(), null, false))
                            "/api/v1/companion/connected/commands?reliable_transfer_version=2" -> {
                                plays += connectedJson.decodeFromString<SubmitCommand>(request.body.readUtf8())
                                MockResponse().setResponseCode(409).setBody("""{"error":{"code":"receiver_busy","delivery":"rejected","blocker":${connectedJson.encodeToString(blocker)}}}""")
                            }
                            "/api/v1/companion/connected/separate-starts" -> {
                                val body = connectedJson.decodeFromString<SubmitSeparatePlayback>(request.body.readUtf8()); separate += body
                                if (mode == "stale_blocker") MockResponse().setResponseCode(409).setBody("""{"error":{"code":"operation_changed","delivery":"rejected"}}""")
                                else reply(receipt(body.command))
                            }
                            else -> MockResponse().setResponseCode(404)
                        }
                    }
                }
                val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value,
                    wireId(91).value, wireId(92).value)
                val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }),
                    OkHttpClient(), CompanionCommandJournal(temporary.newFolder()), reliablePlaybackRequested = true)
                val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) })
                try {
                    gateway.bind(client); assertTrue(gateway.refresh())
                    assertTrue(client.reliableControllerAvailable())
                    assertFalse(client.reliableAvailable()) // No socket or local executor is needed for HTTP recovery.
                    val receiver = ReceiverKey(presence.deviceSessionId.value, presence.incarnation.value)
                    assertTrue(gateway.chooseDestination(receiver))
                    withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 1L) delay(10) }
                    val actions = PhoneCompanionActions(gateway, { 1000 })
                    val target = CompanionStartTarget.Movie(wireId(111).value, CompanionStartIntent.Resume)
                    assertTrue(actions.stagePlay(target, "Fixture movie"))
                    val submitted = actions.choosePlacement(actions.playChoice.value!!, com.ferrex.android.core.companion.Placement.Now)!!
                    val rejected = withContext(Dispatchers.IO) { submitted.get(5, TimeUnit.SECONDS) }
                    assertEquals(CompanionOperationStatus.Rejected, rejected.status)
                    val pending = gateway.controller.state.value.operation!!
                    assertEquals(plays.single().operationId.value, pending.operation.id)
                    assertEquals(blocker, pending.failure!!.blocker)
                    assertEquals(CompanionRecoveryAction.StartSeparately, pending.failure.recovery)
                    assertTrue(actions.stageBlockedSeparateStart(pending))
                    val consent = actions.separateStartChoice.value!!
                    assertEquals(target, consent.target); assertTrue(separate.isEmpty())
                    if (mode == "changed_selection") {
                        assertNotNull(gateway.controller.chooseDestination(ReceiverKey(other.deviceSessionId.value, other.incarnation.value)))
                        assertFalse(actions.confirmSeparateStart(consent)); assertTrue(separate.isEmpty())
                    } else {
                        assertTrue(actions.confirmSeparateStart(consent))
                        withTimeout(5000) { while (gateway.controller.state.value.operation?.status == CompanionOperationStatus.Sending) delay(10) }
                        val fresh = separate.single()
                        assertNotEquals(plays.single().operationId, fresh.command.operationId)
                        assertNotEquals(blocker.operationId, fresh.command.operationId)
                        assertEquals(plays.single().action, fresh.command.action)
                        assertEquals(plays.single().expected, fresh.command.expected)
                        assertEquals(blocker.operationId, fresh.blockerOperationId); assertEquals(7L, fresh.expectedBlockerSequence)
                        assertTrue(fresh.acknowledgePreviousOutputMayContinue)
                        assertEquals(if (mode == "accepted") CompanionOperationStatus.Accepted else CompanionOperationStatus.Rejected,
                            gateway.controller.state.value.operation!!.status)
                        assertFalse(actions.confirmSeparateStart(consent)) // No consent/POST replay, including stale CAS.
                    }
                    assertEquals(pending, gateway.controller.state.value.operationJournal.single { it.operation.id == pending.operation.id })
                    assertEquals(1, plays.size)
                    assertTrue(requests.none { it.contains(blocker.operationId!!.value) || it.contains("/executor") })
                } finally { gateway.close() }
            } finally { scope.cancel(); server.shutdown() }
        }
    }

    @Test fun dismissingWhileTheSourceGrantArrivesCannotReviveAnOldPairChoiceOrChangeNormalDestination() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val sourceRead = CountDownLatch(1); val release = CountDownLatch(1); val reads = AtomicInteger()
        try {
            val base = "2026-10-14T02:00:00Z"
            val expires = "2026-10-14T02:05:00Z"
            val source = ReceiverPresence(wireId(22), wireId(60), wireId(61), "Living room", ReceiverPlatform.AndroidTv, 1, expires, PresenceState.Fresh)
            val destination = ReceiverPresence(wireId(23), wireId(63), wireId(64), "Desktop", ReceiverPlatform.Iced, 1, expires, PresenceState.Fresh)
            val grant = SelectionGrant(wireId(70), 1, source, emptyList(), expires, SelectionState.Active)
            val connected = ConnectedGrant(wireId(71), 1, grant.grantId, source.incarnation, expires, listOf(ActionKind.Transfer))
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 10, 30, 300, 16, 64, 30, 256, base))
                    "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer), true, true, true, true, 64, 64, 30, 15))
                    "/api/v1/companion/targets" -> reply(listOf(source, destination))
                    "/api/v1/companion/grants" -> reply(grant)
                    "/api/v1/companion/connected/grants" -> reply(connected)
                    "/api/v1/companion/connected/grants/${connected.grantId.value}/state" -> {
                        if (reads.incrementAndGet() == 3) { sourceRead.countDown(); release.await(5, TimeUnit.SECONDS) }
                        reply(snapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer))))
                    }
                    "/api/v1/companion/connected/grants/${connected.grantId.value}/queue" -> reply(QueueSnapshot(1, 1, emptyList(), emptyList(), null, false))
                    else -> MockResponse().setResponseCode(404)
                }
            }
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub", wireId(90).value, wireId(91).value, wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val transport = object : CompanionOperationTransport {
                override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("No effect may be submitted")
                override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) = error("No operation exists")
            }
            val gateway = CompanionGateway(scope, { 1000 }, queueFactory = { ConnectedQueuePort(it) }, transferFactory = { transport })
            gateway.bind(client); assertTrue(gateway.refresh())
            val from = ReceiverKey(source.deviceSessionId.value, source.incarnation.value)
            val to = ReceiverKey(destination.deviceSessionId.value, destination.incarnation.value)
            assertTrue(gateway.chooseDestination(from))
            withTimeout(5000) { while (gateway.controller.state.value.observation?.queueRevision != 1L) delay(10) }
            val actions = PhoneCompanionActions(gateway, { 1000 })
            val staging = async(Dispatchers.Default) { actions.stageTransfer(from, to) }
            assertTrue(sourceRead.await(5, TimeUnit.SECONDS))
            assertTrue(actions.transferPreparing.value)
            actions.closeChoices(); release.countDown()
            assertFalse(withTimeout(5000) { staging.await() })
            assertNull(actions.transferChoice.value)
            assertFalse(actions.transferPreparing.value)
            assertEquals(from, gateway.controller.state.value.destination?.key)
            assertNull(gateway.controller.state.value.operation)
            assertEquals(4, reads.get())
            val requests = generateSequence { server.takeRequest(50, TimeUnit.MILLISECONDS) }.toList()
            assertFalse(requests.any { it.path == "/api/v1/companion/connected/commands" })
            assertEquals(2, requests.count { it.path == "/api/v1/companion/grants" })
        } finally { release.countDown(); scope.cancel(); server.shutdown() }
    }
}
