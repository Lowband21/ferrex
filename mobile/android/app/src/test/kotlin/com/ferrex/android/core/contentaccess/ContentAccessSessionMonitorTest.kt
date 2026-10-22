package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.*
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.mockwebserver.SocketPolicy
import org.junit.Assert.*
import org.junit.Test
import java.time.Instant
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** Real authenticated manager + real HTTP decode/admission; no app process, service or credentials. */
class ContentAccessSessionMonitorTest {
    @Test fun realHttpNegotiatesFreshNonceAndIgnoresWrongDeviceWall() = runBlocking {
        Fixture().use { f ->
            f.verify()
            val first = ContentAccessAuthority.state.value
            assertNotNull(first.currentGrant())
            assertTrue(first.v2Established)
            f.verify()
            val a = f.server.takeRequest(5, TimeUnit.SECONDS)!!
            val b = f.server.takeRequest(5, TimeUnit.SECONDS)!!
            assertEquals("2", a.getHeader("X-Ferrex-Content-Lease"))
            assertTrue(a.getHeader("X-Ferrex-Verification-Nonce")!!.matches(Regex("[0-9a-f]{32}")))
            assertNotEquals(a.getHeader("X-Ferrex-Verification-Nonce"), b.getHeader("X-Ferrex-Verification-Nonce"))
            assertTrue(a.getHeader("Cache-Control")!!.contains("no-store"))
            assertEquals("Bearer fixture-access", a.getHeader("Authorization"))
            assertEquals(first.epoch, ContentAccessAuthority.state.value.epoch)
            assertNotSame(first.verification, ContentAccessAuthority.state.value.verification)
        }
    }

    @Test fun invalidSidecarsRevokeAndCannotDowngradeAfterExpiryOrRefresh() = runBlocking {
        Fixture().use { f ->
            f.verify()
            for (bad in listOf("null", "{\"version\":3,\"request_nonce\":\"bad\",\"server_now\":\"bad\"}",
                    "{\"version\":2,\"request_nonce\":\"0123456789abcdef0123456789abcdef\",\"server_now\":\"bad\"}")) {
                f.reply = { f.response(it, sidecar = bad) }
                f.verify()
                assertNull(ContentAccessAuthority.state.value.currentGrant())
                assertTrue(ContentAccessAuthority.state.value.v2Established)
            }
            f.clock.wall = Instant.parse(f.snapshot.verifiedAt).plusMillis(1)
            f.reply = { f.response(it, legacy = true) }
            f.verify()
            assertNull(ContentAccessAuthority.state.value.snapshot)
            val revision = f.auth.credentialRevision.value
            val epoch = f.auth.sessionEpoch
            assertTrue(f.auth.setRefreshedAccessToken("fixture-rotated", epoch))
            assertEquals(revision + 1, f.auth.credentialRevision.value)
            assertTrue(f.auth.setRefreshedAccessToken("fixture-rotated", epoch))
            assertEquals(revision + 1, f.auth.credentialRevision.value)
            assertTrue(ContentAccessAuthority.state.value.v2Established)
            f.verify()
            assertNull(ContentAccessAuthority.state.value.snapshot)
            f.reply = { f.response(it) }
            f.verify()
            assertNotNull(ContentAccessAuthority.state.value.currentGrant())
        }
    }

    @Test fun strictLegacyBeforeV2NeedsRealWallValidityAndNewSessionResetsNegotiationOnly() = runBlocking {
        Fixture().use { f ->
            f.reply = { f.response(it, legacy = true) }
            f.verify() // Wrong wall cannot be repaired using verified_at.
            assertNull(ContentAccessAuthority.state.value.snapshot)
            f.clock.wall = Instant.parse(f.snapshot.verifiedAt).plusMillis(1)
            f.verify()
            assertNotNull(ContentAccessAuthority.state.value.currentGrant())
            assertFalse(ContentAccessAuthority.state.value.v2Established)
            f.reply = { f.response(it) }
            f.verify()
            ContentAccessAuthority.revoke()
            assertTrue(ContentAccessAuthority.state.value.v2Established)
            ContentAccessAuthority.beginSession(f.session.serverUrl, f.user, "different-session", "different-login")
            assertFalse(ContentAccessAuthority.state.value.v2Established)
            assertNull(ContentAccessAuthority.state.value.snapshot)
        }
    }

    @Test fun transportFailureRetainsOriginalDeadlineAndResumeExpiresWithoutUptimeTimer() = runBlocking {
        Fixture().use { f ->
            f.verify()
            val original = ContentAccessAuthority.state.value
            val remaining = original.remainingValidityMillis()
            f.clock.elapsed += 1_000_000_000L
            f.reply = { MockResponse().setBody("truncated".repeat(100)).setSocketPolicy(SocketPolicy.DISCONNECT_DURING_RESPONSE_BODY) }
            f.verify()
            assertSame(original.verification, ContentAccessAuthority.state.value.verification)
            assertEquals(remaining - 1000, ContentAccessAuthority.state.value.remainingValidityMillis())
            f.clock.elapsed += 20_000_000_000L
            assertNull(ContentAccessAuthority.state.value.currentGrant())
            f.monitor.onForeground() // Production synchronous callback, no monitor/timer loop running.
            assertNull(ContentAccessAuthority.state.value.snapshot)
            assertTrue(ContentAccessAuthority.state.value.v2Established)
            assertTrue(f.revocations.get() > 0)
        }
    }

    @Test fun temporaryServerErrorRetainsTheExistingLeaseWithoutExtendingIt() = runBlocking {
        Fixture().use { f ->
            f.verify()
            val original=ContentAccessAuthority.state.value
            val remaining=original.remainingValidityMillis()
            f.clock.elapsed += 1_000_000_000L
            f.reply={ MockResponse().setResponseCode(503) }
            f.verify()
            assertSame(original.verification,ContentAccessAuthority.state.value.verification)
            assertEquals(remaining-1000,ContentAccessAuthority.state.value.remainingValidityMillis())
        }
    }

    @Test fun newerRequestWinsAndInFlightRenewalDoesNotInvalidateAcceptedGrant() = runBlocking {
        Fixture().use { f ->
            f.verify()
            val original = ContentAccessAuthority.state.value
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            val calls = AtomicInteger()
            f.reply = { request ->
                if (calls.incrementAndGet() == 1) {
                    entered.countDown()
                    check(release.await(5, TimeUnit.SECONDS))
                    MockResponse().setResponseCode(403)
                } else f.response(request, policy = 2)
            }
            try {
                val old = async(Dispatchers.Default) { f.verify() }
                assertTrue(entered.await(5, TimeUnit.SECONDS))
                assertSame(original.snapshot, ContentAccessAuthority.state.value.currentGrant())
                f.verify()
                release.countDown()
                withTimeout(5_000) { old.await() }
                assertEquals(2L, ContentAccessAuthority.state.value.currentGrant()!!.policyRevision)
                f.reply = { f.response(it, policy = 1) }
                f.verify()
                assertEquals(2L, ContentAccessAuthority.state.value.currentGrant()!!.policyRevision)
            } finally { release.countDown() }
        }
    }

    @Test fun refreshDuringHttpRetainsGrantAndRejectsOldBearerResponse() = runBlocking {
        Fixture().use { f ->
            f.verify()
            val original = ContentAccessAuthority.state.value.verification
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            f.reply = { request -> entered.countDown(); check(release.await(5, TimeUnit.SECONDS)); f.response(request) }
            try {
                val old = async(Dispatchers.Default) { f.verify() }
                assertTrue(entered.await(5, TimeUnit.SECONDS))
                val epoch = f.auth.sessionEpoch
                assertTrue(f.auth.setRefreshedAccessToken("fixture-rotated", epoch))
                release.countDown()
                withTimeout(5_000) { old.await() }
                assertSame(original, ContentAccessAuthority.state.value.verification)
                assertTrue(ContentAccessAuthority.state.value.v2Established)
                f.reply = { f.response(it) }
                f.verify()
                val accepted = ContentAccessAuthority.state.value.verification
                assertNotNull(accepted)
                assertTrue(f.auth.setRefreshedAccessToken("fixture-rotated", epoch))
                assertSame(accepted, ContentAccessAuthority.state.value.verification)
                f.auth.clearAccessToken()
                assertNull(ContentAccessAuthority.state.value.currentGrant())
            } finally { release.countDown() }
        }
    }

    @Test fun sameAccountNewLoginCannotAdoptHeldPreviousSessionResponse() = runBlocking {
        Fixture().use { f ->
            f.verify()
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            f.reply = { request -> entered.countDown(); check(release.await(5, TimeUnit.SECONDS)); f.response(request) }
            try {
                val old = async(Dispatchers.Default) { f.verify() }
                assertTrue(entered.await(5, TimeUnit.SECONDS))
                val replacement = f.loginAgain()
                assertNotEquals(f.session.sessionKey, replacement.sessionKey)
                assertNotEquals(f.session.loginGeneration, replacement.loginGeneration)
                ContentAccessAuthority.beginSession(replacement.serverUrl, f.user, replacement.sessionKey, replacement.loginGeneration)
                release.countDown()
                withTimeout(5_000) { old.await() }
                assertNull(ContentAccessAuthority.state.value.snapshot)
                assertFalse(ContentAccessAuthority.state.value.v2Established)
                f.reply = { f.response(it) }
                f.monitor.verify(replacement)
                assertNotNull(ContentAccessAuthority.state.value.currentGrant())
            } finally { release.countDown() }
        }
    }

    @Test fun replay304AndMalformedBodiesDoNotRetainGrant() = runBlocking {
        Fixture().use { f ->
            var replay: String? = null
            f.reply = { request ->
                val nonce = request.getHeader("X-Ferrex-Verification-Nonce")!!
                val echo = replay ?: nonce.also { replay = it }
                f.response(request, sidecar = "{\"version\":2,\"request_nonce\":\"$echo\",\"server_now\":\"${f.snapshot.verifiedAt}\"}")
                    .setHeader("Cache-Control", "public, max-age=3600")
            }
            f.verify()
            assertNotNull(ContentAccessAuthority.state.value.currentGrant())
            f.verify()
            assertEquals(2, f.server.requestCount) // A cached response is never used.
            assertNull(ContentAccessAuthority.state.value.snapshot)
            for (response in listOf(MockResponse().setResponseCode(304), MockResponse().setBody("malformed"))) {
                f.reply = { response }
                f.verify()
                assertNull(ContentAccessAuthority.state.value.snapshot)
                assertTrue(ContentAccessAuthority.state.value.v2Established)
            }
        }
    }

    private class Fixture : AutoCloseable {
        val server = MockWebServer().apply { start() }
        val user = UUID.randomUUID().toString()
        val snapshot = leaseTestSnapshot(user)
        val clock = LeaseTestClock()
        val auth = AuthInterceptor()
        val owner = SupervisorJob()
        private val config = ServerConfig()
        private val storage = MemoryStorage(server.url("/").toString().trimEnd('/'), user)
        private val durability = AuthDurabilityCoordinator(storage)
        private val api = object : FerrexApi {
            override suspend fun currentUser(binding: AuthRequestBinding) = ApiResult.Success(CurrentUser(user, "Fixture"))
            override suspend fun getSetupStatus(serverUrl: String) = ApiResult.Success(SetupStatus())
            override suspend fun knownDeviceUsers(deviceInfo: DeviceInfo) = ApiResult.Success(KnownDeviceProfilesResponse())
            override suspend fun devicePasswordLogin(username: String, password: String, deviceInfo: DeviceInfo,
                rememberDevice: Boolean, binding: AuthRequestBinding): ApiResult<AuthTokens> =
                ApiResult.Success(AuthTokens("fixture-next", "fixture-refresh", userId = user))
            override suspend fun requestPinChallenge(deviceId: String): ApiResult<PinChallengeResponse> = error("Unexpected challenge")
            override suspend fun pinLogin(request: PinLoginRequest): ApiResult<AuthTokens> = error("Unexpected PIN")
            override suspend fun refreshToken(refreshToken: String, binding: AuthRequestBinding): ApiResult<AuthTokens> = error("Unexpected refresh")
        }
        val manager = AuthManager(api, storage, config, auth, TokenRefreshAuthenticator(config, auth), "Fixture", "fixture",
            durability = durability, reconnectScope = CoroutineScope(owner + Dispatchers.Default))
        val session: SessionState.Authenticated
        val revocations = AtomicInteger()
        val monitor = ContentAccessSessionMonitor(manager, auth, OkHttpClient(), clock) { revocations.incrementAndGet() }
        @Volatile var reply: (RecordedRequest) -> MockResponse = { response(it) }
        init {
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) = reply(request) }
            runBlocking { withTimeout(5_000) { manager.initialize() } }
            session = manager.sessionState.value as SessionState.Authenticated
            ContentAccessAuthority.beginSession(session.serverUrl, user, session.sessionKey, session.loginGeneration)
        }
        suspend fun verify() { withTimeout(15_000) { monitor.verify(session) } }
        suspend fun loginAgain(): SessionState.Authenticated {
            manager.signOut()
            durability.submit({ true }).await()
            assertTrue(manager.loginWithPassword("Fixture", "fixture-only") is LoginResult.Success)
            return manager.sessionState.value as SessionState.Authenticated
        }
        fun response(request: RecordedRequest, legacy: Boolean = false, sidecar: String? = null, policy: Long = 1): MockResponse {
            val lease = sidecar ?: "{\"version\":2,\"request_nonce\":\"${request.getHeader("X-Ferrex-Verification-Nonce")}\",\"server_now\":\"${snapshot.verifiedAt}\"}"
            return MockResponse().setHeader("Cache-Control", "no-store").setBody("""
                {"status":"success","data":{"account_id":"$user","server_id":"${snapshot.serverId}",
                "policy_revision":$policy,"corpus_revision":1,"permitted_library_ids":["library"],
                "verified_at":"${snapshot.verifiedAt}","expires_at":"${snapshot.expiresAt}"}${if (legacy) "" else ",\"lease\":$lease"}}
            """.trimIndent())
        }
        override fun close() {
            ContentAccessAuthority.beginSession(null, null)
            owner.cancel(); durability.close(); server.close()
        }
    }

    private class MemoryStorage(override var serverUrl: String?, account: String) : AuthStorage {
        override var accessToken: String? = "fixture-access"
        override var refreshToken: String? = "fixture-refresh"
        override var username: String? = "Fixture"
        override var userId: String? = account
        override var userDisplayName: String? = "Fixture"
        override var userAvatarUrl: String? = null
        override var sessionId: String? = UUID.randomUUID().toString()
        override var deviceSessionId: String? = UUID.randomUUID().toString()
        override var localDeviceId: String? = UUID.randomUUID().toString()
        override var requiresPinSetup = false
        override var loginGeneration: String? = UUID.randomUUID().toString()
        override fun commitSession(record: AuthSessionRecord): Boolean {
            serverUrl=record.serverUrl; accessToken=record.accessToken; refreshToken=record.refreshToken
            username=record.username; userId=record.userId; userDisplayName=record.userDisplayName
            userAvatarUrl=record.userAvatarUrl; sessionId=record.sessionId; deviceSessionId=record.deviceSessionId
            localDeviceId=record.localDeviceId; requiresPinSetup=record.requiresPinSetup; loginGeneration=record.loginGeneration
            return true
        }
    }
}
