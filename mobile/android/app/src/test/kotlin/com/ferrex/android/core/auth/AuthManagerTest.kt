package com.ferrex.android.core.auth

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthTokens
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.DeviceInfo
import com.ferrex.android.core.api.FerrexApi
import com.ferrex.android.core.api.KnownDeviceProfilesResponse
import com.ferrex.android.core.api.PinChallengeResponse
import com.ferrex.android.core.api.PinLoginRequest
import com.ferrex.android.core.api.RefreshInvalidationReason
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.SetupStatus
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.auth.tv.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.UUID

@OptIn(ExperimentalCoroutinesApi::class)
class AuthManagerTest {
    @Test fun tvRootReleaseDuringValidationRejectsUnadmittedDelivery() = runTest {
        val f = Fixture(tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance })
        val server = prepareTv(f); val delivery = tvDelivery(f)
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.api.afterCurrentUser = { f.manager.releaseTvAuthorizationServer(server) }
        assertEquals(TvAdmissionResult.Rejected, f.manager.admitTvAuthorization(server, delivery))
        assertNull(f.storage.accessToken); assertNull(f.interceptor.accessToken)
        org.junit.Assert.assertFalse(f.manager.sessionState.value is SessionState.Authenticated)
        f.durability.close()
    }
    @Test fun resetThenSuccessfulOrFailedPasswordFallbackReusesRetainedProofIdentity() = runTest {
        for (success in listOf(true, false)) {
            val prefs = TvProofTestPreferences(); val proofStore = TvAuthorizationProofStore { prefs.instance }
            val f = Fixture(reconnectScope = backgroundScope, tvProofStore = proofStore)
            prepareTv(f)
            val original = requireNotNull(f.manager.prepareTvProofIdentity())
            val publicKey = original.signer.publicKeyBase64
            f.manager.resetConnection(); f.drain()
            assertNull(f.storage.localDeviceId)
            f.api.setupResults += ApiResult.Success(SetupStatus(hasAdmin = true, needsSetup = false))
            assertTrue(f.manager.connectToServer("http://ferrex.local") is ConnectResult.Success)
            f.api.loginResults += if (success) ApiResult.Success(AuthTokens("password-access", "password-refresh", userId = testUser.id))
                else ApiResult.HttpError(401, "rejected")
            if (success) f.api.currentUserResults += ApiResult.Success(testUser)
            val result = f.manager.loginWithPassword("fixture", "password")
            assertEquals(success, result is LoginResult.Success)
            assertEquals(original.deviceId, f.api.loginCalls.single().deviceInfo.deviceId)
            assertEquals(original.deviceId, f.storage.localDeviceId)
            f.manager.signOut(); f.drain()
            val restored = requireNotNull(f.manager.prepareTvProofIdentity())
            assertEquals(original.deviceId, restored.deviceId); assertEquals(publicKey, restored.signer.publicKeyBase64)
            f.durability.close()
        }
    }
    @Test fun tvDeliveryValidatesCapturedCredentialsThenPublishesNormalDurableSession() = runTest {
        val f = Fixture(tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance })
        val server = prepareTv(f)
        f.api.currentUserResults += ApiResult.Success(testUser)
        assertEquals(TvAdmissionResult.Accepted, f.manager.admitTvAuthorization(server, tvDelivery(f)))
        val state = f.manager.sessionState.value as SessionState.Authenticated
        assertEquals(testUser, state.user); assertTrue(state.requiresPinSetup)
        assertEquals(f.storage.loginGeneration, state.loginGeneration); assertTrue(!state.loginGeneration.isNullOrBlank())
        assertEquals("tv-access", f.storage.accessToken); assertEquals("tv-refresh", f.storage.refreshToken)
        assertEquals("tv-access", f.interceptor.accessToken)
        val registered = requireNotNull(f.manager.authenticatedDeviceIdentity())
        assertEquals(f.storage.localDeviceId, registered.clientDeviceId)
        assertEquals(f.storage.deviceSessionId, registered.deviceSessionId)
        assertEquals(f.storage.sessionId, registered.serverAuthSessionId)
        assertEquals(state.sessionKey, registered.sessionKey)
        assertEquals("tv-access", f.api.currentUserBindings.single().bearer)
        org.junit.Assert.assertFalse(f.api.currentUserBindings.single().refreshAllowed)
        assertEquals(0, f.api.refreshCalls)
        org.junit.Assert.assertFalse(f.manager.isCurrentTvAuthorization(server))
        f.durability.close()
    }
    @Test fun tvDeliveryWithWrongUserOrNoncanonicalSessionNeverCommitsCredentials() = runTest {
        val f = Fixture(tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance })
        val server = prepareTv(f)
        val delivery = tvDelivery(f)
        assertEquals(TvAdmissionResult.Rejected, f.manager.admitTvAuthorization(server,
            TvCredentialDelivery(delivery.tokens.copy(sessionId = "not-a-session"), delivery.deviceId)))
        assertEquals(0, f.api.currentUserCalls)
        f.api.currentUserResults += ApiResult.Success(testUser.copy(id = UUID.randomUUID().toString()))
        assertEquals(TvAdmissionResult.Rejected, f.manager.admitTvAuthorization(server, delivery))
        assertNull(f.storage.accessToken); assertNull(f.storage.loginGeneration); assertNull(f.interceptor.accessToken)
        org.junit.Assert.assertFalse(f.manager.sessionState.value is SessionState.Authenticated)
        f.durability.close()
    }
    @Test fun tvTemporaryValidationAndDiskFailureRetainSameDeliveryForExplicitAdmissionRetry() = runTest {
        val f = Fixture(tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance })
        val server = prepareTv(f); val delivery = tvDelivery(f)
        f.api.currentUserResults += ApiResult.NetworkError("offline")
        assertEquals(TvAdmissionResult.Retryable, f.manager.admitTvAuthorization(server, delivery))
        f.storage.commitsSucceed = false; f.api.currentUserResults += ApiResult.Success(testUser)
        assertEquals(TvAdmissionResult.Retryable, f.manager.admitTvAuthorization(server, delivery))
        assertNull(f.storage.accessToken); assertNull(f.interceptor.accessToken)
        assertTrue(f.manager.isCurrentTvAuthorization(server))
        f.storage.commitsSucceed = true; f.api.currentUserResults += ApiResult.Success(testUser)
        assertEquals(TvAdmissionResult.Accepted, f.manager.admitTvAuthorization(server, delivery))
        assertEquals(0, f.api.refreshCalls); assertEquals(3, f.api.currentUserCalls)
        f.durability.close()
    }
    @Test fun tvServerReplacementDuringValidationRejectsOldDelivery() = runTest {
        val f = Fixture(tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance })
        val server = prepareTv(f); val delivery = tvDelivery(f)
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.api.afterCurrentUser = { f.manager.changeServer() }
        assertEquals(TvAdmissionResult.Rejected, f.manager.admitTvAuthorization(server, delivery)); f.drain()
        assertNull(f.storage.accessToken); assertNull(f.interceptor.accessToken)
        org.junit.Assert.assertFalse(f.manager.isCurrentTvAuthorization(server))
        f.durability.close()
    }
    @Test fun tvServerReplacementDuringBlockedCommitRollsBackBeforeQueuedClearWithoutHoldingAuthMonitor() = runTest {
        val f = Fixture(reconnectScope = backgroundScope, tvProofStore = TvAuthorizationProofStore { TvProofTestPreferences().instance })
        val server = prepareTv(f); val delivery = tvDelivery(f)
        val entered = CompletableDeferred<Unit>(); val release = java.util.concurrent.CountDownLatch(1)
        val writes = java.util.Collections.synchronizedList(mutableListOf<String?>())
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.storage.beforeCommit = { next ->
            org.junit.Assert.assertFalse(Thread.holdsLock(f.interceptor)); writes += next.accessToken
            if (next.accessToken != null) { entered.complete(Unit); check(release.await(5, java.util.concurrent.TimeUnit.SECONDS)) }
        }
        var result: TvAdmissionResult? = null
        val pending = launch { result = f.manager.admitTvAuthorization(server, delivery) }
        try {
            entered.await(); f.manager.changeServer(); runCurrent()
            assertNull(f.interceptor.accessToken)
        } finally { release.countDown() }
        pending.join(); f.drain()
        assertEquals(TvAdmissionResult.Rejected, result)
        assertEquals(listOf("tv-access", null, null), writes.toList())
        assertNull(f.storage.accessToken); assertNull(f.storage.loginGeneration)
        org.junit.Assert.assertFalse(f.manager.sessionState.value is SessionState.Authenticated)
        f.durability.close()
    }
    private suspend fun prepareTv(f: Fixture): TvServerBinding {
        f.storage.serverUrl = "http://ferrex.local"; f.manager.initialize()
        assertTrue(f.manager.prepareTvProofIdentity() != null)
        val location = requireNotNull(f.manager.tvAuthorizationLocation())
        return requireNotNull(f.manager.bindTvAuthorizationServer(location, TvCapabilities(1, true,
            "10000000-0000-0000-0000-000000000001", "ferrex-tv-proof-v1", "ed25519", 300, 5, false)))
    }
    private fun tvDelivery(f: Fixture) = TvCredentialDelivery(AuthTokens("tv-access", "tv-refresh", 3600,
        "10000000-0000-0000-0000-000000000002", "10000000-0000-0000-0000-000000000003", testUser.id, true), requireNotNull(f.storage.localDeviceId))
    @Test
    fun restoredSessionValidatesCurrentUserBeforeAuthenticated() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.api.currentUserResults += ApiResult.Success(testUser)

        fixture.manager.initialize()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.Authenticated)
        assertEquals("saved-access", fixture.interceptor.accessToken)
        assertEquals("http://ferrex.local", (state as SessionState.Authenticated).serverUrl)
        assertEquals(AuthConnectionHealth.Online, state.connectionHealth)
    }

    @Test
    fun restoredSessionLaunchesAuthenticatedOfflineWhenCurrentUserUnreachableWithCachedIdentity() = runTest {
        val fixture = Fixture(
            reconnectScope = backgroundScope,
            reconnectBackoffDelaysMillis = listOf(1_000L),
        )
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.storage.username = testUser.username
        fixture.storage.userId = testUser.id
        fixture.storage.userDisplayName = testUser.displayName
        fixture.api.currentUserResults += ApiResult.NetworkError("offline")

        fixture.manager.initialize()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.Authenticated)
        state as SessionState.Authenticated
        assertEquals(AuthConnectionHealth.Offline, state.connectionHealth)
        assertEquals(RecoverableFailureReason.ServerUnreachable, state.offlineReason)
        assertEquals(testUser.id, state.user.id)
        assertEquals(testUser.displayName, state.user.displayName)
        assertEquals("saved-access", fixture.storage.accessToken)
        assertEquals("saved-refresh", fixture.storage.refreshToken)
        assertEquals("http://ferrex.local", fixture.storage.serverUrl)
        assertEquals("saved-access", fixture.interceptor.accessToken)
        assertTrue(fixture.resetClears.isEmpty())
    }

    @Test
    fun accessToken401RefreshesOnceAndValidatesRetriedUser() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "stale-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.api.currentUserResults += ApiResult.HttpError(401, "Unauthorized")
        fixture.api.refreshResults += ApiResult.Success(
            AuthTokens(accessToken = "new-access", refreshToken = "new-refresh", userId = testUser.id),
        )
        fixture.api.currentUserResults += ApiResult.Success(testUser)

        fixture.manager.initialize()

        assertTrue(fixture.manager.sessionState.value is SessionState.Authenticated)
        assertEquals("new-access", fixture.storage.accessToken)
        assertEquals("new-refresh", fixture.storage.refreshToken)
        assertEquals("new-access", fixture.interceptor.accessToken)
        assertEquals(1, fixture.api.refreshCalls)
    }

    @Test
    fun refreshRejectionClearsTokensAndRequiresLogin() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "stale-access"
        fixture.storage.refreshToken = "revoked-refresh"
        fixture.api.currentUserResults += ApiResult.HttpError(401, "Unauthorized")
        fixture.api.refreshResults += ApiResult.HttpError(401, "Unauthorized")

        fixture.manager.initialize()
        fixture.drain()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.NeedsLogin)
        assertEquals(LoginRequiredReason.SessionRevoked, (state as SessionState.NeedsLogin).reason)
        assertNull(fixture.storage.accessToken)
        assertNull(fixture.storage.refreshToken)
        assertNull(fixture.interceptor.accessToken)
    }

    @Test
    fun invalidRefreshResponseFromAuthenticatorClearsTokensAndRequiresLogin() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.storage.username = testUser.username
        fixture.storage.userId = testUser.id
        fixture.api.currentUserResults += ApiResult.Success(testUser)
        fixture.manager.initialize()

        fixture.authenticator.onSessionInvalidated?.invoke(RefreshInvalidationReason.InvalidRefreshResponse)
        fixture.drain()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.NeedsLogin)
        assertEquals(LoginRequiredReason.SessionRevoked, (state as SessionState.NeedsLogin).reason)
        assertNull(fixture.storage.accessToken)
        assertNull(fixture.storage.refreshToken)
        assertNull(fixture.interceptor.accessToken)
    }

    @Test
    fun temporaryRefreshFailureKeepsHomeAuthenticatedOfflineAndPreservesTokens() = runTest {
        val fixture = Fixture(
            reconnectScope = backgroundScope,
            reconnectBackoffDelaysMillis = listOf(1_000L),
        )
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.storage.username = testUser.username
        fixture.storage.userId = testUser.id
        fixture.api.currentUserResults += ApiResult.Success(testUser)
        fixture.manager.initialize()

        fixture.authenticator.onRefreshTemporarilyUnavailable?.invoke()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.Authenticated)
        state as SessionState.Authenticated
        assertEquals(AuthConnectionHealth.Offline, state.connectionHealth)
        assertEquals(RecoverableFailureReason.RefreshUnavailable, state.offlineReason)
        assertEquals("saved-access", fixture.storage.accessToken)
        assertEquals("saved-refresh", fixture.storage.refreshToken)
        assertEquals("saved-access", fixture.interceptor.accessToken)
        assertTrue(fixture.resetClears.isEmpty())
    }

    @Test
    fun backoffReconnectReturnsAuthenticatedSessionOnlineAfterCurrentUserSuccess() = runTest {
        val fixture = Fixture(
            reconnectScope = backgroundScope,
            reconnectBackoffDelaysMillis = listOf(100L),
        )
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.storage.username = testUser.username
        fixture.storage.userId = testUser.id
        fixture.api.currentUserResults += ApiResult.NetworkError("offline")

        fixture.manager.initialize()
        fixture.api.currentUserResults += ApiResult.Success(testUser.copy(displayName = "Fresh User"))
        advanceTimeBy(100L)
        runCurrent()
        fixture.drain()
        runCurrent()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.Authenticated)
        state as SessionState.Authenticated
        assertEquals(AuthConnectionHealth.Online, state.connectionHealth)
        assertEquals("Fresh User", state.user.displayName)
        assertEquals("saved-access", fixture.storage.accessToken)
        assertEquals("saved-refresh", fixture.storage.refreshToken)
        assertEquals("saved-access", fixture.interceptor.accessToken)
        assertEquals(2, fixture.api.currentUserCalls)
    }

    @Test
    fun networkUnavailablePreservesSavedTokensAndShowsRecoverableState() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.api.currentUserResults += ApiResult.NetworkError("offline")

        fixture.manager.initialize()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.RecoverableFailure)
        assertEquals("saved-access", fixture.storage.accessToken)
        assertEquals("saved-refresh", fixture.storage.refreshToken)
        assertEquals("http://ferrex.local", fixture.storage.serverUrl)
        assertNull(fixture.interceptor.accessToken)
    }

    @Test
    fun playbackSessionInvalidationRequiresLoginWithoutClearingServerOrDevice() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "expired-access"
        fixture.storage.refreshToken = "expired-refresh"
        fixture.storage.username = testUser.username
        fixture.storage.userId = testUser.id
        fixture.storage.userDisplayName = testUser.displayName
        fixture.storage.localDeviceId = "018f5f8d-0000-7000-8000-000000000001"
        fixture.interceptor.setAccessToken("expired-access")

        fixture.manager.invalidateSessionFromPlayback()
        fixture.drain()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.NeedsLogin)
        assertEquals(LoginRequiredReason.SessionRevoked, (state as SessionState.NeedsLogin).reason)
        assertEquals("http://ferrex.local", state.serverUrl)
        assertEquals("http://ferrex.local", fixture.storage.serverUrl)
        assertEquals("018f5f8d-0000-7000-8000-000000000001", fixture.storage.localDeviceId)
        assertNull(fixture.storage.accessToken)
        assertNull(fixture.storage.refreshToken)
        assertNull(fixture.interceptor.accessToken)
        assertTrue(fixture.resetClears.isEmpty())
    }

    @Test
    fun signOutClearsTokensAndPreservesServerUrl() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "access"
        fixture.storage.refreshToken = "refresh"
        fixture.interceptor.setAccessToken("access")

        fixture.manager.signOut()
        fixture.drain()

        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.NeedsLogin)
        assertEquals(LoginRequiredReason.SignedOut, (state as SessionState.NeedsLogin).reason)
        assertEquals("http://ferrex.local", fixture.storage.serverUrl)
        assertNull(fixture.storage.accessToken)
        assertNull(fixture.storage.refreshToken)
        assertNull(fixture.interceptor.accessToken)
    }

    @Test
    fun changeServerOnlyReplacesStoredUrlAfterSuccessfulConnect() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://old.local"
        fixture.storage.accessToken = "access"
        fixture.storage.refreshToken = "refresh"

        fixture.manager.changeServer()
        fixture.drain()
        fixture.api.setupResults += ApiResult.NetworkError("offline")
        val failed = fixture.manager.connectToServer("http://bad.local")

        assertTrue(failed is ConnectResult.Error)
        assertEquals("http://old.local", fixture.storage.serverUrl)
        assertNull(fixture.storage.accessToken)
        assertNull(fixture.storage.refreshToken)

        fixture.api.setupResults += ApiResult.Success(SetupStatus(hasAdmin = true, needsSetup = false))
        val connected = fixture.manager.connectToServer("http://new.local/")

        assertTrue(connected is ConnectResult.Success)
        assertEquals("http://new.local", fixture.storage.serverUrl)
        val state = fixture.manager.sessionState.value
        assertTrue(state is SessionState.NeedsLogin)
        assertEquals(LoginRequiredReason.ChangedServer, (state as SessionState.NeedsLogin).reason)
    }

    @Test
    fun resetConnectionClearsServerTokensInterceptorAndServerScopedCache() = runTest {
        val clearedScopes = mutableListOf<Pair<String, String?>>()
        val fixture = Fixture(resetClears = clearedScopes)
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.userId = "user-1"
        fixture.storage.accessToken = "access"
        fixture.storage.refreshToken = "refresh"
        fixture.storage.localDeviceId = "device-id"
        fixture.interceptor.setAccessToken("access")

        fixture.manager.resetConnection()
        fixture.drain()

        assertTrue(fixture.manager.sessionState.value is SessionState.NoServer)
        assertNull(fixture.storage.serverUrl)
        assertNull(fixture.storage.accessToken)
        assertNull(fixture.storage.refreshToken)
        assertNull(fixture.storage.localDeviceId)
        assertNull(fixture.interceptor.accessToken)
        assertEquals(listOf("http://ferrex.local" to "user-1"), clearedScopes)
    }

    @Test
    fun passwordLoginStoresTokensAfterCurrentUserValidation() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.localDeviceId = "018f5f8d-0000-7000-8000-000000000001"
        fixture.api.loginResults += ApiResult.Success(
            AuthTokens(
                accessToken = "login-access",
                refreshToken = "login-refresh",
                sessionId = "session-1",
                deviceSessionId = "device-session-1",
                userId = "token-user",
                requiresPinSetup = true,
            ),
        )
        fixture.api.currentUserResults += ApiResult.Success(testUser)

        val result = fixture.manager.loginWithPassword(" grayson ", "correct-password")

        assertTrue(result is LoginResult.Success)
        assertTrue((result as LoginResult.Success).requiresPinSetup)
        assertEquals("login-access", fixture.storage.accessToken)
        assertEquals("login-refresh", fixture.storage.refreshToken)
        assertEquals("session-1", fixture.storage.sessionId)
        assertEquals("device-session-1", fixture.storage.deviceSessionId)
        assertEquals(testUser.username, fixture.storage.username)
        assertEquals(testUser.id, fixture.storage.userId)
        assertEquals("login-access", fixture.interceptor.accessToken)
        assertEquals(1, fixture.api.currentUserCalls)
        val loginCall = fixture.api.loginCalls.single()
        assertEquals("grayson", loginCall.username)
        assertEquals("correct-password", loginCall.password)
        assertEquals(false, loginCall.rememberDevice)
    }

    @Test fun ordinaryPasswordLoginPreservesWhitespaceAndValidatesCurrentUser() = runTest {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.localDeviceId = "018f5f8d-0000-7000-8000-000000000001"
        fixture.api.loginResults += ApiResult.Success(AuthTokens("login-access", "login-refresh", userId = testUser.id))
        fixture.api.currentUserResults += ApiResult.Success(testUser)
        assertTrue(fixture.manager.loginWithPassword(testUser.username, "   ") is LoginResult.Success)
        assertEquals("   ", fixture.api.loginCalls.single().password)
        assertEquals(1, fixture.api.currentUserCalls)
        assertEquals(testUser.id, fixture.storage.userId)
        assertEquals(0, fixture.api.refreshCalls)
    }

    private suspend fun rememberFixture(proofMismatch: Boolean = false): Fixture {
        val preferences = TvProofTestPreferences()
        val proofStore = TvAuthorizationProofStore { preferences.instance }
        if (proofMismatch) proofStore.open("10000000-0000-0000-0000-000000000099")
        val f = Fixture(tvProofStore = proofStore)
        f.storage.serverUrl = "http://ferrex.local"
        f.storage.localDeviceId = "018f5f8d-0000-7000-8000-000000000001"
        f.api.currentUserResults += ApiResult.Success(testUser)
        check(f.manager.loginWithPassword(testUser.username, "initial-password") is LoginResult.Success)
        return f
    }

    @Test fun rememberedPhoneRequiresExplicitPasswordAndUsesStableDeviceProof() = runTest {
        val f = rememberFixture()
        val before = f.manager.sessionState.value as SessionState.Authenticated
        f.api.currentUserResults += ApiResult.Success(testUser)
        assertTrue(f.manager.rememberDeviceWithPassword("verify-password", before) is LoginResult.Success)
        val after = f.manager.sessionState.value as SessionState.Authenticated
        assertTrue(before.loginGeneration != after.loginGeneration)
        assertEquals(listOf(false, true), f.api.loginCalls.map { it.rememberDevice })
        assertEquals(f.storage.localDeviceId, f.api.loginCalls.last().deviceInfo.deviceId)
        val public = f.api.rememberedKeys.single()
        assertEquals(32, java.util.Base64.getDecoder().decode(public).size)
        f.api.currentUserResults += ApiResult.Success(testUser)
        assertTrue(f.manager.rememberDeviceWithPassword("verify-password", after) is LoginResult.Success)
        assertEquals(listOf(public, public), f.api.rememberedKeys)
    }

    @Test fun deniedRememberPasswordKeepsExistingSessionAndCanRetry() = runTest {
        val f = rememberFixture()
        val before = f.manager.sessionState.value as SessionState.Authenticated
        f.api.loginResults += ApiResult.HttpError(401, "wrong password")
        assertTrue(f.manager.rememberDeviceWithPassword("wrong", before) is LoginResult.Error)
        assertEquals(before, f.manager.sessionState.value)
        assertEquals("login-access", f.interceptor.accessToken)
        assertEquals(before.loginGeneration, f.storage.loginGeneration)
    }

    @Test fun mismatchedProofOwnerCannotRememberDeviceOrReplaceItsKey() = runTest {
        val f = rememberFixture(proofMismatch = true)
        val before = f.manager.sessionState.value as SessionState.Authenticated
        assertTrue(f.manager.rememberDeviceWithPassword("verify-password", before) is LoginResult.Error)
        assertTrue(f.api.rememberedKeys.isEmpty())
        assertEquals(before, f.manager.sessionState.value)
        assertEquals("login-access", f.interceptor.accessToken)
    }

    @Test fun staleRememberPageCannotDispatchAfterSignOut() = runTest {
        val f = rememberFixture()
        val before = f.manager.sessionState.value as SessionState.Authenticated
        f.manager.signOut(); f.drain()
        assertTrue(f.manager.rememberDeviceWithPassword("verify-password", before) is LoginResult.Error)
        assertTrue(f.api.rememberedKeys.isEmpty())
        assertNull(f.storage.accessToken)
    }

    @Test fun changeServerDuringRememberedLoginFencesReturnedCredentials() = runTest {
        val f = rememberFixture()
        val before = f.manager.sessionState.value as SessionState.Authenticated
        f.api.afterLogin = { f.manager.changeServer() }
        assertTrue(f.manager.rememberDeviceWithPassword("verify-password", before) is LoginResult.Error)
        f.drain()
        assertNull(f.storage.accessToken)
        assertTrue(f.manager.sessionState.value is SessionState.NoServer)
    }

    @Test
    fun passwordLoginRegeneratesBlankLocalDeviceId() = runTest {
        assertPasswordLoginRegeneratesLocalDeviceId("   ")
    }

    @Test
    fun passwordLoginRegeneratesMalformedLocalDeviceId() = runTest {
        assertPasswordLoginRegeneratesLocalDeviceId("device-id")
    }

    private suspend fun assertPasswordLoginRegeneratesLocalDeviceId(initialDeviceId: String) {
        val fixture = Fixture()
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.localDeviceId = initialDeviceId
        fixture.api.loginResults += ApiResult.Success(
            AuthTokens(
                accessToken = "login-access",
                refreshToken = "login-refresh",
                userId = testUser.id,
            ),
        )
        fixture.api.currentUserResults += ApiResult.Success(testUser)

        val result = fixture.manager.loginWithPassword("grayson", "password")

        assertTrue(result is LoginResult.Success)
        val storedDeviceId = fixture.storage.localDeviceId.orEmpty()
        assertEquals(storedDeviceId, UUID.fromString(storedDeviceId).toString())
        assertTrue("Expected a regenerated UUID", storedDeviceId != initialDeviceId.trim())
        assertEquals(storedDeviceId, fixture.api.loginCalls.single().deviceInfo.deviceId)
    }

    @Test
    fun sameUserLogoutLoginCreatesNewSessionFence() = runTest {
        val fixture = Fixture(reconnectScope = backgroundScope)
        fixture.storage.serverUrl = "http://ferrex.local"
        fixture.storage.accessToken = "saved-access"
        fixture.storage.refreshToken = "saved-refresh"
        fixture.api.currentUserResults += ApiResult.Success(testUser)
        fixture.manager.initialize()
        val first = (fixture.manager.sessionState.value as SessionState.Authenticated).sessionKey
        fixture.manager.signOut()
        fixture.drain()
        fixture.api.currentUserResults += ApiResult.Success(testUser)
        fixture.manager.loginWithPassword("grayson", "password")
        val second = (fixture.manager.sessionState.value as SessionState.Authenticated).sessionKey
        org.junit.Assert.assertNotEquals(first, second)
    }

    @Test
    fun loginGenerationSurvivesRefreshAndRotatesOnSameAccountRelogin() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.manager.loginWithPassword("grayson", "password")
        val first = f.storage.loginGeneration
        assertTrue(!first.isNullOrBlank())
        f.api.currentUserResults += ApiResult.HttpError(401, "expired")
        f.api.refreshResults += ApiResult.Success(AuthTokens("refreshed", "refresh-2", userId = testUser.id))
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.manager.initialize()
        assertEquals(first, f.storage.loginGeneration)
        assertEquals(first, (f.manager.sessionState.value as SessionState.Authenticated).loginGeneration)
        f.manager.signOut()
        f.drain()
        assertNull(f.storage.loginGeneration)
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.manager.loginWithPassword("grayson", "password")
        org.junit.Assert.assertNotEquals(first, f.storage.loginGeneration)
    }

    @Test
    fun failedLoginCommitCannotPublishTokensOrAuthenticatedState() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.storage.commitsSucceed = false
        assertTrue(f.manager.loginWithPassword("grayson", "password") is LoginResult.Error)
        assertNull(f.interceptor.accessToken)
        assertNull(f.storage.loginGeneration)
        assertEquals(0, f.api.currentUserCalls)
        assertTrue((f.manager.sessionState.value as SessionState.RecoverableFailure).storageError != null)
    }

    @Test
    fun failedLogoutCommitReportsUncertainDeletionAndRetryClearsBeforeRestoring() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.manager.loginWithPassword("grayson", "password")
        f.storage.commitsSucceed = false
        f.manager.signOut()
        f.drain()
        assertNull(f.interceptor.accessToken)
        assertTrue(f.storage.accessToken != null) // Simulated durable bytes still exist.
        assertTrue((f.manager.sessionState.value as SessionState.RecoverableFailure).storageError != null)
        f.storage.commitsSucceed = true
        f.manager.retryRestoredSession()
        assertNull(f.storage.accessToken)
        assertNull(f.storage.loginGeneration)
        assertTrue(f.manager.sessionState.value is SessionState.NeedsLogin)
        assertEquals(1, f.api.currentUserCalls)
    }

    @Test
    fun failedResetRetryStillClearsConnectionAndDeviceIdentity() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.manager.loginWithPassword("grayson", "password")
        f.storage.commitsSucceed = false
        f.manager.resetConnection()
        f.drain()
        assertNull(f.interceptor.accessToken)
        assertTrue(f.manager.sessionState.value is SessionState.RecoverableFailure)
        f.storage.commitsSucceed = true
        f.manager.retryRestoredSession()
        assertNull(f.storage.serverUrl)
        assertNull(f.storage.localDeviceId)
        assertNull(f.storage.loginGeneration)
        assertTrue(f.manager.sessionState.value is SessionState.NoServer)
        assertEquals(listOf("http://ferrex.local" to testUser.id), f.resetClears)
        assertEquals(1, f.api.currentUserCalls)
    }

    @Test
    fun failedRefreshCommitClosesAccessWithoutClaimingRestorableIdentity() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.storage.accessToken = "old"
        f.storage.refreshToken = "old-refresh"
        f.storage.loginGeneration = "generation"
        f.storage.commitsSucceed = false
        f.api.currentUserResults += ApiResult.HttpError(401, "expired")
        f.api.refreshResults += ApiResult.Success(AuthTokens("new", "new-refresh", userId = testUser.id))
        f.manager.initialize()
        assertNull(f.interceptor.accessToken)
        assertEquals("old", f.storage.accessToken)
        assertEquals("generation", f.storage.loginGeneration)
        assertEquals(1, f.api.currentUserCalls)
        assertTrue((f.manager.sessionState.value as SessionState.RecoverableFailure).storageError != null)
    }

    @Test
    fun delayedLoginCannotRepopulateAfterLogout() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        f.api.afterLogin = {
            started.complete(Unit)
            release.await()
        }
        val login = launch { f.manager.loginWithPassword("grayson", "password") }
        started.await()
        f.manager.signOut()
        f.drain()
        release.complete(Unit)
        login.join()
        assertNull(f.storage.accessToken)
        assertNull(f.storage.loginGeneration)
        assertNull(f.interceptor.accessToken)
        assertEquals(0, f.api.currentUserCalls)
        assertTrue(f.manager.sessionState.value is SessionState.NeedsLogin)
    }

    @Test
    fun delayedCurrentUserCannotRestoreOldAccountAfterServerChange() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.storage.accessToken = "saved"
        f.storage.refreshToken = "refresh"
        f.api.currentUserResults += ApiResult.Success(testUser)
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        f.api.afterCurrentUser = {
            started.complete(Unit)
            release.await()
        }
        val restoring = launch { f.manager.initialize() }
        started.await()
        f.manager.changeServer()
        f.drain()
        release.complete(Unit)
        restoring.join()
        assertNull(f.storage.accessToken)
        assertNull(f.storage.loginGeneration)
        assertNull(f.interceptor.accessToken)
        assertTrue(f.manager.sessionState.value is SessionState.NoServer)
    }

    @Test
    fun oldCurrentUserCompletionCannotOverwriteNewLoginGeneration() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.api.currentUserResults += ApiResult.Success(testUser)
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        f.api.afterCurrentUser = {
            started.complete(Unit)
            release.await()
        }
        val old = launch { f.manager.loginWithPassword("grayson", "password") }
        started.await()
        f.manager.signOut()
        f.drain()
        f.api.afterCurrentUser = {}
        f.api.currentUserResults += ApiResult.Success(testUser)
        f.manager.loginWithPassword("grayson", "password")
        val generation = f.storage.loginGeneration
        val state = f.manager.sessionState.value
        release.complete(Unit)
        old.join()
        assertEquals(generation, f.storage.loginGeneration)
        assertEquals(state, f.manager.sessionState.value)
        assertEquals("login-access", f.interceptor.accessToken)
    }

    @Test
    fun delayedManualRefreshCannotResurrectSignedOutSession() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        f.storage.serverUrl = "http://ferrex.local"
        f.storage.accessToken = "old"
        f.storage.refreshToken = "refresh"
        f.storage.loginGeneration = "generation"
        f.api.currentUserResults += ApiResult.HttpError(401, "expired")
        f.api.refreshResults += ApiResult.Success(AuthTokens("new", "new-refresh", userId = testUser.id))
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        f.api.afterRefresh = {
            started.complete(Unit)
            release.await()
        }
        val restoring = launch { f.manager.initialize() }
        started.await()
        f.manager.signOut()
        f.drain()
        release.complete(Unit)
        restoring.join()
        assertNull(f.storage.accessToken)
        assertNull(f.storage.loginGeneration)
        assertNull(f.interceptor.accessToken)
        assertEquals(1, f.api.currentUserCalls)
        assertTrue(f.manager.sessionState.value is SessionState.NeedsLogin)
    }

    @Test
    fun blockedDiskWriteDoesNotHoldPublicationMonitorAndAcceptedLogoutSurvivesCallerCancellation() = runTest {
        val f = Fixture(reconnectScope = backgroundScope)
        val callerThread = Thread.currentThread()
        f.storage.serverUrl = "http://ferrex.local"
        f.storage.accessToken = "old"
        f.storage.refreshToken = "refresh"
        f.api.currentUserResults += ApiResult.Success(testUser)
        val entered = CompletableDeferred<Unit>()
        val release = java.util.concurrent.CountDownLatch(1)
        val writes = java.util.Collections.synchronizedList(mutableListOf<String?>())
        f.storage.beforeRead = {
            org.junit.Assert.assertNotSame(callerThread, Thread.currentThread())
            org.junit.Assert.assertFalse(Thread.holdsLock(f.interceptor))
        }
        f.storage.beforeCommit = { next ->
            org.junit.Assert.assertNotSame(callerThread, Thread.currentThread())
            org.junit.Assert.assertFalse(Thread.holdsLock(f.interceptor))
            writes += next.accessToken
            if (next.accessToken != null) {
                entered.complete(Unit)
                check(release.await(5, java.util.concurrent.TimeUnit.SECONDS))
            }
        }
        val restore = launch { f.manager.initialize() }
        entered.await()
        val leavingView = launch {
            f.manager.signOut()
            kotlinx.coroutines.awaitCancellation()
        }
        runCurrent()
        assertNull(f.interceptor.accessToken)
        assertTrue(f.manager.sessionState.value is SessionState.Loading)
        leavingView.cancel()
        release.countDown()
        restore.join()
        f.drain()
        assertEquals(listOf("old", null), writes.toList())
        assertNull(f.storage.accessToken)
        assertNull(f.storage.loginGeneration)
        assertTrue(f.manager.sessionState.value is SessionState.NeedsLogin)
        f.durability.close()
    }

    private class Fixture(
        val resetClears: MutableList<Pair<String, String?>> = mutableListOf(),
        reconnectScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
        reconnectBackoffDelaysMillis: List<Long> = AuthReconnectCoordinator.DEFAULT_BACKOFF_DELAYS_MILLIS,
        tvProofStore: TvAuthorizationProofStore? = null,
    ) {
        val api = FakeFerrexApi()
        val storage = InMemoryAuthStorage()
        val durability = AuthDurabilityCoordinator(storage)
        suspend fun drain() { durability.submit({ true }).await() }
        val serverConfig = ServerConfig()
        val interceptor = AuthInterceptor()
        val authenticator = TokenRefreshAuthenticator(serverConfig, interceptor)
        val manager = AuthManager(
            api = api,
            storage = storage,
            durability = durability,
            serverConfig = serverConfig,
            authInterceptor = interceptor,
            tokenRefreshAuthenticator = authenticator,
            deviceName = "Test Android",
            appVersion = "test",
            onResetConnectionCacheClear = { serverUrl, userId -> resetClears += serverUrl to userId },
            reconnectScope = reconnectScope,
            reconnectBackoffDelaysMillis = reconnectBackoffDelaysMillis,
            tvProofStore = tvProofStore,
        )
    }

    private class FakeFerrexApi : FerrexApi {
        val setupResults = ArrayDeque<ApiResult<SetupStatus>>()
        val loginResults = ArrayDeque<ApiResult<AuthTokens>>()
        val refreshResults = ArrayDeque<ApiResult<AuthTokens>>()
        val currentUserResults = ArrayDeque<ApiResult<CurrentUser>>()
        val loginCalls = mutableListOf<PasswordLoginCall>()
        val rememberedKeys = mutableListOf<String>()
        var refreshCalls = 0
        var currentUserCalls = 0
        val currentUserBindings = mutableListOf<AuthRequestBinding>()
        var afterLogin: suspend () -> Unit = {}
        var afterCurrentUser: suspend () -> Unit = {}
        var afterRefresh: suspend () -> Unit = {}

        override suspend fun getSetupStatus(serverUrl: String): ApiResult<SetupStatus> = setupResults.removeFirst()

        override suspend fun knownDeviceUsers(deviceInfo: DeviceInfo): ApiResult<KnownDeviceProfilesResponse> =
            ApiResult.Success(KnownDeviceProfilesResponse())

        override suspend fun devicePasswordLogin(
            username: String,
            password: String,
            deviceInfo: DeviceInfo,
            rememberDevice: Boolean,
            binding: AuthRequestBinding,
        ): ApiResult<AuthTokens> {
            loginCalls += PasswordLoginCall(username, password, deviceInfo, rememberDevice)
            val result = if (loginResults.isEmpty()) {
                ApiResult.Success(
                    AuthTokens(accessToken = "login-access", refreshToken = "login-refresh", userId = testUser.id),
                )
            } else {
                loginResults.removeFirst()
            }
            afterLogin()
            return result
        }

        override suspend fun rememberedDevicePasswordLogin(username: String, password: String, deviceInfo: DeviceInfo,
            publicKey: String, binding: AuthRequestBinding): ApiResult<AuthTokens> {
            rememberedKeys += publicKey
            return devicePasswordLogin(username, password, deviceInfo, true, binding)
        }

        override suspend fun requestPinChallenge(deviceId: String): ApiResult<PinChallengeResponse> =
            ApiResult.NetworkError("not used")

        override suspend fun pinLogin(request: PinLoginRequest): ApiResult<AuthTokens> =
            ApiResult.NetworkError("not used")

        override suspend fun refreshToken(refreshToken: String, binding: AuthRequestBinding): ApiResult<AuthTokens> {
            refreshCalls += 1
            val result = refreshResults.removeFirst()
            afterRefresh()
            return result
        }

        override suspend fun currentUser(binding: AuthRequestBinding): ApiResult<CurrentUser> {
            currentUserCalls += 1
            currentUserBindings += binding
            val result = currentUserResults.removeFirst()
            afterCurrentUser()
            return result
        }
    }

    private data class PasswordLoginCall(
        val username: String,
        val password: String,
        val deviceInfo: DeviceInfo,
        val rememberDevice: Boolean,
    )

    private class InMemoryAuthStorage : AuthStorage {
        override var loginGeneration: String? = null
        var commitsSucceed = true
        var beforeCommit: (AuthSessionRecord) -> Unit = {}
        var beforeRead: () -> Unit = {}
        override fun readSession(): AuthSessionRecord {
            beforeRead()
            return super.readSession()
        }
        override fun commitSession(record: AuthSessionRecord): Boolean {
            beforeCommit(record)
            if (!commitsSucceed) return false
            serverUrl = record.serverUrl
            accessToken = record.accessToken
            refreshToken = record.refreshToken
            username = record.username
            userId = record.userId
            userDisplayName = record.userDisplayName
            userAvatarUrl = record.userAvatarUrl
            sessionId = record.sessionId
            deviceSessionId = record.deviceSessionId
            localDeviceId = record.localDeviceId
            requiresPinSetup = record.requiresPinSetup
            loginGeneration = record.loginGeneration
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
        override var requiresPinSetup: Boolean = false
    }

    private companion object {
        val testUser = CurrentUser(
            id = "018f5f8d-0000-7000-8000-000000000001",
            username = "grayson",
            displayName = "Grayson",
        )
    }
}
