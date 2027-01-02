package com.ferrex.android.core.connection

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.home.HomeBinding
import com.ferrex.android.core.home.HomeCredentials
import com.ferrex.android.core.home.OkHttpHomeTransport
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.FerrexRoutes
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.routeOf
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.ConnectionActionKind as K
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.LayerState
import com.ferrex.presentation.core.OutageCause
import com.ferrex.presentation.core.SignedOutReason
import java.nio.file.Files
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.SocketPolicy
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The C1–C8 failure suite (user plan 2.5) on the Android adapter: the real HTTP stack (the
 * interceptor, its 401 hook and the single-flight refresh), the connection host and the Rust
 * lifecycle, against a MockWebServer that injects faults. The lifecycle's decisions are its
 * fixtures'; these pin that the phone and TV run them on their real clients. The physical halves
 * (C5's real suspend, C7's D-pad reach) stay with the device runs. Mirrors desktop's
 * `connection/adapter_tests.rs`.
 */
class ConnectionFaultTest {
    private val servers = mutableListOf<FakeServer>()
    private val hosts = mutableListOf<ConnectionTestHost>()

    @After fun close() {
        hosts.forEach { it.close() }
        servers.forEach { it.server.shutdown() }
        ContentAccessAuthority.publish(null, null, null, 0)
        ContentAccessAuthority.onStale = null
    }

    private fun fake(leaseSeconds: Long = 3600, configure: FakeServer.() -> Unit = {}) =
        FakeServer(leaseSeconds = leaseSeconds).apply(configure).also { servers += it }
    private fun host(fake: FakeServer, signedIn: Boolean = true, libraries: Boolean = false) =
        ConnectionTestHost(fake, signedIn, if (libraries) Files.createTempDirectory("c4b-cache").toFile() else null).also { hosts += it }
    private fun ConnectionTestHost.enabled() = connection.view.value!!.actions
        .filter { it.availability == Availability.Enabled }.map { it.kind }
    private fun ConnectionTestHost.route() = routeOf(connection.view.value, connection.session.value, connection.pickerOpen.value)
    private val ConnectionTestHost.authority get() = connection.session.value?.authority

    /**
     * C1: a verification whose answer is cut off mid-body is an unanswered request: the cached
     * session stays browsable, the retry waits a jittered 0.5–1 s, and recovery reads; nothing is
     * written.
     */
    @Test fun c1ADroppedAnswerRetriesAfterAJitteredDelayAndWritesNothing() {
        val fake = fake()
        val host = host(fake).startReady()
        val authority = host.authority
        fake.cutAccess = true
        val from = fake.count()
        // A wake from a short sleep verifies at once.
        host.sleptUs += 3_000_000
        host.connection.resumed()
        host.settle("the outage") { host.retryAtUs != null }
        val seen = host.nowUs
        val retry = host.retryAtUs!!
        val state = host.state as ConnectionState.Unavailable
        assertEquals(OutageCause.UNREACHABLE, state.cause)
        assertNotNull(state.authority)
        assertTrue("the grant is still current: cached content stays", state.cached)
        val cached = requireNotNull(host.connection.session.value)
        val waiting = cached.connectionRecoveryUi()
        assertTrue(waiting.visible && !waiting.networkActionsEnabled && !waiting.showNotice)
        val probing = state.copy(checking = true, nextRetryAtUs = null)
        assertTrue(!cached.copy(view = testView(probing)).connectionRecoveryUi().showNotice)
        val stopped = state.copy(cause = OutageCause.UNEXPECTED, nextRetryAtUs = null)
        assertTrue(cached.copy(view = testView(stopped)).connectionRecoveryUi().showNotice)
        assertTrue("retry at +${retry - seen} µs", retry >= seen + 500_000 && retry <= seen + 1_000_000)
        fake.cutAccess = false
        val failed = fake.count()
        host.advance(400)
        assertTrue("no probe before the jittered delay", fake.arrived("/api/v1/setup/status", failed).isEmpty())
        host.advanceUntil("Ready again") { host.ready }
        val probe = fake.arrived("/api/v1/setup/status", failed).first()
        assertTrue("probed once the retry came due", 1_000_000_000L + probe.hostMs * 1_000L + host.sleptUs >= retry)
        // The same session, read back: nothing was written.
        assertTrue(!requireNotNull(host.connection.session.value).connectionRecoveryUi().showNotice)
        assertEquals(authority, host.authority)
        assertTrue(fake.arrivals.drop(from).joinToString { "${it.method} ${it.path}" }, fake.arrivals.drop(from).all { it.method == "GET" })
    }

    /**
     * C2: two requests outside the lifecycle get 401 at once. The 401 hook's single-flight
     * refreshes once, both replay with the new token, and the lifecycle's own refresh for the
     * reported 401 joins it. The same holds for clients without the hook (Home's): two refusals of
     * one credential report it, and one refresh follows.
     */
    @Test fun c2TwoConcurrent401sShareOneRefreshOnBothPaths() {
        val fake = fake()
        val host = host(fake).startReady()
        val epoch = host.authority!!.epoch
        // The server rotates the session: the stored token is refused.
        fake.token = "rotated"
        val from = fake.count()
        val a = CompletableFuture.supplyAsync { host.outside() }
        val b = CompletableFuture.supplyAsync { host.outside() }
        host.settle("both answered") { a.isDone && b.isDone }
        host.pump(300)
        assertEquals(200, a.get()); assertEquals(200, b.get())
        assertEquals("one refresh", 1, fake.refreshes.get())
        assertEquals("both replay with the new token", 2,
            fake.arrived("/api/v1/users/me", from).count { it.bearer == "rotated" })
        assertTrue(host.ready)
        assertEquals(epoch, host.authority!!.epoch)

        // The callback path, on a fresh session: Home's client has no 401 hook.
        val other = fake()
        val home = host(other).startReady()
        other.token = "rotated"
        other.route = { if (it.path == "/api/v1/native-capabilities") MockResponse().setResponseCode(401) else null }
        val binding = HomeBinding(RouteRestoreBinding.current(home.connection.session.value, ContentAccessAuthority.state.value)!!, 1, 1)
        // Both reads captured the same credential before either answered.
        val credential = home.interceptor.bindAuthRequest(other.url)
        val transport = OkHttpHomeTransport(capture = {
            HomeCredentials(credential.bearer!!, { home.interceptor.answered(credential, it) }) { home.interceptor.isCurrent(credential) }
        })
        val first = CompletableFuture.supplyAsync { kotlinx.coroutines.runBlocking { transport.capabilities(binding) } }
        val second = CompletableFuture.supplyAsync { kotlinx.coroutines.runBlocking { transport.capabilities(binding) } }
        home.settle("both refused") { first.isDone && second.isDone }
        home.settle("refreshed") { other.refreshes.get() >= 1 && home.idle() }
        home.pump(300)
        assertTrue(first.get() is ApiResult.HttpError && second.get() is ApiResult.HttpError)
        assertEquals("one refresh for one credential", 1, other.refreshes.get())
        assertEquals("rotated", home.interceptor.accessToken)
        assertTrue(home.ready)
    }

    /** C3: a refresh still in flight when the user signs out: its late result is dropped and its token not kept. */
    @Test fun c3ARefreshThatOutlivesASignOutIsDropped() {
        val release = CountDownLatch(1)
        val fake = fake()
        val host = host(fake).startReady()
        // The session's token is refused, and the refresh's answer is held.
        fake.token = "rotated"
        fake.holdRefresh = release
        host.sleptUs += 3_000_000
        host.connection.resumed()
        host.settle("refreshing") { fake.refreshStarted.count == 0L }
        host.connection.activate(K.SIGN_OUT)
        host.settle("signed out") { host.state is ConnectionState.SignedOut && host.storage.accessToken == null }
        val view = host.connection.view.value
        release.countDown()
        // The held refresh answers, and the sign-out stands: nothing the late result names is stepped.
        host.pump(500)
        assertEquals(SignedOutReason.SIGNED_OUT, (host.state as ConnectionState.SignedOut).reason)
        assertEquals(view, host.connection.view.value)
        assertNull(host.connection.session.value)
        assertNull("the late token is not kept", host.interceptor.accessToken)
        assertNull(host.storage.accessToken)
        assertNull(host.storage.refreshToken)
    }

    /**
     * C4: the server restarts. A request outside the lifecycle gets no answer, probes fail and back
     * off, then succeed: Ready with the same session, and collection save is told to check its
     * unresolved write (`Resumed`, a read), never bound again or written twice.
     */
    @Test fun c4ARestartedServerBacksOffThenRestoresTheSameSessionAndSaveChecksAgain() {
        val fake = fake()
        val host = host(fake).startReady()
        val authority = host.authority
        // An unresolved save: its add's answer is lost and the read-back fails (D24).
        host.save.open(host.target)
        host.settle("chooser") { host.save.state.value.layer != null && host.idle() }
        // The read before the add answers; the read-back after its lost answer does not.
        host.saveServer.failRead = host.saveServer.reads.get() + 2
        host.save.choose(host.save.state.value.layer!!.id, KEEP_COLLECTION)
        host.settle("unconfirmed") { host.save.state.value.layer?.state is LayerState.Unconfirmed }
        val reads = host.saveServer.reads.get()
        fake.down = true
        assertEquals(-1, host.outside())
        host.settle("the outage") { host.retryAtUs != null }
        val first = host.retryAtUs!!
        // The first retry fails too: the backoff grows.
        host.advanceUntil("the second outage") { host.retryAtUs?.let { it > first } == true }
        fake.down = false
        host.advanceUntil("Ready again") { host.ready }
        host.settle("save checked again") { host.saveServer.reads.get() > reads }
        assertEquals(authority, host.authority)
        assertEquals("never re-added", 1, host.saveServer.adds.size)
    }

    /**
     * C5: a wake from suspend, by the suspend-inclusive clock alone: the grant lapsed while uptime
     * stood still, so content is hidden and access is checked again at once, not after a retry
     * delay; the same session returns.
     */
    @Test fun c5AWakeFromSuspendRechecksAccessAtOnceOnTheSuspendInclusiveClock() {
        val fake = fake()
        val host = host(fake).startReady()
        val authority = host.authority
        val hold = CountDownLatch(1)
        fake.route = { if (it.path == "/api/v1/users/me/content-access") { hold.await(10, TimeUnit.SECONDS); null } else null }
        val from = fake.count()
        // Two hours asleep: the boot clock counted them; uptime and the scheduler did not move.
        host.sleptUs += 2L * 3_600 * 1_000_000
        host.connection.resumed()
        host.settle("rechecking") { fake.arrived("/api/v1/users/me/content-access", from).isNotEmpty() }
        val state = host.state as ConnectionState.Unavailable
        assertEquals(OutageCause.ACCESS_LAPSED, state.cause)
        assertTrue(!state.cached && state.checking)
        assertNull("content is hidden", ContentAccessAuthority.state.value.snapshot)
        assertEquals("the recheck did not wait for a retry", 0L, fake.arrived("/api/v1/users/me/content-access", from).first().hostMs)
        hold.countDown()
        host.settle("Ready again") { host.ready }
        assertEquals(authority, host.authority)
        assertNotNull(ContentAccessAuthority.state.value.snapshot)
    }

    /**
     * C6: with the v2 lease the client's wall clock never decides access: 2 s and 5 min either way
     * are Ready. Only a lease-less (legacy) answer is judged on the wall clock: a server 5 min ahead
     * shows ClockMismatch, with no content.
     */
    @Test fun c6TheLeaseIgnoresClockSkewAndALegacyServerAheadShowsClockMismatch() {
        for (skew in listOf(-2_000L, 2_000L, 300_000L, -300_000L)) {
            val fake = fake { skewMs = skew }
            host(fake).startReady()
            assertNotNull("server $skew ms off", ContentAccessAuthority.state.value.snapshot)
        }
        val fake = fake { legacy = true; skewMs = 300_000 }
        val host = host(fake)
        host.connection.start()
        host.settle("ClockMismatch") { host.state is ConnectionState.ClockMismatch }
        assertNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals(FerrexRoutes.RECOVERY, host.route())
    }

    /**
     * C7: an unreachable server, an expired login and refused access reach distinct phone and TV
     * surfaces, each with the lifecycle's own actions (no Quit: Android cannot quit).
     */
    @Test fun c7UnreachableExpiredAndRefusedReachDistinctViewsAndActions() {
        // The server does not answer: the recovery screen. The stored session can still be signed out.
        val down = host(fake { this.down = true })
        down.connection.start()
        down.settle("Unavailable") { down.retryAtUs != null }
        assertEquals(FerrexRoutes.RECOVERY, down.route())
        assertEquals(listOf(K.RETRY, K.SIGN_OUT, K.CHANGE_SERVER, K.CLEAR_CACHE, K.RESET_CONNECTION, K.DIAGNOSTICS), down.enabled())

        // The stored login is refused and cannot be refreshed: the sign-in flow, saying why.
        val expired = host(fake { token = "another"; refuseRefresh = true })
        expired.connection.start()
        expired.settle("LoginExpired") { expired.state is ConnectionState.LoginExpired }
        assertEquals(FerrexRoutes.LOGIN, expired.route())

        // Access is refused: the recovery screen with the access copy.
        val refused = host(fake { verifyStatus = 403 })
        refused.connection.start()
        refused.settle("AccessRejected") { refused.state is ConnectionState.AccessRejected }
        assertEquals(FerrexRoutes.RECOVERY, refused.route())
        assertEquals(listOf(K.RETRY, K.SIGN_OUT, K.CHANGE_SERVER, K.CLEAR_CACHE, K.RESET_CONNECTION, K.DIAGNOSTICS), refused.enabled())

        val keys = listOf(down, expired, refused).map { it.connection.view.value!!.status.key }
        assertEquals("three distinct views: $keys", 3, keys.toSet().size)
    }

    /**
     * C8: the network returns during the backoff (the default network callback): the server is
     * probed at once, before the retry comes due, and the backoff starts over.
     */
    @Test fun c8TheNetworkReturningDuringBackoffProbesAtOnceAndResetsIt() {
        val fake = fake()
        val host = host(fake).startReady()
        fake.down = true
        assertEquals(-1, host.outside())
        host.settle("the outage") { host.retryAtUs != null }
        val first = host.retryAtUs!!
        host.advanceUntil("the second outage") { host.retryAtUs?.let { it > first } == true }
        val second = host.retryAtUs!!
        // Still down: the immediate probe fails, and the next delay is drawn from the first step again.
        val from = fake.count()
        val at = host.nowUs
        host.connection.networkAvailable()
        host.settle("probed") { fake.arrived("/api/v1/setup/status", from).isNotEmpty() && host.retryAtUs.let { it != null && it != second } }
        assertTrue("probed before the retry came due", at < second && host.nowUs == at)
        assertTrue("the backoff started over", host.retryAtUs!! <= host.nowUs + 1_000_000)
        fake.down = false
        host.advanceUntil("Ready again") { host.ready }
    }

    /**
     * Item 2: an offline cold start with no stored session lands on Unavailable with no authority
     * and the phone's actions (never Sign out or Clear cache, which need a session), not the login
     * route.
     */
    @Test fun anOfflineColdStartWithNoSessionShowsUnavailableWithThePhoneActionsNotTheLoginFlow() {
        val host = host(fake { down = true }, signedIn = false)
        host.connection.start()
        host.settle("Unavailable") { host.retryAtUs != null }
        val state = host.state as ConnectionState.Unavailable
        assertNull(state.authority)
        assertEquals(listOf(K.RETRY, K.CHANGE_SERVER, K.RESET_CONNECTION, K.DIAGNOSTICS), host.enabled())
        assertEquals(FerrexRoutes.RECOVERY, host.route())
        assertNull(host.connection.session.value)
    }

    /**
     * A proxy, or the app's own bridge, answers 502 at once in place of a server that restarts. It counts
     * as no answer, on the app's client and on Home's, and the same session comes back. A 502 of the
     * server's own names the run that gave it and starts no check.
     */
    @Test fun aGatewayInPlaceOfARestartingServerIsNoAnswer() {
        val fake = fake()
        val host = host(fake).startReady()
        val authority = host.authority
        fun gateway(boot: String? = null) = MockResponse().setResponseCode(502)
            .apply { if (boot != null) setHeader("X-Ferrex-Boot", boot) }
        fun restorations() = host.connection.session.value!!.restorations
        fake.route = { if (it.path == "/api/v1/users/me") gateway(boot = "first-run") else null }
        val from = fake.count()
        assertEquals(502, host.outside())
        host.pump(500)
        assertEquals(0, fake.arrived("/api/v1/setup/status", from).size)
        assertEquals(0L, restorations())

        // The server is back before the check asks: only the read that met the gateway is missing.
        fake.route = { if (it.path == "/api/v1/users/me") gateway() else null }
        assertEquals("the caller still sees the answer", 502, host.outside())
        host.settle("restored") { restorations() == 1L }

        fake.route = { if (it.path == "/api/v1/native-capabilities") gateway() else null }
        val binding = HomeBinding(RouteRestoreBinding.current(host.connection.session.value, ContentAccessAuthority.state.value)!!, 1, 1)
        val credential = host.interceptor.bindAuthRequest(fake.url)
        val home = OkHttpHomeTransport(capture = {
            HomeCredentials(credential.bearer!!, { host.interceptor.answered(credential, it) },
                { host.interceptor.unanswered(credential) }) { host.interceptor.isCurrent(credential) }
        })
        val read = CompletableFuture.supplyAsync { kotlinx.coroutines.runBlocking { home.capabilities(binding) } }
        host.settle("Home answered") { read.isDone }
        assertTrue(read.get() is ApiResult.HttpError)
        host.advanceUntil("restored for Home") { restorations() == 2L }

        // The whole server is gone behind it.
        fake.route = { gateway() }
        assertEquals(502, host.outside())
        host.advanceUntil("the outage") { host.retryAtUs != null }
        assertTrue((host.state as ConnectionState.Unavailable).cached)
        fake.route = { null }
        host.advanceUntil("Ready again") { host.ready }
        assertEquals(3L, restorations())
        assertEquals(authority, host.authority)
    }

    /** What Home does on each `AuthorityRestored` (and when it first shows): read again what is on screen. */
    private fun ConnectionTestHost.readOnEveryRestore(read: () -> Unit) {
        scope.launch {
            connection.session.map { it?.restorations }.distinctUntilChanged().collect {
                if (it != null) launch(Dispatchers.IO) { runCatching(read) }
            }
        }
    }

    /**
     * Item 5: an image that fails on every attempt, read again on every restore as Home does, never
     * starts the probe→verify→restore cycle: an image failure is no reachability evidence.
     */
    @Test fun loopAnImageFailingOnEveryAttemptStartsNoProbeCycle() {
        val fake = fake()
        val host = host(fake).startReady()
        fake.route = { if (it.path!!.startsWith("/api/v1/images/")) MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) else null }
        val images = FerrexImagePipeline.imageHttpClient(host.http)
        val from = fake.count()
        host.readOnEveryRestore { images.newCall(Request.Builder().url(fake.url.trimEnd('/') + "/api/v1/images/blob/token").build()).execute().close() }
        host.pump(2_000)
        assertTrue("the image was read", fake.arrived("/api/v1/images/blob/token", from).isNotEmpty())
        assertEquals("probes in 2 s", 0, fake.arrived("/api/v1/setup/status", from).size)
        assertEquals(0L, host.connection.session.value!!.restorations)
    }

    /**
     * Item 5, the API read: one route resets the connection on every attempt while the probe
     * answers, and Home reads it again on every restore. Each check finds the session as it was, a
     * false alarm, so the next report's check waits a backoff (D6): before it, the cycle ran at
     * round-trip period (41 probes in 2 s). Now the checks go on, at least 0.5 s apart in host time.
     */
    @Test fun loopAnApiReadResetOnEveryAttemptKeepsTheProbeCycleBounded() {
        val fake = fake()
        val host = host(fake, libraries = true).startReady()
        fake.route = { if (it.path == "/api/v1/libraries") MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) else null }
        val scope = ServerCacheScope.from(fake.url, ACCOUNT)
        val from = fake.count()
        host.readOnEveryRestore { kotlinx.coroutines.runBlocking { host.libraries!!.refreshLibraries(scope, null, false, false) } }
        host.advance(6_000)
        val probes = fake.arrived("/api/v1/setup/status", from).map { it.hostMs }
        val restores = host.connection.session.value!!.restorations
        println("c4b-loop api-read: probes at $probes ms, restores=$restores, reads=${fake.arrived("/api/v1/libraries", from).size} in 6 s")
        assertSpaced("probes", probes, restores)
    }

    /** A report's check came at once, and each held-back one at least 0.5 s after the one before. */
    private fun assertSpaced(what: String, at: List<Long>, restores: Long) {
        assertTrue("the held-back checks restore again: $restores", restores >= 3)
        assertTrue("$what at $at", at.size >= 3 && at.zipWithNext().all { (a, b) -> b - a >= 500 })
    }

    /**
     * The same cycle through AccessStale: a Home read refused with 403 on every attempt, read again
     * on every restore. AccessStale verifies at once and the unchanged access restores the session,
     * a false alarm, so the backoff bounds it as it does the API read (44 verifications in 2 s before).
     */
    @Test fun loopARefusedReadOnEveryRestoreKeepsTheVerifyCycleBounded() {
        val fake = fake()
        val host = host(fake).startReady()
        fake.route = { if (it.path == "/api/v1/native-capabilities") MockResponse().setResponseCode(403) else null }
        val home = OkHttpHomeTransport(capture = {
            val credential = host.interceptor.bindAuthRequest(fake.url)
            HomeCredentials(credential.bearer!!, { host.interceptor.answered(credential, it) }) { host.interceptor.isCurrent(credential) }
        })
        val from = fake.count()
        host.readOnEveryRestore {
            val binding = RouteRestoreBinding.current(host.connection.session.value, ContentAccessAuthority.state.value)
            if (binding != null) kotlinx.coroutines.runBlocking { home.capabilities(HomeBinding(binding, 1, 1)) }
        }
        host.advance(6_000)
        val verifications = fake.arrived("/api/v1/users/me/content-access", from).map { it.hostMs }
        val restores = host.connection.session.value!!.restorations
        println("c4b-loop access-stale: verifications at $verifications ms, restores=$restores in 6 s")
        assertSpaced("verifications", verifications, restores)
    }
}
