package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.io.File
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.SocketPolicy
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConnectedCompanionClientTest {
    @get:Rule val temporary = TemporaryFolder()
    private lateinit var server: MockWebServer
    private lateinit var root: File
    @Volatile private var current = true
    private lateinit var authority: CompanionAuthority
    @Before fun before() {
        server = MockWebServer(); server.start()
        root = temporary.newFolder("journal")
        authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login-1",
                serverAuthSessionId = wireId(90).value, controllerDeviceSessionId = wireId(91).value, controllerClientDeviceId = wireId(92).value)
    }
    @After fun after() { server.shutdown() }
    private fun client(http: OkHttpClient = OkHttpClient(), scope: CompanionAuthority = authority) = ConnectedCompanionClient(
        CompanionHttpBinding(scope, server.url("/").toString(), "fixture-bearer", { current }), http, CompanionCommandJournal(root))
    private fun capabilities(enabled: Boolean) = ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary),
        if (enabled) listOf(ActionKind.Seek) else emptyList(), true, enabled, false, false, 64, 64, 30, 15)
    private inline fun <reified T> enqueue(value: T) { server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")) }
    private fun receipt(original: SubmitCommand, execution: Execution = Execution.Observed) = CommandReceipt(1, original.operationId, 2,
        original.issuedAt, original.expiresAt, original.expected, original.action, execution,
        if (execution == Execution.Observed) wireId(31) else null,
        if (execution == Execution.Observed) ObservedEffect.Seek(ConfirmedPosition(10, 32_000, 100_000)) else null, null)

    @Test fun currentServiceRefusesCommandsAndColdRecoveryNeverSendsOrSelects() = runTest {
        val c = client(); enqueue(capabilities(false)); assertTrue(c.capabilities() is CompanionHttpResult.Success)
        val p = (c.prepare(request()) as CompanionHttpResult.Success).value
        val refused = c.submit(p) as CompanionHttpResult.Failure
        assertEquals(CompanionDelivery.NotDispatched, refused.delivery)
        assertEquals(CompanionHttpFailure.Unavailable, refused.reason)
        val recovered = (client().recover() as CompanionHttpResult.Success).value.single()
        assertEquals(p.operationId, recovered.operationId)
        assertEquals(CompanionJournalPhase.Prepared, recovered.phase)
        assertEquals(1, server.requestCount)
        val other = client(scope = authority.copy(accountId = "other"))
        assertTrue((other.recover() as CompanionHttpResult.Success).value.isEmpty())
        assertFalse(root.walkTopDown().filter { it.isFile }.any { it.readText().contains("fixture-bearer") })
    }

    @Test fun lostAcknowledgementPersistsOriginalBeforeSendAndOnlyExplicitGetRecoversIt() = runTest {
        var intercepted = 0
        val c = client(OkHttpClient.Builder().addInterceptor(Interceptor { intercepted++; it.proceed(it.request()) }).build())
        enqueue(capabilities(true)); c.capabilities()
        val original = request()
        val p = (c.prepare(original) as CompanionHttpResult.Success).value
        server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
        val unknown = c.submit(p) as CompanionHttpResult.Failure
        assertEquals(CompanionDelivery.Uncertain, unknown.delivery)
        assertEquals(2, server.requestCount)
        server.takeRequest(1, TimeUnit.SECONDS)!!
        val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
        assertEquals("POST", sent.method)
        assertEquals("/api/v1/companion/connected/commands", sent.path)
        assertArrayEquals(p.originalBytes(), sent.body.readByteArray())
        assertEquals(0, intercepted)
        assertEquals(CompanionHttpFailure.AlreadyConsumed, (c.submit(p) as CompanionHttpResult.Failure).reason)
        val restarted = client()
        val recovered = (restarted.recover() as CompanionHttpResult.Success).value.single()
        assertEquals(CompanionJournalPhase.Uncertain, recovered.phase)
        assertEquals(2, server.requestCount)
        enqueue(receipt(original))
        assertTrue(restarted.readback(recovered) is CompanionHttpResult.Success)
        val read = server.takeRequest(1, TimeUnit.SECONDS)!!
        assertEquals("GET", read.method)
        assertEquals("/api/v1/companion/connected/commands/${original.operationId.value}", read.path)
        assertTrue((restarted.recover() as CompanionHttpResult.Success).value.isEmpty())
    }

    @Test fun staleCredentialPublicationAndRedirectCannotReplayOrSubstituteAuthority() = runTest {
        val c = client()
        current = false
        assertEquals(CompanionHttpFailure.BindingChanged, (c.targets() as CompanionHttpResult.Failure).reason)
        assertEquals(0, server.requestCount)
        current = true
        val other = MockWebServer(); other.start()
        try {
            server.enqueue(MockResponse().setResponseCode(307).addHeader("Location", other.url("/capture")))
            assertEquals(CompanionHttpFailure.RedirectRefused, (c.targets() as CompanionHttpResult.Failure).reason)
            assertEquals(1, server.requestCount); assertEquals(0, other.requestCount)
        } finally { other.shutdown() }
        server.enqueue(MockResponse().setResponseCode(401))
        assertEquals(401, (c.targets() as CompanionHttpResult.Failure).status)
        assertEquals(2, server.requestCount)
    }

    @Test fun grantStatePreservesCompleteOrdinaryIdentityAndRefusesWrongIncarnation() = runTest {
        val c = client()
        val grant = ConnectedGrant(wireId(21), 2, wireId(30), wireId(22), "2026-10-14T02:10:00Z", emptyList())
        enqueue(snapshot())
        val state = (c.state(grant) as CompanionHttpResult.Success).value!!
        assertEquals(ordinary(), state.context)
        assertEquals(30_000L, state.position?.positionMs)
        assertTrue(state.capabilities.actions.isEmpty())
        enqueue(snapshot().copy(fence = snapshot().fence.copy(incarnation = wireId(99))))
        assertEquals(CompanionHttpFailure.InvalidResponse, (c.state(grant) as CompanionHttpResult.Failure).reason)
        enqueue<ReceiverSnapshot?>(null)
        assertNull((c.state(grant) as CompanionHttpResult.Success).value)
    }

    @Test fun wrongReadbackIdentityAndUnavailableJournalStayUncertainOrNotDispatched() = runTest {
        val c = client()
        val prepared = (c.prepare(request()) as CompanionHttpResult.Success).value
        enqueue(receipt(request()).copy(operationId = wireId(99)))
        val invalid = c.readback(prepared) as CompanionHttpResult.Failure
        assertEquals(CompanionHttpFailure.InvalidResponse, invalid.reason)
        assertEquals(CompanionJournalPhase.Uncertain, (c.recover() as CompanionHttpResult.Success).value.single().phase)
        enqueue(receipt(request()).copy(observed = null))
        assertEquals(CompanionHttpFailure.InvalidResponse, (c.readback(prepared) as CompanionHttpResult.Failure).reason)
        val brokenRoot = temporary.newFile("not-a-directory")
        val broken = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture-bearer", { true }),
            OkHttpClient(), CompanionCommandJournal(brokenRoot))
        assertEquals(CompanionDelivery.NotDispatched, (broken.prepare(request()) as CompanionHttpResult.Failure).delivery)
        assertEquals(2, server.requestCount)
    }
    @Test fun credentialRotationDuringReadRefusesTheDelayedPayload() = runTest {
        val c = client()
        server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
            override fun dispatch(request: okhttp3.mockwebserver.RecordedRequest): MockResponse {
                current = false
                return MockResponse().setBody("""{"status":"success","data":[]}""")
            }
        }
        val result = c.targets() as CompanionHttpResult.Failure
        assertEquals(CompanionHttpFailure.BindingChanged, result.reason)
        assertEquals(CompanionDelivery.ReadOnly, result.delivery)
        assertEquals(1, server.requestCount)
    }

    @Test fun explicitSelectionAndConnectedUpgradeCorrelateTheExactTargetAndGrant() = runTest {
        val c = client()
        val target = ReceiverPresence(wireId(22), wireId(23), wireId(24), "This phone", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T02:10:00Z", PresenceState.Fresh)
        val select = SelectTarget(wireId(25), "2026-10-14T02:00:00Z", target.deviceSessionId, target.incarnation)
        val selected = SelectionGrant(wireId(26), 2, target, listOf("read_target"), "2026-10-14T02:10:00Z", SelectionState.Active)
        enqueue(selected)
        assertEquals(selected, (c.select(select) as CompanionHttpResult.Success).value)
        val selectCall = server.takeRequest(1, TimeUnit.SECONDS)!!
        assertEquals("/api/v1/companion/grants", selectCall.path)
        assertEquals(select, connectedJson.decodeFromString<SelectTarget>(selectCall.body.readUtf8()))
        val connect = ConnectSelection(wireId(27), "2026-10-14T02:00:00Z", selected.grantId, selected.revision)
        val upgraded = ConnectedGrant(wireId(28), 3, selected.grantId, target.incarnation, selected.expiresAt, emptyList())
        enqueue(upgraded)
        assertEquals(upgraded, (c.connect(connect) as CompanionHttpResult.Success).value)
        val upgradeCall = server.takeRequest(1, TimeUnit.SECONDS)!!
        assertEquals("/api/v1/companion/connected/grants", upgradeCall.path)
        assertEquals(connect, connectedJson.decodeFromString<ConnectSelection>(upgradeCall.body.readUtf8()))
        enqueue(upgraded.copy(selectionGrantId = wireId(99)))
        assertEquals(CompanionDelivery.Uncertain, (c.connect(connect) as CompanionHttpResult.Failure).delivery)
        assertEquals(3, server.requestCount)
    }

}
