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
