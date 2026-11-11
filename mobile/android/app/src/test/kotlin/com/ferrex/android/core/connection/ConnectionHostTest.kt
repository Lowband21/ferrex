package com.ferrex.android.core.connection

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.auth.AuthDurabilityCoordinator
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.AuthSessionRecord
import com.ferrex.android.core.auth.AuthStorage
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAddRequest
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCaller
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionRemoveRequest
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.CollectionSaveTarget
import com.ferrex.android.core.collections.CollectionTransport
import com.ferrex.android.core.collections.InMemoryCollectionSaveStore
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.SignedOutReason
import java.time.Instant
import java.util.Collections
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The Android host of the shared connection lifecycle (D6) on its real path: the Rust lifecycle
 * through the binding, AuthManager over auth storage, the OkHttp stack with its 401 hook, and a
 * MockWebServer in place of the Ferrex server. Steps run on a test dispatcher whose virtual time is
 * the host's clock, so the one timer is observable; requests run on real IO threads.
 */
class ConnectionHostTest {
    private val user = "10000000-0000-4000-8000-0000000000a1"
    private val servers = mutableListOf<Fake>()
    private lateinit var host: Host

    @After fun close() {
        if (::host.isInitialized) host.close()
        servers.forEach { it.server.shutdown() }
        ContentAccessAuthority.publish(null, null, null, 0)
    }

    @Test fun startupReadsProbesValidatesAndVerifiesBeforeReadyAndBindsSave() {
        val fake = fake()
        host = Host(fake, signedIn = true)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.Ready }
        assertEquals(listOf("/api/v1/setup/status", "/api/v1/users/me", "/api/v1/users/me/content-access"), fake.paths())
        val verify = fake.requests.last()
        assertEquals("2", verify.getHeader("X-Ferrex-Content-Lease"))
        assertTrue(verify.getHeader("X-Ferrex-Verification-Nonce")!!.matches(Regex("[0-9a-f]{32}")))
        assertEquals("Bearer stored-access", verify.getHeader("Authorization"))
        // The lifecycle's authority is the session, and the access it accepted is published natively.
        val session = requireNotNull(host.connection.session.value)
        assertEquals(user, session.authority.account)
        assertEquals(fake.url, session.serverUrl)
        assertEquals("viewer", session.user.username)
        assertEquals(user, ContentAccessAuthority.state.value.snapshot?.accountId)
        assertEquals(session.authority.epoch.toLong(), ContentAccessAuthority.state.value.epoch)
        // AuthorityChanged bound collection save: a Save opens under the lifecycle's session.
        host.save.open(host.target)
        host.settle { host.save.state.value.layer != null }
    }

    @Test fun aForegroundOnAFreshGrantVerifiesAndReadsNothing() {
        val fake = fake()
        host = Host(fake, signedIn = true)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.Ready }
        val session = host.connection.session.value
        val requests = fake.requests.size
        host.connection.resumed()
        host.settle { host.idle() }
        // Foregrounded: only unresolved saves are checked, so nothing is verified or re-read.
        assertEquals(requests, fake.requests.size)
        assertEquals(session, host.connection.session.value)
    }

    @Test fun signedOutProbeStartsTheLoginFlowAndKeepsWhatItRead() {
        val fake = fake()
        host = Host(fake, signedIn = false)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.SignedOut }
        assertEquals(SignedOutReason.NO_SESSION, (host.connection.view.value!!.state as ConnectionState.SignedOut).reason)
        // One reachability check, the lifecycle's; its setup status is the login flow's.
        assertEquals(listOf("/api/v1/setup/status"), fake.paths())
        assertNotNull(host.connection.setup.value)
        assertNull(host.connection.session.value)
    }

    @Test fun a401OnTheCurrentTokenRefreshesOnceAndTheLifecycleJoinsThatRefresh() {
        val fake = fake()
        host = Host(fake, signedIn = true)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.Ready }
        val epoch = host.connection.session.value!!.authority.epoch
        // The server retires the token: a read outside the lifecycle gets a 401 (C2).
        fake.token = "next-access"
        val read = runBlocking { host.api.currentUser(host.interceptor.bindAuthRequest(fake.url)) }
        assertTrue(read is ApiResult.Success)
        host.settle { host.connection.view.value?.state is ConnectionState.Ready && fake.refreshes.get() == 1 &&
            host.idle() }
        assertEquals("one 401, one refresh", 1, fake.refreshes.get())
        assertEquals("next-access", host.interceptor.accessToken)
        assertEquals("next-access", host.storage.accessToken)
        // A refresh is the same session.
        assertEquals(epoch, host.connection.session.value!!.authority.epoch)
    }

    @Test fun theSameAddressKeepsTheServicesAndAnotherServerIsProbedBeforeSignIn() {
        val fake = fake()
        val other = fake()
        host = Host(fake, signedIn = true)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.Ready }
        val epoch = host.connection.session.value!!.authority.epoch
        assertTrue(host.run { host.connection.chooseServer(fake.url + "/") } is ConnectResult.Error)
        host.settle { !host.connection.pickerOpen.value }
        assertEquals("the picker reported Cancelled", epoch, host.connection.session.value?.authority?.epoch)

        assertEquals(ConnectResult.Success(other.url), host.run { host.connection.chooseServer(other.url) })
        host.settle { host.connection.view.value?.state is ConnectionState.SignedOut }
        assertEquals(SignedOutReason.CHANGED_SERVER, (host.connection.view.value!!.state as ConnectionState.SignedOut).reason)
        assertNull(host.connection.session.value)
        assertNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(other.url, host.storage.serverUrl)
        assertNull(host.storage.accessToken)
        // No check of the host's own before storing: the lifecycle probed the new server.
        assertEquals(listOf("/api/v1/setup/status"), other.paths())
    }

    @Test fun signOutEndsTheSessionAndClearsItsStoredTokens() {
        val fake = fake()
        host = Host(fake, signedIn = true)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.Ready }
        host.save.open(host.target)
        host.settle { host.save.state.value.layer != null }
        host.connection.activate(ConnectionActionKind.SIGN_OUT)
        host.settle { host.storage.accessToken == null && host.idle() }
        // AuthorityChanged(none) bound collection save to no session: nothing opens.
        host.save.dismiss()
        host.save.open(host.target)
        host.settle { host.idle() }
        assertNull(host.save.state.value.layer)
        assertEquals(SignedOutReason.SIGNED_OUT, (host.connection.view.value!!.state as ConnectionState.SignedOut).reason)
        assertNull(host.connection.session.value)
        assertNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(fake.url, host.storage.serverUrl)
        assertNull(host.interceptor.accessToken)
    }

    @Test fun theOneTimerDeliversTheGrantsLapseWithoutASleepOfItsOwn() {
        val fake = fake(leaseSeconds = 20)
        host = Host(fake, signedIn = true)
        host.connection.start()
        host.settle { host.connection.view.value?.state is ConnectionState.Ready }
        assertNotNull(ContentAccessAuthority.state.value.snapshot)
        // The server stops answering verifications; only the timer can end the grant.
        fake.verifyStatus = 503
        host.advance(25_000)
        host.settle { ContentAccessAuthority.state.value.snapshot == null }
        val state = host.connection.view.value!!.state
        assertTrue("$state", state is ConnectionState.Unavailable && !state.cached)
        assertNotNull("the session stays bound", host.connection.session.value)
    }

    private fun fake(leaseSeconds: Long = 3600) = Fake(user, leaseSeconds).also { servers += it }

    /** A Ferrex server: setup status, the current user, the lease and the refresh. */
    private class Fake(private val user: String, private val leaseSeconds: Long) {
        val server = MockWebServer()
        val requests: MutableList<RecordedRequest> = Collections.synchronizedList(mutableListOf())
        val refreshes = AtomicInteger()
        @Volatile var token = "stored-access"
        @Volatile var verifyStatus = 200
        init {
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    requests += request
                    val bearer = request.getHeader("Authorization")?.removePrefix("Bearer ")
                    return when (request.path) {
                        "/api/v1/setup/status" -> ok("""{"needs_setup":false,"has_admin":true}""")
                        "/api/v1/users/me" -> if (bearer != token) MockResponse().setResponseCode(401)
                            else ok("""{"id":"$user","username":"viewer"}""")
                        "/api/v1/users/me/content-access" -> when {
                            verifyStatus != 200 -> MockResponse().setResponseCode(verifyStatus)
                            bearer != token -> MockResponse().setResponseCode(401)
                            else -> lease(request.getHeader("X-Ferrex-Verification-Nonce").orEmpty())
                        }
                        "/api/v1/auth/refresh" -> {
                            refreshes.incrementAndGet()
                            ok("""{"access_token":"$token","refresh_token":"$token-refresh","expires_in":3600,"user_id":"$user"}""")
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
            server.start()
        }
        val url: String = ServerConfig.normalize(server.url("/").toString())
        fun paths() = synchronized(requests) { requests.map { it.path } }
        private fun ok(data: String) = MockResponse().setHeader("Cache-Control", "no-store")
            .setBody("""{"status":"success","data":$data}""")
        private fun lease(nonce: String): MockResponse {
            val now = Instant.now()
            return MockResponse().setHeader("Cache-Control", "no-store").setBody("""
                {"status":"success","data":{"account_id":"$user","server_id":"10000000-0000-4000-8000-0000000000f1",
                "policy_revision":1,"corpus_revision":1,"permitted_library_ids":["10000000-0000-4000-8000-0000000000b1"],
                "verified_at":"$now","expires_at":"${now.plusSeconds(leaseSeconds)}"},
                "lease":{"version":2,"request_nonce":"$nonce","server_now":"$now"}}
            """.trimIndent())
        }
    }

    private class Storage(server: String, signedIn: Boolean, user: String) : AuthStorage {
        override var serverUrl: String? = server
        override var accessToken: String? = "stored-access".takeIf { signedIn }
        override var refreshToken: String? = "stored-refresh".takeIf { signedIn }
        override var username: String? = "viewer".takeIf { signedIn }
        override var userId: String? = user.takeIf { signedIn }
        override var userDisplayName: String? = null
        override var userAvatarUrl: String? = null
        override var sessionId: String? = null
        override var deviceSessionId: String? = null
        override var localDeviceId: String? = null
        override var requiresPinSetup = false
        override var loginGeneration: String? = "login".takeIf { signedIn }
        override fun commitSession(record: AuthSessionRecord): Boolean {
            serverUrl = record.serverUrl; accessToken = record.accessToken; refreshToken = record.refreshToken
            username = record.username; userId = record.userId; userDisplayName = record.userDisplayName
            userAvatarUrl = record.userAvatarUrl; sessionId = record.sessionId; deviceSessionId = record.deviceSessionId
            localDeviceId = record.localDeviceId; requiresPinSetup = record.requiresPinSetup; loginGeneration = record.loginGeneration
            return true
        }
    }

    /** The app's wiring of the host, as AndroidAuthDependencies builds it, over the fake server. */
    private inner class Host(fake: Fake, signedIn: Boolean) : AutoCloseable {
        private val scheduler = TestCoroutineScheduler()
        private val main = StandardTestDispatcher(scheduler)
        private val scope = CoroutineScope(SupervisorJob() + main)
        private val commands = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        private val start = Instant.now()
        val storage = Storage(fake.url, signedIn, user)
        private val durability = AuthDurabilityCoordinator(storage)
        private val config = ServerConfig()
        val interceptor = AuthInterceptor()
        private val authenticator = TokenRefreshAuthenticator(config, interceptor)
        private val http = OkHttpClient.Builder().addInterceptor(interceptor).authenticator(authenticator).build()
        val api = FerrexApiClient(http, config)
        private lateinit var lifecycle: ConnectionHost
        /** Collection save over a transport that never answers usefully: only its binding is observed. */
        val save = CollectionSaveController(object : CollectionTransport {
            override suspend fun destinations(authority: CollectionAuthority) = ApiResult.NetworkError("offline")
            override suspend fun snapshot(authority: CollectionAuthority, collectionId: String) = ApiResult.NetworkError("offline")
            override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest) =
                ApiResult.NetworkError("offline")
            override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest) =
                ApiResult.NetworkError("offline")
        }, scope, clock = { Now(1_000_000uL, start.toEpochMilli()) })
        val target = CollectionSaveTarget(CollectionMediaId("movie", "10000000-0000-4000-8000-0000000000c1"), "Work",
            CollectionCaller(null, "test"))
        private val auth = AuthManager(api, storage, config, interceptor, authenticator, "Test", "test",
            durability = durability, commandScope = commands, connected = { lifecycle.session.value },
            signedIn = { server, identity -> lifecycle.signedIn(server, identity) })
        val connection = ConnectionHost(auth, api, authenticator, interceptor, http.newBuilder().cache(null).build(),
            InMemoryCollectionSaveStore(), scope, collections = { save },
            // The virtual clock is the host's: its timer and the lifecycle's time agree.
            clock = { Now((1_000_000_000L + scheduler.currentTime * 1_000L).toULong(), start.toEpochMilli() + scheduler.currentTime) },
            suspendedUs = { 0L }, seed = 7L).also { lifecycle = it }

        /** Run the host's thread until [done], while its requests answer on real threads. */
        fun settle(done: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (true) {
                scheduler.runCurrent()
                if (done()) return
                check(System.nanoTime() < deadline) { "Not settled: ${connection.view.value?.state}" }
                Thread.sleep(5)
            }
        }

        /** Await [block] while running the host's thread, which it posts to. */
        fun <T> run(block: suspend () -> T): T {
            val result = commands.async { block() }
            settle { result.isCompleted }
            return runBlocking { result.await() }
        }

        /** Nothing is queued on the host's thread right now. */
        fun idle(): Boolean { Thread.sleep(50); scheduler.runCurrent(); return true }

        /** Let [ms] of host time pass in small steps, so the requests it starts can answer. */
        fun advance(ms: Long) {
            var left = ms
            while (left > 0) {
                val step = minOf(left, 250L)
                scheduler.advanceTimeBy(step); scheduler.runCurrent()
                Thread.sleep(10); scheduler.runCurrent()
                left -= step
            }
        }

        override fun close() { scope.cancel(); commands.cancel(); durability.close() }
    }
}
