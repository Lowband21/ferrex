package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectedOperationTransportTest {
    @get:Rule val temporary = TemporaryFolder()
    @Test fun controllerReadbackUsesFrozenTypedRequestRatherThanRecapturingNewerReceiverState() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login",
                serverAuthSessionId = wireId(90).value, controllerDeviceSessionId = wireId(91).value, controllerClientDeviceId = wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val cap = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Seek), true, true, false, false, 64, 64, 30, 15)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(cap)}}""")); client.capabilities()
            var expected = request().expected
            var captures = 0
            val port = ConnectedOperationTransport(scope, client) { op -> captures++; captureConnectedCommand(op, expected, request().issuedAt, request().expiresAt) }
            val controller = CompanionController(port, { 100L }, { wireId(20).value })
            val target = CompanionTarget(ReceiverKey(wireId(23).value, wireId(22).value), "TV", CompanionPlatform.AndroidTv, 1000, setOf(CompanionCapability.Seek))
            controller.bindAuthority(authority); controller.publishTargets(controller.readFence()!!, listOf(target))
            val fence = controller.chooseDestination(target.key)!!
            controller.publishSelection(fence, CompanionSelection(authority, target, wireId(21).value, 2, 1000, target.capabilities))
            controller.publishObservation(fence, CompanionObservation(target.key, 5, wireId(1).value, 6, 3, "display-only", "Episode",
                status = CompanionPlaybackStatus.Playing, positionMillis = 30_000, durationMillis = 100_000, observedAtMillis = 90,
                freshUntilMillis = 900, capabilities = target.capabilities, localGeneration = 4))
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            val outcome = controller.request(CompanionCommand.Seek(32_000)).get(5, TimeUnit.SECONDS)
            assertEquals(CompanionOperationStatus.Unknown, outcome.status)
            assertEquals("/api/v1/companion/connected/capabilities", server.takeRequest(1, TimeUnit.SECONDS)!!.path)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            val original = connectedJson.decodeFromString<SubmitCommand>(sent.body.readUtf8())
            expected = expected.copy(snapshotSequence = 99)
            val receipt = CommandReceipt(1, original.operationId, 2, original.issuedAt, original.expiresAt, original.expected,
                original.action, Execution.Observed, wireId(31), ObservedEffect.Seek(ConfirmedPosition(10, 32_000, 100_000)), null)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(receipt)}}"""))
            assertTrue(controller.readback())
            withTimeout(5000) { controller.state.first { it.operation?.status == CompanionOperationStatus.Observed } }
            assertEquals(1, captures)
            assertEquals("GET", server.takeRequest()!!.method)
            assertEquals(3, server.requestCount)
            // Receipt facts do not overwrite the last actual receiver observation.
            assertEquals(30_000L, controller.state.value.observation?.positionMillis)
        } finally { scope.cancel(); server.shutdown() }
    }
    @Test fun expiredWithoutAuthorizationUnblocksTargetWhileAuthorizedUnknownRetainsRecovery() = runBlocking {
        val server = MockWebServer(); server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login",
                serverAuthSessionId = wireId(90).value, controllerDeviceSessionId = wireId(91).value, controllerClientDeviceId = wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }),
                OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val cap = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.Seek), true, true, false, false, 64, 64, 30, 15)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(cap)}}""")); client.capabilities()
            val port = ConnectedOperationTransport(scope, client) { op -> captureConnectedCommand(op, request().expected, request().issuedAt, request().expiresAt) }
            var operationNumber = 0
            val controller = CompanionController(port, { 100L }, { wireId(if (operationNumber++ == 0) 20 else 40).value })
            val target = CompanionTarget(ReceiverKey(wireId(23).value, wireId(22).value), "TV", CompanionPlatform.AndroidTv, 1000, setOf(CompanionCapability.Seek))
            controller.bindAuthority(authority); controller.publishTargets(controller.readFence()!!, listOf(target))
            val fence = controller.chooseDestination(target.key)!!
            controller.publishSelection(fence, CompanionSelection(authority, target, wireId(21).value, 2, 1000, target.capabilities))
            controller.publishObservation(fence, CompanionObservation(target.key, 5, wireId(1).value, 6, 3, "display-only", "Episode",
                status = CompanionPlaybackStatus.Playing, positionMillis = 30_000, durationMillis = 100_000, observedAtMillis = 90,
                freshUntilMillis = 900, capabilities = target.capabilities, localGeneration = 4))
            val expired = CommandReceipt(1, wireId(20), 2, request().issuedAt, request().expiresAt, request().expected,
                request().action, Execution.Expired, null, null, null)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(expired)}}"""))
            assertEquals(CompanionOperationStatus.Rejected, controller.request(CompanionCommand.Seek(32_000)).get(5, TimeUnit.SECONDS).status)
            assertTrue(CompanionController.canRequest(controller.state.value, CompanionCommand.Seek(32_000), 100))
            assertTrue((client.recover() as CompanionHttpResult.Success).value.isEmpty())
            val authorized = expired.copy(operationId = wireId(40), execution = Execution.Authorized, executionId = wireId(31))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(authorized)}}"""))
            assertEquals(CompanionOperationStatus.Accepted, controller.request(CompanionCommand.Seek(32_000)).get(5, TimeUnit.SECONDS).status)
            val unknown = authorized.copy(sequence = 3, execution = Execution.Unknown)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(unknown)}}"""))
            val outcome = CompletableDeferred<CompanionReceipt>()
            port.readback(controller.state.value.operation!!.operation) { outcome.complete(it) }
            assertEquals(CompanionOperationStatus.Unknown, withTimeout(5000) { outcome.await() }.status)
            val retained = (client.recover() as CompanionHttpResult.Success).value.single()
            assertEquals(wireId(40), retained.operationId)
            assertEquals(CompanionJournalPhase.Uncertain, retained.phase)
            assertFalse(CompanionController.canRequest(controller.state.value, CompanionCommand.Seek(32_000), 100))
            assertEquals(4, server.requestCount)
            assertEquals(30_000L, controller.state.value.observation?.positionMillis)
        } finally { scope.cancel(); server.shutdown() }
    }

}
