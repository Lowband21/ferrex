package com.ferrex.android.core.companion.wire

import com.ferrex.android.core.companion.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class CompanionPresenceClientTest {
    @get:Rule val temporary = TemporaryFolder()
    @Test fun ownEnrollmentAndCasRegistrationRejectForeignIdentityAndNeverRetryUncertainMutation() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val authority = CompanionAuthority(server.url("/").toString().trimEnd('/'), "account", "login", "pub",
                wireId(90).value, wireId(91).value, wireId(92).value)
            val client = ConnectedCompanionClient(CompanionHttpBinding(authority, server.url("/").toString(), "fixture", { true }), OkHttpClient(), CompanionCommandJournal(temporary.newFolder()))
            val own = ReceiverPresence(wireId(22), wireId(91), wireId(92), "Phone", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T02:01:00Z", PresenceState.Revoked)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(own)}}"""))
            assertEquals(own, (client.currentReceiver() as CompanionHttpResult.Success).value)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val registration = RegisterReceiver(wireId(30), "2026-10-14T02:00:00Z", own.incarnation, ReceiverPlatform.AndroidPhone, 1, emptyList())
            server.enqueue(MockResponse().setResponseCode(503))
            assertEquals(CompanionDelivery.Uncertain, (client.register(registration) as CompanionHttpResult.Failure).delivery)
            val sent = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("POST", sent.method)
            assertEquals(registration, connectedJson.decodeFromString<RegisterReceiver>(sent.body.readUtf8()))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(own.copy(deviceSessionId = wireId(94)))}}"""))
            assertEquals(CompanionHttpFailure.InvalidResponse, (client.registration(registration.requestId) as CompanionHttpResult.Failure).reason)
            assertEquals("GET", server.takeRequest(1, TimeUnit.SECONDS)!!.method)
            val selection = SelectionGrant(wireId(40), 2, own, emptyList(), own.expiresAt, SelectionState.Active)
            server.enqueue(MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(selection)}}"""))
            val renew = RenewSelection(wireId(41), registration.issuedAt, 1)
            assertEquals(selection, (client.renew(selection.grantId, renew) as CompanionHttpResult.Success).value)
            val renewal = server.takeRequest(1, TimeUnit.SECONDS)!!
            assertEquals("PUT", renewal.method)
            assertEquals(renew, connectedJson.decodeFromString<RenewSelection>(renewal.body.readUtf8()))
            assertEquals(CompanionDelivery.NotDispatched, (client.register(registration.copy(supportedActions = listOf("play"))) as CompanionHttpResult.Failure).delivery)
            assertEquals(4, server.requestCount)
        } finally { server.shutdown() }
    }
}
