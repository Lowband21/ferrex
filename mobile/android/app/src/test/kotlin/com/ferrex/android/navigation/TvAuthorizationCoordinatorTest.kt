package com.ferrex.android.navigation

import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.presentation.core.ConnectionView
import kotlinx.coroutines.flow.MutableStateFlow
import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.*
import com.ferrex.android.core.auth.tv.*
import com.ferrex.android.core.auth.enrollment.*
import com.ferrex.android.ui.auth.tv.TvSignInAction
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.time.Instant
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@OptIn(ExperimentalCoroutinesApi::class)
class TvAuthorizationCoordinatorTest {
    @Test fun fullSessionRefreshInvalidatesReviewHandlesCallbacksAndLateRepliesWhileLogicalLoginStaysSame() = runTest {
        val account = "20000000-0000-0000-0000-000000000001"
        val oldSession = "40000000-0000-0000-0000-000000000001"
        val newSession = "40000000-0000-0000-0000-000000000002"
        val finalSession = "40000000-0000-0000-0000-000000000003"
        withFixture(this, beforeInitialize = { f ->
            f.storage.accessToken = "old-access"; f.storage.refreshToken = "old-refresh"
            f.storage.sessionId = oldSession; f.storage.deviceSessionId = "50000000-0000-0000-0000-000000000001"
            f.storage.userId = account; f.storage.username = "fixture"; f.storage.loginGeneration = "retained-logical-login"
            f.api.currentUserResult = ApiResult.Success(CurrentUser(account, "fixture"))
        }) { f ->
            val entered = CompletableDeferred<Unit>(); val release = CountDownLatch(1)
            val reviewCount = java.util.concurrent.atomic.AtomicInteger()
            f.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path!!.endsWith("/capabilities") -> json(f.capabilities)
                request.path == "/api/v1/auth/tv/review" -> {
                    if (reviewCount.incrementAndGet() == 2) { entered.complete(Unit); check(release.await(5, TimeUnit.SECONDS)) }
                    val device = TvDevice("30000000-0000-0000-0000-000000000001", "ed25519",
                        java.util.Base64.getEncoder().encodeToString(ByteArray(32) { 1 }), "android", "test", "Fixture TV", null, "FerrexAndroid/test", true)
                    json(TvReview(f.status(TvState.Pending, "0"), account, device, "0".repeat(64),
                        java.util.Base64.getEncoder().encodeToString(ByteArray(32) { 2 })))
                }
                else -> MockResponse().setResponseCode(500)
            } }
            val logical = f.sessions.value!!
            suspend fun refresh(id: String, bearer: String) {
                val accepted = withContext(Dispatchers.IO) {
                    f.authenticator.onTokenRefreshed!!.invoke(AuthTokens(bearer, "$bearer-refresh", 3600, id,
                        "50000000-0000-0000-0000-000000000001", account), f.interceptor.sessionEpoch)
                }
                assertTrue(accepted)
                val current = f.sessions.value!!
                assertEquals(logical.sessionKey, current.sessionKey); assertEquals(logical.loginGeneration, current.loginGeneration)
            }
            f.root.openPhone(); val entry = f.root.phone.first { it.binding != null }
            assertEquals(oldSession, entry.binding!!.sessionGeneration)
            f.root.review(entry, "0123ABCD"); val review = f.root.phone.first { it.feature.stage == TvPhoneStage.Review }
            refresh(newSession, "new-access")
            assertFalse(f.root.phoneVisibleForCurrentSession())
            f.root.decide(review, true); f.root.checkDecision(review)
            f.root.phone.first { !it.visible }; runCurrent()
            f.root.openPhone(); val replacement = f.root.phone.first { it.binding != null }
            assertEquals(newSession, replacement.binding!!.sessionGeneration)
            val observed = mutableListOf<TvPhoneStage>()
            val observer = backgroundScope.launch { f.root.phone.collect { observed += it.feature.stage } }
            try {
                val previousJobs = f.ownerJob.children.toSet()
                f.root.review(replacement, "0123ABCD"); entered.await()
                val pendingReview = f.ownerJob.children.single { it !in previousJobs }
                refresh(finalSession, "final-access")
                f.root.phone.first { !it.visible }
                release.countDown()
                pendingReview.join(); runCurrent()
                assertFalse(observed.contains(TvPhoneStage.Review))
                f.root.openPhone(); val fresh = f.root.phone.first { it.binding != null }
                assertEquals(finalSession, fresh.binding!!.sessionGeneration)
                assertEquals(TvPhoneStage.EnterCode, fresh.feature.stage); runCurrent()
                assertFalse(observed.contains(TvPhoneStage.Review))
                val requests = List(f.server.requestCount) { f.server.takeRequest() }
                assertTrue(requests.none { it.path!!.endsWith("/decision") })
                assertEquals(listOf("Bearer old-access", "Bearer new-access"),
                    requests.filter { it.path == "/api/v1/auth/tv/review" }.map { it.getHeader("Authorization") })
            } finally { release.countDown(); observer.cancel() }
        }
    }
    @Test fun rememberedPhoneHookRejectsClosedStaleAndMismatchedServerFrames() = runTest {
        val account = "20000000-0000-0000-0000-000000000001"
        withFixture(this, beforeInitialize = { f ->
            f.storage.accessToken = "access"; f.storage.refreshToken = "refresh"
            f.storage.sessionId = "40000000-0000-0000-0000-000000000001"
            f.storage.userId = account; f.storage.username = "fixture"; f.storage.loginGeneration = "logical-login"
            f.api.currentUserResult = ApiResult.Success(CurrentUser(account, "fixture"))
        }) { f ->
            f.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) =
                if (request.path!!.endsWith("/capabilities")) json(f.capabilities)
                else MockResponse().setResponseCode(403).setBody("""{"error":"authorization_denied"}""") }
            f.root.openPhone(); val entry = f.root.phone.first { it.binding != null }
            f.root.review(entry, "0123ABCD")
            val denied = f.root.phone.first { it.feature.failure == TvFailure.Denied }
            assertEquals("0123ABCD", denied.reviewedCode)
            f.root.rememberPhone(denied.copy(differentServer = true), "password"); runCurrent()
            assertEquals(0, f.api.rememberedCalls)
            f.root.closePhone(); runCurrent()
            f.root.rememberPhone(denied, "password"); runCurrent()
            assertEquals(0, f.api.rememberedCalls)
            f.root.openPhone(); val reopened = f.root.phone.first { it.visible }
            f.root.rememberPhone(denied, "password"); runCurrent()
            assertEquals(0, f.api.rememberedCalls)
            f.root.rememberPhone(reopened, "password")
            f.root.phone.first { it.rememberError != null }
            assertEquals(1, f.api.rememberedCalls)
        }
    }

    @Test fun unregisteredPhoneEntersExplicitPasswordStepAndRetainsPendingCodeAcrossBack() = runTest {
        val account = "20000000-0000-0000-0000-000000000001"
        withFixture(this, beforeInitialize = { f ->
            f.storage.accessToken = "access"; f.storage.refreshToken = "refresh"
            f.storage.sessionId = "40000000-0000-0000-0000-000000000001"
            f.storage.userId = account; f.storage.username = "fixture"; f.storage.loginGeneration = "logical-login"
            f.api.currentUserResult = ApiResult.Success(CurrentUser(account, "fixture"))
        }) { f ->
            f.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) =
                if (request.path!!.endsWith("/capabilities")) json(f.capabilities)
                else MockResponse().setResponseCode(403).setBody("""{"error":"authorization_denied"}""") }
            f.root.openPhone(); val entry = f.root.phone.first { it.binding != null }
            f.root.review(entry, "0123ABCD")
            val denied = f.root.phone.first { it.feature.failure == TvFailure.Denied }
            f.root.startEnrollment(denied)
            val enrollment = f.root.phone.first { it.enrollment.stage == EnrollmentStage.Password }
            assertEquals("0123ABCD", enrollment.enrollment.code)
            f.root.closePhone(); f.root.phone.first { !it.visible }
            f.root.finishEnrollment(enrollment); f.root.submitEnrollment(enrollment, "2580".toCharArray(), charArrayOf()); runCurrent()
            f.root.openPhone(); val reopened = f.root.phone.first { it.visible }
            assertEquals(EnrollmentStage.Password, reopened.enrollment.stage)
            assertEquals("0123ABCD", reopened.enrollment.code)
            assertEquals(0, f.api.rememberedCalls)
            f.root.leaveEnrollment(reopened)
            val returned = f.root.phone.first { !it.enrollmentActive }
            assertEquals(TvPhoneStage.EnterCode, returned.feature.stage); assertEquals("0123ABCD", returned.initialCode)
            f.root.rememberPhone(reopened, "password"); runCurrent(); assertEquals(0, f.api.rememberedCalls)
            assertEquals(2, f.server.requestCount) // Discovery and original review only.
        }
    }

    @Test fun rootDisposalImmediatelyFencesBoundTransportAndOldButtons() = runTest {
        withFixture(this) { f ->
            f.root.openTv(); val frame = f.root.tv.first { it.binding != null }
            assertTrue(f.auth.isCurrentTvAuthorization(frame.binding!!))
            f.root.close()
            assertFalse(f.auth.isCurrentTvAuthorization(frame.binding!!)); assertFalse(f.root.tv.value.visible)
            f.root.tvAction(frame, TvSignInAction.Start); runCurrent()
            assertEquals(1, f.server.requestCount)
        }
    }
    @Test fun passwordFallbackDuringBlockedKeyPreparationPreventsLateChallengeCreation() = runTest {
        withFixture(this) { f ->
            f.root.openTv()
            val frame = f.root.tv.first { it.binding != null }
            val entered = CompletableDeferred<Unit>(); val release = CountDownLatch(1)
            f.storage.beforeCommit = { record -> if (record.localDeviceId != null) {
                assertFalse(Thread.holdsLock(f.interceptor)); entered.complete(Unit)
                check(release.await(5, TimeUnit.SECONDS))
            } }
            f.root.tvAction(frame, TvSignInAction.Start)
            try {
                entered.await()
                f.root.tvAction(frame, TvSignInAction.UsePassword)
                f.root.tv.first { it.passwordSelected && !it.visible }
            } finally { release.countDown() }
            f.root.tv.first { !it.preparing }; runCurrent()
            assertEquals(1, f.server.requestCount) // Discovery only, no late create or capability recheck.
            assertEquals("/api/v1/auth/tv/capabilities", f.server.takeRequest().path)
        }
    }
    @Test fun lostCancellationKeepsRecoveryAttachedUntilCorrelatedStatusConfirmsCancellation() = runTest {
        withFixture(this) { f ->
            f.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                request.path!!.endsWith("/capabilities") -> json(f.capabilities)
                request.path == "/api/v1/auth/tv/requests" -> {
                    val create = tvJson.decodeFromString(TvCreate.serializer(), request.body.readUtf8())
                    json(TvCreated(f.status(TvState.Pending, "0"), "0123ABCD", TvProof.digest(TvProof.create(create))))
                }
                request.path!!.endsWith("/cancel") -> MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
                request.path!!.endsWith("/status") -> json(f.status(TvState.Cancelled, "1"))
                else -> MockResponse().setResponseCode(500)
            } }
            f.root.openTv(); val idle = f.root.tv.first { it.binding != null }
            f.root.tvAction(idle, TvSignInAction.Start)
            val waiting = f.root.tv.first { it.feature.stage == TvSignInStage.Waiting }
            f.root.tvAction(waiting, TvSignInAction.UsePassword)
            val unknown = f.root.tv.first { it.feature.stage == TvSignInStage.CancelUnknown }
            assertTrue(unknown.visible); assertFalse(unknown.passwordSelected)
            assertEquals(4, f.server.requestCount) // Discovery, recheck, create and one cancel.
            f.clock.elapsed += 5000
            f.root.tvAction(unknown, TvSignInAction.CheckStatus)
            val closed = f.root.tv.first { it.passwordSelected && !it.visible }
            assertEquals(TvState.Cancelled, closed.feature.status!!.state)
            val requests = List(f.server.requestCount) { f.server.takeRequest().path!! }
            assertEquals(1, requests.count { it.endsWith("/cancel") })
            assertEquals(1, requests.count { it == "/api/v1/auth/tv/requests" })
        }
    }
    private suspend fun withFixture(test: TestScope, beforeInitialize: (Fixture) -> Unit = {}, block: suspend (Fixture) -> Unit) {
        Dispatchers.setMain(StandardTestDispatcher(test.testScheduler))
        val job = SupervisorJob(test.backgroundScope.coroutineContext[Job])
        val f = Fixture(CoroutineScope(job + Dispatchers.Main.immediate))
        try { beforeInitialize(f); f.start(); block(f) }
        finally { f.root.close(); job.cancelAndJoin(); f.durability.close(); f.server.shutdown(); Dispatchers.resetMain() }
    }
    private class Clock : TvClock {
        var elapsed = 1000L
        val wall = System.currentTimeMillis()
        override fun epochMillis() = wall
        override fun elapsedMillis() = elapsed
    }
    private class Fixture(scope: CoroutineScope) {
        val ownerJob = requireNotNull(scope.coroutineContext[Job])
        val server = MockWebServer().also { it.start() }
        val clock = Clock()
        val capabilities = TvCapabilities(1, true, "10000000-0000-0000-0000-000000000001", "ferrex-tv-proof-v1", "ed25519", 300, 5, false)
        val storage = Storage().also { it.serverUrl = server.url("/").toString().trimEnd('/') }
        val durability = AuthDurabilityCoordinator(storage)
        val config = ServerConfig()
        val interceptor = AuthInterceptor()
        val api = Api()
        val authenticator = TokenRefreshAuthenticator(config, interceptor)
        /** The connection lifecycle's session and view (D6), as its host publishes them. */
        val sessions = MutableStateFlow<SignedInSession?>(null)
        val views = MutableStateFlow<ConnectionView?>(null)
        private var epochs = 0uL
        val auth = AuthManager(api, storage, config, interceptor, authenticator, "Fixture TV", "test",
            durability = durability, commandScope = scope, tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance },
            connected = { sessions.value },
            signedIn = { server, identity -> sessions.value = testSession(server, identity.user, ++epochs, identity.loginGeneration) })
        /** The lifecycle's start, natively: the stored session's read and validation bind the session. */
        suspend fun start() {
            val (server, account) = auth.readStoredSession()
            val validated = if (account != null) auth.validateSession() as? ApiResult.Success else null
            sessions.value = validated?.let { testSession(server!!, it.data.user, ++epochs, it.data.loginGeneration) }
        }
        val root = TvAuthorizationCoordinator(auth, sessions, views, interceptor, scope, "Fixture TV", "test", clock,
            object : EnrollmentStore {
                var saved: EnrollmentRecovery? = null
                override fun read() = saved
                override fun write(value: EnrollmentRecovery) { saved = value }
                override fun clear() { saved = null }
            })
        init { server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) = json(capabilities) } }
        fun status(state: TvState, revision: String) = TvStatus("10000000-0000-0000-0000-000000000010", state, revision,
            Instant.ofEpochMilli(clock.wall + 300000).toString(), poll_interval_seconds = 5)
    }
    private class Storage : AuthStorage {
        var beforeCommit: (AuthSessionRecord) -> Unit = {}
        override fun commitSession(record: AuthSessionRecord): Boolean {
            beforeCommit(record)
            serverUrl = record.serverUrl; accessToken = record.accessToken; refreshToken = record.refreshToken
            username = record.username; userId = record.userId; userDisplayName = record.userDisplayName
            userAvatarUrl = record.userAvatarUrl; sessionId = record.sessionId; deviceSessionId = record.deviceSessionId
            localDeviceId = record.localDeviceId; requiresPinSetup = record.requiresPinSetup; loginGeneration = record.loginGeneration
            return true
        }
        override var serverUrl: String? = null
        override var accessToken: String? = null
        override var refreshToken: String? = null
        override var username: String? = null
        override var userId: String? = null
        override var userDisplayName: String? = null
        override var userAvatarUrl: String? = null
        override var sessionId: String? = null
        override var deviceSessionId: String? = null
        override var localDeviceId: String? = null
        override var requiresPinSetup = false
        override var loginGeneration: String? = null
    }
    private class Api : FerrexApi {
        var rememberedCalls = 0
        override suspend fun rememberedDevicePasswordLogin(username: String, password: String, deviceInfo: DeviceInfo,
            publicKey: String, binding: AuthRequestBinding): ApiResult<AuthTokens> {
            rememberedCalls++; return ApiResult.NetworkError("fixture unavailable")
        }
        var currentUserResult: ApiResult<CurrentUser> = ApiResult.NetworkError("unused")
        override suspend fun getSetupStatus(serverUrl: String): ApiResult<SetupStatus> = ApiResult.NetworkError("unused")
        override suspend fun knownDeviceUsers(deviceInfo: DeviceInfo): ApiResult<KnownDeviceProfilesResponse> = ApiResult.NetworkError("unused")
        override suspend fun devicePasswordLogin(username: String, password: String, deviceInfo: DeviceInfo, rememberDevice: Boolean, binding: AuthRequestBinding): ApiResult<AuthTokens> = ApiResult.NetworkError("unused")
        override suspend fun requestPinChallenge(deviceId: String): ApiResult<PinChallengeResponse> = ApiResult.NetworkError("unused")
        override suspend fun pinLogin(request: PinLoginRequest): ApiResult<AuthTokens> = ApiResult.NetworkError("unused")
        override suspend fun refreshToken(refreshToken: String, binding: AuthRequestBinding): ApiResult<AuthTokens> = ApiResult.NetworkError("unused")
        override suspend fun currentUser(binding: AuthRequestBinding): ApiResult<CurrentUser> = currentUserResult
    }
    private companion object {
        inline fun <reified T> json(value: T) = MockResponse().setBody("{\"status\":\"success\",\"data\":" + tvJson.encodeToString(value) + "}")
    }
}
