package com.ferrex.android.core.auth

import com.ferrex.android.core.api.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Actual AuthManager/API continuation and independent durability, with no network or real credentials. */
@OptIn(ExperimentalCoroutinesApi::class)
class AuthCommandLifetimeTest {
    @Test fun signOutBeforeInitialLoadSupersedesAcceptedLoginBeforeAttemptEstablishment() = runTest {
        Fixture(backgroundScope).use { f ->
            f.storage.serverUrl = f.server
            val entered = CompletableDeferred<Unit>()
            val release = CountDownLatch(1)
            f.storage.beforeRead = { entered.complete(Unit); check(release.await(5, TimeUnit.SECONDS)) }
            try {
                val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
                entered.await()
                caller.cancelAndJoin()
                f.signOut(this)
                runCurrent()
                release.countDown()
                f.finishCommands()
                assertEquals(0, f.api.loginCalls)
                assertEquals(0, f.api.currentUserCalls)
                assertNull(f.storage.accessToken)
                assertTrue(f.signedIns.isEmpty())
            } finally { release.countDown() }
        }
    }

    @Test fun changeServerBeforeInitialLoadSupersedesAcceptedConnectBeforeDispatch() = runTest {
        Fixture(backgroundScope).use { f ->
            f.storage.serverUrl = "http://previous.invalid"
            val entered = CompletableDeferred<Unit>()
            val release = CountDownLatch(1)
            f.storage.beforeRead = { entered.complete(Unit); check(release.await(5, TimeUnit.SECONDS)) }
            try {
                val caller = launch { f.manager.chooseServer(f.server) }
                entered.await()
                caller.cancelAndJoin()
                val newer = launch { f.manager.chooseServer("http://other.invalid") }
                runCurrent()
                release.countDown()
                newer.join()
                f.finishCommands()
                assertEquals(0, f.api.setupCalls)
                assertEquals(0, f.api.loginCalls)
                assertEquals("http://other.invalid", f.storage.serverUrl)
            } finally { release.countDown() }
        }
    }

    @Test fun newerAcceptedLoginSupersedesConnectWaitingForInitialLoad() = runTest {
        Fixture(backgroundScope).use { f ->
            f.storage.serverUrl = f.server
            val entered = CompletableDeferred<Unit>()
            val release = CountDownLatch(1)
            f.storage.beforeRead = { entered.complete(Unit); check(release.await(5, TimeUnit.SECONDS)) }
            try {
                val old = async { f.manager.chooseServer("http://superseded.invalid") }
                entered.await()
                val newer = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
                runCurrent() // Admit the newer intent while the shared initial read remains held.
                release.countDown()
                f.api.loginEntered.await()
                f.api.loginResponse.complete(ApiResult.Success(f.tokens))
                newer.join()
                assertTrue(old.await() is ConnectResult.Error)
                assertEquals(0, f.api.setupCalls)
                assertEquals(1, f.api.loginCalls)
                assertEquals(1, f.api.currentUserCalls)
                assertEquals(1, f.signedIns.size)
            } finally { release.countDown() }
        }
    }

    @Test fun connectFinishesAfterLoadingDisposesItsAwaitingCaller() = runTest {
        Fixture(backgroundScope).use { f ->
            val entered = CompletableDeferred<Unit>()
            val release = CountDownLatch(1)
            f.storage.beforeCommit = { next ->
                if (next.serverUrl == f.server) {
                    entered.complete(Unit)
                    check(release.await(5, TimeUnit.SECONDS))
                }
            }
            try {
                val caller = launch { f.manager.chooseServer(f.server) }
                entered.await()
                caller.cancelAndJoin()
                release.countDown()
                f.finishCommands()
                assertEquals(f.server, f.storage.serverUrl)
                assertEquals(f.server, f.config.serverUrl)
                // No reachability check of its own: the lifecycle probes the chosen server (D6).
                assertEquals(0, f.api.setupCalls)
                assertTrue(caller.isCancelled)
            } finally { release.countDown() }
        }
    }

    @Test fun cancelledLoginCallerStillCompletesTokenCurrentUserAndAuthenticatedOnce() = runTest {
        Fixture(backgroundScope).use { f ->
            f.prepareLogin()
            val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
            f.api.loginEntered.await()
            caller.cancelAndJoin()
            f.api.loginResponse.complete(ApiResult.Success(f.tokens))
            f.reported.await()
            f.finishCommands()
            assertEquals(1, f.api.loginCalls)
            assertEquals(1, f.api.currentUserCalls)
            assertEquals(f.tokens.accessToken, f.storage.accessToken)
            assertTrue(caller.isCancelled)
        }
    }

    @Test fun acceptedTokenCommitAndPublicationSurviveCancelledAwaitingCaller() = runTest {
        Fixture(backgroundScope).use { f ->
            f.prepareLogin()
            val entered = CompletableDeferred<Unit>()
            val release = CountDownLatch(1)
            f.storage.beforeCommit = { next ->
                if (next.accessToken != null) {
                    entered.complete(Unit)
                    check(release.await(5, TimeUnit.SECONDS))
                }
            }
            try {
                val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
                f.api.loginEntered.await()
                f.api.loginResponse.complete(ApiResult.Success(f.tokens))
                entered.await()
                caller.cancelAndJoin()
                release.countDown()
                f.reported.await()
                f.finishCommands()
                assertEquals(f.tokens.accessToken, f.storage.accessToken)
                assertEquals(f.tokens.accessToken, f.interceptor.accessToken)
                assertEquals(1, f.api.loginCalls)
                assertEquals(1, f.api.currentUserCalls)
            } finally { release.countDown() }
        }
    }

    @Test fun signOutSupersedesAcceptedTokenCommitAfterCallerCancellation() = runTest {
        Fixture(backgroundScope).use { f ->
            f.prepareLogin()
            val entered = CompletableDeferred<Unit>()
            val release = CountDownLatch(1)
            f.storage.beforeCommit = { next ->
                if (next.accessToken != null) {
                    entered.complete(Unit)
                    check(release.await(5, TimeUnit.SECONDS))
                }
            }
            try {
                val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
                f.api.loginEntered.await()
                f.api.loginResponse.complete(ApiResult.Success(f.tokens))
                entered.await()
                caller.cancelAndJoin()
                f.signOut(this)
                runCurrent()
                assertNull(f.interceptor.accessToken)
                release.countDown()
                f.finishCommands()
                assertTrue(f.signedIns.isEmpty())
                assertNull(f.storage.accessToken)
                assertNull(f.interceptor.accessToken)
                assertEquals(1, f.api.loginCalls)
                assertEquals(0, f.api.currentUserCalls)
            } finally { release.countDown() }
        }
    }

    @Test fun signOutSupersedesBackgroundLoginWithoutLateTokenOrCurrentUser() = runTest {
        Fixture(backgroundScope).use { f ->
            f.prepareLogin()
            val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
            f.api.loginEntered.await()
            caller.cancelAndJoin()
            f.signOut(this)
            runCurrent()
            f.api.loginResponse.complete(ApiResult.Success(f.tokens))
            f.finishCommands()
            assertTrue(f.signedIns.isEmpty())
            assertNull(f.storage.accessToken)
            assertNull(f.interceptor.accessToken)
            assertEquals(1, f.api.loginCalls)
            assertEquals(0, f.api.currentUserCalls)
        }
    }

    @Test fun changeServerSupersedesBackgroundLoginWithoutReplay() = runTest {
        Fixture(backgroundScope).use { f ->
            f.prepareLogin()
            val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
            f.api.loginEntered.await()
            caller.cancelAndJoin()
            val changing = launch { f.manager.chooseServer("http://other.invalid") }
            runCurrent()
            f.api.loginResponse.complete(ApiResult.Success(f.tokens))
            changing.join()
            f.finishCommands()
            assertTrue(f.signedIns.isEmpty())
            assertEquals("http://other.invalid", f.storage.serverUrl)
            assertNull(f.storage.accessToken)
            assertEquals(1, f.api.loginCalls)
            assertEquals(0, f.api.currentUserCalls)
        }
    }

    @Test fun applicationOwnerCancellationStopsUncommittedLoginWithoutRetry() = runTest {
        Fixture(backgroundScope).use { f ->
            f.prepareLogin()
            val caller = launch { f.manager.loginWithPassword("fixture-user", "fixture-password") }
            f.api.loginEntered.await()
            f.owner.cancel()
            caller.join()
            runCurrent()
            assertTrue(caller.isCancelled)
            assertEquals(1, f.api.loginCalls)
            assertEquals(0, f.api.currentUserCalls)
            assertNull(f.storage.accessToken)
        }
    }

    private class Fixture(parent: CoroutineScope) : AutoCloseable {
        val server = "http://fixture.invalid"
        val tokens = AuthTokens("fixture-access", "fixture-refresh")
        val owner = SupervisorJob(parent.coroutineContext[Job])
        private val scope = CoroutineScope(parent.coroutineContext + owner)
        val api = HeldApi()
        val storage = MemoryStorage()
        private val durability = AuthDurabilityCoordinator(storage, Dispatchers.IO)
        val config = ServerConfig()
        val interceptor = AuthInterceptor()
        /** The logins reported to the connection lifecycle (D6 `SignedIn`). */
        val signedIns = java.util.Collections.synchronizedList(mutableListOf<String>())
        val reported = CompletableDeferred<Unit>()
        val manager = AuthManager(api, storage, config, interceptor, TokenRefreshAuthenticator(config, interceptor),
            "Fixture", "fixture", durability = durability, commandScope = scope,
            signedIn = { server, _ -> signedIns += server; reported.complete(Unit) })
        /** The lifecycle's ClearSession for a sign-out; its fence is taken as it starts. */
        fun signOut(test: CoroutineScope) = test.launch { manager.clearSession(connection = false) }
        suspend fun prepareLogin() {
            assertTrue(manager.chooseServer(server) is ConnectResult.Success)
        }
        suspend fun finishCommands() {
            owner.children.toList().joinAll()
            durability.submit({ true }).await()
        }
        override fun close() { owner.cancel(); durability.close() }
    }

    private class HeldApi : FerrexApi {
        val loginEntered = CompletableDeferred<Unit>()
        val loginResponse = CompletableDeferred<ApiResult<AuthTokens>>()
        var setupCalls = 0
        var loginCalls = 0
        var currentUserCalls = 0
        override suspend fun getSetupStatus(serverUrl: String): ApiResult<SetupStatus> {
            setupCalls++; return ApiResult.Success(SetupStatus())
        }
        override suspend fun devicePasswordLogin(username: String, password: String, deviceInfo: DeviceInfo,
                                                 rememberDevice: Boolean, binding: AuthRequestBinding): ApiResult<AuthTokens> {
            loginCalls++; loginEntered.complete(Unit); return loginResponse.await()
        }
        override suspend fun currentUser(binding: AuthRequestBinding): ApiResult<CurrentUser> {
            currentUserCalls++; return ApiResult.Success(CurrentUser("fixture-account", "fixture-user"))
        }
        override suspend fun knownDeviceUsers(deviceInfo: DeviceInfo) = ApiResult.Success(KnownDeviceProfilesResponse())
        override suspend fun requestPinChallenge(deviceId: String): ApiResult<PinChallengeResponse> = error("Unused fixture")
        override suspend fun pinLogin(request: PinLoginRequest): ApiResult<AuthTokens> = error("Unused fixture")
        override suspend fun refreshToken(refreshToken: String, binding: AuthRequestBinding): ApiResult<AuthTokens> = error("Unused fixture")
    }

    private class MemoryStorage : AuthStorage {
        var beforeRead: () -> Unit = {}
        var beforeCommit: (AuthSessionRecord) -> Unit = {}
        override fun readSession(): AuthSessionRecord { beforeRead(); return super.readSession() }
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
        override fun commitSession(record: AuthSessionRecord): Boolean {
            beforeCommit(record)
            serverUrl=record.serverUrl; accessToken=record.accessToken; refreshToken=record.refreshToken
            username=record.username; userId=record.userId; userDisplayName=record.userDisplayName
            userAvatarUrl=record.userAvatarUrl; sessionId=record.sessionId; deviceSessionId=record.deviceSessionId
            localDeviceId=record.localDeviceId; requiresPinSetup=record.requiresPinSetup; loginGeneration=record.loginGeneration
            return true
        }
    }
}
