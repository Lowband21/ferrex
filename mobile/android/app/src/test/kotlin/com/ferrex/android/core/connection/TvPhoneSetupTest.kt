package com.ferrex.android.core.connection

import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.auth.tv.TvAuthorizationLink
import com.ferrex.android.core.connection.PhoneTvSetupCoordinator.Stage
import java.util.Base64
import java.util.concurrent.Executors
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Both halves of "Set up with your phone" through the real native library and a real local
 * network connection: the TV's invite, the phone's confirmation, the TV's connect with the
 * phone's link, and the TV's sign-in code reaching the phone's review.
 */
class TvPhoneSetupTest {
    private val ui = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
    private val scope = CoroutineScope(SupervisorJob() + ui)

    @After fun close() {
        scope.cancel()
        ui.close()
    }

    @Test fun aScannedTvConnectsToThePhonesServerAndSendsItsSignInCodeBack() = runBlocking {
        val chosen = CompletableDeferred<String>()
        val connected = CompletableDeferred<Unit>()
        val tv = withContext(ui) {
            TvPhoneSetup(scope, connect = { chosen.complete(it); connected.await(); ConnectResult.Success(it) })
        }
        val invite = showInvite(tv)
        val review = CompletableDeferred<String>()
        val phone = withContext(ui) { PhoneTvSetupCoordinator(scope, server = { SERVER }, continueSignIn = { review.complete(it) }) }

        withContext(ui) { phone.acceptLink(invite) }
        // Scanning alone sends nothing.
        assertEquals(Stage.Confirm, phone.state.value.stage)
        assertEquals("Direct server $SERVER_ID", phone.state.value.serverName)
        assertFalse(chosen.isCompleted)

        withContext(ui) { phone.confirm() }
        assertEquals(SERVER, withTimeout(15_000) { chosen.await() })
        withTimeout(10_000) { tv.state.first { it.phoneActive } }
        withTimeout(10_000) { phone.state.first { it.stage == Stage.Connecting } }

        // A code still on screen from the previous server never reaches the phone.
        withContext(ui) { tv.signInCode(OTHER_SERVER_ID, "WXYZ2345") }
        connected.complete(Unit)
        withTimeout(10_000) { tv.state.first { it.connected } }
        withContext(ui) { tv.signInCode(SERVER_ID, "ABCD2345") }
        assertEquals(TvAuthorizationLink.encode(SERVER_ID, "ABCD2345"), withTimeout(15_000) { review.await() })
        assertFalse(phone.state.value.visible)
        withTimeout(10_000) { tv.state.first { !it.phoneActive } }
        withContext(ui) { tv.hide() }
    }

    @Test fun aServerTheTvRefusesIsExplainedOnThePhone() = runBlocking {
        val tv = withContext(ui) { TvPhoneSetup(scope, connect = { ConnectResult.Error("Ferrex already uses this server.") }) }
        val invite = showInvite(tv)
        val phone = withContext(ui) { PhoneTvSetupCoordinator(scope, server = { SERVER }, continueSignIn = { error("no review") }) }
        withContext(ui) {
            phone.acceptLink(invite)
            phone.confirm()
        }
        val failed = withTimeout(15_000) { phone.state.first { it.stage == Stage.Failed } }
        assertEquals("Ferrex already uses this server.", failed.message)
        withTimeout(10_000) { tv.state.first { !it.phoneActive } }

        // A phone with no server never offers to send one.
        val unconnected = withContext(ui) { PhoneTvSetupCoordinator(scope, server = { "" }, continueSignIn = { error("no review") }) }
        withContext(ui) {
            unconnected.acceptLink(invite)
            unconnected.confirm()
        }
        assertTrue(unconnected.state.value.visible)
        assertEquals(PhoneTvSetupCoordinator.NO_SERVER, unconnected.state.value.message)
        withContext(ui) { tv.hide() }
    }

    private suspend fun showInvite(tv: TvPhoneSetup): String {
        withContext(ui) { tv.show() }
        return withTimeout(10_000) {
            tv.state.mapNotNull { it.invite ?: it.unavailable?.let { problem -> error(problem) } }.first()
        }
    }

    private companion object {
        const val SERVER_ID = "11111111-2222-4333-8444-555555555555"
        const val OTHER_SERVER_ID = "66666666-7777-4888-9999-000000000000"
        val SERVER = "ferrex://connect/v1/" + Base64.getUrlEncoder().withoutPadding().encodeToString(
            """{"version":1,"server_id":"$SERVER_ID","endpoint_key":"${"11".repeat(32)}","addresses":["127.0.0.1:9"]}""".toByteArray())
    }
}
