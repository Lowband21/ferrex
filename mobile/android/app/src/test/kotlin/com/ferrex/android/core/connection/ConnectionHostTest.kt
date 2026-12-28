package com.ferrex.android.core.connection

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.RequestFenced
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.auth.LoginResult
import com.ferrex.android.core.auth.STORAGE_MESSAGE
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.home.HomeBinding
import com.ferrex.android.core.home.HomeCredentials
import com.ferrex.android.core.home.OkHttpHomeTransport
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.SignedOutReason
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.SocketPolicy
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async

/**
 * The Android host of the shared connection lifecycle (D6) on its real path: the Rust lifecycle
 * through the binding, AuthManager over auth storage, the OkHttp stack with its 401 hook, and a
 * MockWebServer in place of the Ferrex server ([ConnectionTestHost]).
 */
class ConnectionHostTest {
    private val servers = mutableListOf<FakeServer>()
    private lateinit var host: ConnectionTestHost

    @After fun close() {
        if (::host.isInitialized) host.close()
        servers.forEach { it.server.shutdown() }
        ContentAccessAuthority.publish(null, null, null, 0)
        ContentAccessAuthority.onStale = null
    }

    private fun fake(leaseSeconds: Long = 3600) = FakeServer(leaseSeconds = leaseSeconds).also { servers += it }

    @Test fun cancelledLookupCannotReplaceTheAccountEvenAfterPickerReopens() {
        val original = fake()
        val other = fake()
        val answer = CompletableDeferred<String>()
        host = ConnectionTestHost(original, signedIn = true, resolveLink = { answer.await() }).startReady()
        val session = host.connection.session.value
        val pending = host.scope.async { host.connection.chooseServer("https://directory.invalid/ferrex-connect/join/0123456789") }
        host.settle { host.connection.lookingUp.value }
        host.connection.pickerCancelled()
        host.settle { !host.connection.pickerOpen.value }
        host.connection.activate(ConnectionActionKind.CHANGE_SERVER)
        host.settle { host.connection.pickerOpen.value }
        answer.complete(other.url)
        host.settle { pending.isCompleted }
        assertEquals(ConnectResult.Error("Connection request is no longer current."), host.run { pending.await() })
        assertEquals(original.url, host.storage.serverUrl)
        assertEquals("stored-access", host.storage.accessToken)
        assertEquals(session?.authority, host.connection.session.value?.authority)
        assertEquals(session?.identity, host.connection.session.value?.identity)
        assertEquals(0, other.count())
    }

    @Test fun aNewChoiceWinsOverAnOlderCodeLookup() {
        val original = fake()
        val chosen = fake()
        val obsolete = fake()
        val answer = CompletableDeferred<String>()
        host = ConnectionTestHost(original, signedIn = true, resolveLink = { answer.await() }).startReady()
        val pending = host.scope.async { host.connection.chooseServer("https://directory.invalid/ferrex-connect/join/0123456789") }
        host.settle { host.connection.lookingUp.value }
        assertTrue(host.run { host.connection.chooseServer(chosen.url) } is ConnectResult.Success)
        host.settle { host.state is ConnectionState.SignedOut }
        answer.complete(obsolete.url)
        host.settle { pending.isCompleted }
        assertTrue(host.run { pending.await() } is ConnectResult.Error)
        assertEquals(chosen.url, host.storage.serverUrl)
        assertEquals(0, obsolete.count())
    }

    @Test fun scannedLinkOnlyPrefillsAndPrivatePlaybackAddressesAreRefused() {
        val original = fake()
        host = ConnectionTestHost(original, signedIn = true)
        val link = "ferrex://connect/v1/pending-validation"
        host.connection.offerConnectionLink(link)
        host.startReady()
        host.settle { host.connection.pickerOpen.value }
        assertEquals(link, host.connection.offeredConnection.value?.text)
        assertEquals(original.url, host.storage.serverUrl)
        assertEquals("stored-access", host.storage.accessToken)
        assertTrue(host.run { host.connection.chooseServer("http://127.0.0.1:1234/__ferrex_connect/private") } is ConnectResult.Error)
        host.connection.pickerCancelled()
        host.settle { !host.connection.pickerOpen.value }
        assertNull(host.connection.offeredConnection.value)
        assertEquals(original.url, host.storage.serverUrl)
    }

    @Test fun aServerWithStoryOffStillVerifiesTheLibraryAndNeedsNoExtraProbe() {
        val fake = fake().apply { storyDisabled = true }
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        val access = checkNotNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(false, access.storySupported)
        assertEquals(false, access.storyTools)
        assertEquals(access.cacheKey, access.copy(storySupported = true).cacheKey)
        assertEquals(listOf("/api/v1/setup/status", "/api/v1/users/me", "/api/v1/users/me/content-access"), fake.paths())
    }

    @Test fun toolsRequireTheExplicitAccessHeaderWithoutAnExtraProbeOrCacheChange() {
        val fake = fake().apply { storyTools = true }
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        val access = checkNotNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(true, access.storyTools)
        assertEquals(access.cacheKey, access.copy(storyTools = false).cacheKey)
        assertEquals(listOf("/api/v1/setup/status", "/api/v1/users/me", "/api/v1/users/me/content-access"), fake.paths())
    }

    @Test fun startupReadsProbesValidatesAndVerifiesBeforeReadyAndBindsSave() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true)
        host.startReady()
        assertEquals(listOf("/api/v1/setup/status", "/api/v1/users/me", "/api/v1/users/me/content-access"), fake.paths())
        assertEquals(true, ContentAccessAuthority.state.value.snapshot?.storySupported)
        assertEquals(false, ContentAccessAuthority.state.value.snapshot?.storyTools)
        val verify = fake.arrivals.last().headers
        assertEquals("2", verify["X-Ferrex-Content-Lease"])
        assertTrue(verify["X-Ferrex-Verification-Nonce"]!!.matches(Regex("[0-9a-f]{32}")))
        assertEquals("Bearer stored-access", verify["Authorization"])
        // The lifecycle's authority is the session, and the access it accepted is published natively.
        val session = requireNotNull(host.connection.session.value)
        assertEquals(ACCOUNT, session.authority.account)
        assertEquals(fake.url, session.serverUrl)
        assertEquals("viewer", session.user.username)
        assertEquals(ACCOUNT, ContentAccessAuthority.state.value.snapshot?.accountId)
        assertEquals(session.authority.epoch.toLong(), ContentAccessAuthority.state.value.epoch)
        // AuthorityChanged bound collection save: a Save opens under the lifecycle's session.
        host.save.open(host.target)
        host.settle { host.save.state.value.layer != null }
    }

    @Test fun aForegroundOnAFreshGrantVerifiesAndReadsNothing() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        val session = host.connection.session.value
        val requests = fake.count()
        host.connection.resumed()
        host.settle { host.idle() }
        // Foregrounded: only unresolved saves are checked, so nothing is verified or re-read.
        assertEquals(requests, fake.count())
        assertEquals(0, host.networkHints)
        host.connection.networkAvailable()
        host.settle { host.networkHints == 1 && host.idle() }
        assertEquals(requests, fake.count())
        host.sleptUs += RESUME_GAP_US
        host.connection.resumed()
        host.settle { host.networkHints == 2 && fake.count() > requests && host.idle() }
        assertEquals(requests + 1, fake.count())
        assertEquals(session?.authority, host.connection.session.value?.authority)
        assertEquals(session?.identity, host.connection.session.value?.identity)
    }

    @Test fun signedOutProbeStartsTheLoginFlowAndKeepsWhatItRead() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = false)
        host.connection.start()
        host.settle { host.state is ConnectionState.SignedOut }
        assertEquals(SignedOutReason.NO_SESSION, (host.state as ConnectionState.SignedOut).reason)
        // One reachability check, the lifecycle's; its setup status is the login flow's.
        assertEquals(listOf("/api/v1/setup/status"), fake.paths())
        assertNotNull(host.connection.setup.value)
        assertNull(host.connection.session.value)
    }

    @Test fun a401OnTheCurrentTokenRefreshesOnceAndTheLifecycleJoinsThatRefresh() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        val epoch = host.connection.session.value!!.authority.epoch
        // The server retires the token: a read outside the lifecycle gets a 401 (C2).
        fake.token = "next-access"
        val read = host.run { host.api.currentUser(host.interceptor.bindAuthRequest(fake.url)) }
        assertTrue(read is ApiResult.Success)
        host.settle { host.ready && fake.refreshes.get() == 1 && host.idle() }
        assertEquals("one 401, one refresh", 1, fake.refreshes.get())
        assertEquals("next-access", host.interceptor.accessToken)
        assertEquals("next-access", host.storage.accessToken)
        // A refresh is the same session.
        assertEquals(epoch, host.connection.session.value!!.authority.epoch)
    }

    @Test fun theSameAddressKeepsTheServicesAndShowsWhyAndAnotherServerIsProbedBeforeSignIn() {
        val fake = fake()
        val other = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        val epoch = host.connection.session.value!!.authority.epoch
        // The current address again: nothing is replaced, and the editor stays open to say so.
        assertEquals(ConnectResult.Error("Ferrex already uses this server."), host.run { host.connection.chooseServer(fake.url + "/") })
        host.settle { host.idle() }
        assertTrue("the editor shows the error", host.connection.pickerOpen.value)
        // Leaving it reports Cancelled: the same session.
        host.connection.pickerCancelled()
        host.settle { !host.connection.pickerOpen.value && host.idle() }
        assertEquals(epoch, host.connection.session.value?.authority?.epoch)
        assertTrue(host.ready)

        assertEquals(ConnectResult.Success(other.url), host.run { host.connection.chooseServer(other.url) })
        host.settle { host.state is ConnectionState.SignedOut }
        assertEquals(SignedOutReason.CHANGED_SERVER, (host.state as ConnectionState.SignedOut).reason)
        assertNull(host.connection.session.value)
        assertNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(other.url, host.storage.serverUrl)
        assertNull(host.storage.accessToken)
        // No check of the host's own before storing: the lifecycle probed the new server.
        assertEquals(listOf("/api/v1/setup/status"), other.paths())
    }

    @Test fun signOutEndsTheSessionAndClearsItsStoredTokens() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        host.save.open(host.target)
        host.settle { host.save.state.value.layer != null }
        host.connection.activate(ConnectionActionKind.SIGN_OUT)
        host.settle { host.storage.accessToken == null && host.idle() }
        // AuthorityChanged(none) bound collection save to no session: nothing opens.
        host.save.dismiss()
        host.save.open(host.target)
        host.settle { host.idle() }
        assertNull(host.save.state.value.layer)
        assertEquals(SignedOutReason.SIGNED_OUT, (host.state as ConnectionState.SignedOut).reason)
        assertNull(host.connection.session.value)
        assertNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(fake.url, host.storage.serverUrl)
        assertNull(host.interceptor.accessToken)
    }

    @Test fun theOneTimerDeliversTheGrantsLapseWithoutASleepOfItsOwn() {
        val fake = fake(leaseSeconds = 20)
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        assertNotNull(ContentAccessAuthority.state.value.snapshot)
        // The server stops answering verifications; only the timer can end the grant.
        fake.verifyStatus = 503
        host.advance(25_000)
        host.settle { ContentAccessAuthority.state.value.snapshot == null }
        val state = host.state
        assertTrue("$state", state is ConnectionState.Unavailable && !state.cached)
        assertNotNull("the session stays bound", host.connection.session.value)
    }

    /** Item 7: a storage failure ends the session; the login flow the probe starts says why. */
    @Test fun aStorageFailureEndsTheSessionAndTheNextLoginFlowSaysWhy() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        assertNull(host.connection.notice.value)
        // The next durable write fails: the name refresh after a validation.
        host.storage.failCommits = true
        host.sleptUs += 3_000_000
        fake.token = "next-access"
        host.connection.resumed()
        host.settle("SignedOut") { host.state is ConnectionState.SignedOut }
        assertEquals(SignedOutReason.NO_SESSION, (host.state as ConnectionState.SignedOut).reason)
        assertEquals(STORAGE_MESSAGE, host.connection.notice.value)
        assertNull(host.connection.session.value)
        assertNull(host.interceptor.accessToken)
        // It belongs to that flow: the next one starts clean.
        val other = fake()
        host.storage.failCommits = false
        assertEquals(ConnectResult.Success(other.url), host.run { host.connection.chooseServer(other.url) })
        host.settle("SignedOut on the other server") { (host.state as? ConnectionState.SignedOut)?.reason == SignedOutReason.CHANGED_SERVER }
        assertNull(host.connection.notice.value)
    }

    @Test fun signingInAgainAfterAStorageFailureFinishesTheSignOutFirst() {
        val fake = fake().apply { logins["viewer"] = ACCOUNT to "viewer-access" }
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        host.storage.failCommits = true
        host.sleptUs += 3_000_000
        fake.token = "next-access"
        host.connection.resumed()
        host.settle("SignedOut") { host.state is ConnectionState.SignedOut }
        // The login flow offers no Retry: signing in again is it, refused while storage still fails.
        // That failure reports nothing more: the session ended once, and no probe starts another
        // login flow (on TV, whose sign-in retries the clear as it opens, that was a loop).
        host.settle("probed") { host.idle() && host.state is ConnectionState.SignedOut }
        val probes = fake.arrived("/api/v1/setup/status").size
        assertEquals(LoginResult.Error(STORAGE_MESSAGE), host.run { host.auth.loginWithPassword("viewer", "pw") })
        host.pump(300)
        assertTrue(host.state is ConnectionState.SignedOut)
        assertEquals("no second end and probe", probes, fake.arrived("/api/v1/setup/status").size)
        assertEquals(STORAGE_MESSAGE, host.connection.notice.value)
        assertEquals("the old sign-in is still stored", "stored-access", host.storage.accessToken)
        host.storage.failCommits = false
        assertTrue(host.run { host.auth.loginWithPassword("viewer", "pw") } is LoginResult.Success)
        host.settle("Ready") { host.ready }
        assertEquals("viewer-access", host.storage.accessToken)
        assertNull(host.connection.notice.value)
    }

    /** refreshSetup re-reads the setup for the login flow only while signed out, and is no probe. */
    @Test fun refreshSetupRereadsTheServersSetupOnlyForTheLoginFlow() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = false)
        var setup = """{"needs_setup":true,"has_admin":false}"""
        fake.route = { if (it.path == "/api/v1/setup/status") MockResponse().setBody("""{"status":"success","data":$setup}""") else null }
        host.connection.start()
        host.settle { host.state is ConnectionState.SignedOut }
        assertEquals(true, host.connection.setup.value?.needsSetup)
        val view = host.connection.view.value
        setup = """{"needs_setup":false,"has_admin":true}"""
        host.connection.refreshSetup()
        host.settle { host.connection.setup.value?.needsSetup == false }
        assertEquals("the lifecycle did not probe again", view, host.connection.view.value)
        assertEquals(2, fake.arrived("/api/v1/setup/status").size)
    }

    /** A request outside the lifecycle that gets no answer: a probe, a verification, the same session restored. */
    @Test fun anObsoleteProbeCannotOverwriteTheNewLoginFlowsSetup() {
        val server = fake()
        host = ConnectionTestHost(server, signedIn = true).startReady()
        val old = host.connection.session.value!!.authority.epoch
        val entered = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        server.route = { request ->
            if (request.path == "/api/v1/setup/status" && entered.count > 0) {
                entered.countDown()
                release.await(10, java.util.concurrent.TimeUnit.SECONDS)
                MockResponse().setBody("""{"status":"success","data":{"has_admin":false,"needs_setup":true}}""")
            } else null
        }
        try {
            host.connection.unreachable(old)
            host.settle("old probe waiting") { entered.count == 0L }
            host.connection.credentialsCleared()
            host.settle("new setup answered") { host.state is ConnectionState.SignedOut }
        } finally {
            release.countDown()
        }
        host.settle("late response delivered") { host.http.dispatcher.runningCallsCount() == 0 && host.idle() }
        assertTrue(host.connection.setup.value!!.canUsePasswordLogin)
        assertNull(host.connection.session.value)
    }

    @Test fun anUnansweredRequestOutsideTheLifecycleProbesAndRestoresTheSameSession() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        val session = host.connection.session.value!!
        val from = fake.count()
        fake.route = { if (it.path == "/api/v1/watch/continue") MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) else null }
        assertEquals(-1, host.outside("/api/v1/watch/continue"))
        host.settle("restored") { host.connection.session.value?.restorations == session.restorations + 1 }
        val after = fake.paths().drop(from)
        assertTrue("$after", after.indexOf("/api/v1/setup/status") > after.indexOf("/api/v1/watch/continue") &&
            after.indexOf("/api/v1/users/me/content-access") > after.indexOf("/api/v1/setup/status"))
        assertEquals(session.authority, host.connection.session.value!!.authority)
    }

    /** Item 5: an image, a fenced request and a stream handshake are no reachability evidence. */
    @Test fun imageFencedAndStreamFailuresAreNoReachabilityEvidence() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        fake.route = { if (it.path!!.startsWith("/api/v1/images/") || it.path == "/api/v1/remote")
            MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) else null }
        val from = fake.count()
        val images = FerrexImagePipeline.imageHttpClient(host.http)
        assertTrue(runCatching { images.newCall(Request.Builder().url(fake.url.trimEnd('/') + "/api/v1/images/blob/token").build()).execute() }.isFailure)
        val fenced = host.http.newBuilder().addNetworkInterceptor { throw RequestFenced("authority changed") }.build()
        assertTrue(runCatching { fenced.newCall(Request.Builder().url(fake.url.trimEnd('/') + "/api/v1/collections").build()).execute() }.isFailure)
        val link = com.ferrex.android.core.remote.RemoteLink(host.http, nowUs = { 0L })
        val account = java.util.UUID.randomUUID().toString()
        link.connect(fake.url, "stored-access", com.ferrex.remote.core.RemoteContext(fake.url, account, 1u, 1u),
            com.ferrex.remote.core.DeviceKey(account, java.util.UUID.randomUUID().toString()))
        host.pump(300)
        val after = fake.paths().drop(from)
        assertTrue("$after", after.containsAll(listOf("/api/v1/images/blob/token", "/api/v1/remote")))
        assertTrue("no probe followed: $after", "/api/v1/setup/status" !in after)
        assertEquals(0L, host.connection.session.value!!.restorations)
        link.close()
    }

    /**
     * Item 3: a refusal on a client without the 401 hook (Home's) reports the credential it sent. A
     * 401 on the current credential refreshes once; on a credential already replaced it causes
     * nothing; a 403 is AccessStale: access is verified again and the same session restored.
     */
    @Test fun aHomeRefusalReportsTheCredentialAndEpochItWasSentUnder() {
        val fake = fake()
        host = ConnectionTestHost(fake, signedIn = true).startReady()
        var status = 401
        fake.route = { if (it.path == "/api/v1/native-capabilities") MockResponse().setResponseCode(status) else null }
        fun binding() = RouteRestoreBinding.current(host.connection.session.value, ContentAccessAuthority.state.value)!!.let {
            HomeBinding(it, 1, 1)
        }
        // The app's Home capture (AndroidAuthDependencies).
        val home = OkHttpHomeTransport(capture = { b ->
            synchronized(host.interceptor) {
                val credential = host.interceptor.bindAuthRequest(b.scope.origin)
                credential.bearer?.let { bearer -> HomeCredentials(bearer, { host.interceptor.answered(credential, it) }) {
                    host.interceptor.isCurrent(credential)
                } }
            }
        })
        // A credential captured now, before the refresh its 401 causes: a late answer reports it.
        val old = host.interceptor.bindAuthRequest(fake.url)
        fake.token = "next-access"
        val refused = host.run { home.capabilities(binding()) }
        assertTrue(refused is ApiResult.HttpError && refused.code == 401)
        host.settle("refreshed") { fake.refreshes.get() == 1 && host.idle() }
        assertTrue(host.ready)
        // The old credential answered 401 after the refresh replaced it: no second refresh, no validation.
        val validations = fake.arrived("/api/v1/users/me").size
        val late = OkHttpHomeTransport(capture = { HomeCredentials(old.bearer!!, { host.interceptor.answered(old, it) }) { true } })
        host.run { late.capabilities(binding()) }
        host.settle { host.idle() }
        assertEquals(1, fake.refreshes.get())
        assertEquals(validations, fake.arrived("/api/v1/users/me").size)
        // 403: access refused, so it is verified again (AccessStale), never a refresh.
        status = 403
        val session = host.connection.session.value!!
        val verifications = fake.arrived("/api/v1/users/me/content-access").size
        host.run { home.capabilities(binding()) }
        host.settle("restored") { host.connection.session.value?.restorations == session.restorations + 1 }
        assertEquals(verifications + 1, fake.arrived("/api/v1/users/me/content-access").size)
        assertEquals(1, fake.refreshes.get())
        assertEquals(session.authority, host.connection.session.value!!.authority)
    }
}
