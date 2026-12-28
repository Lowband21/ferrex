package com.ferrex.android.core.auth

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.AuthTokens
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.DeviceInfo
import com.ferrex.android.core.api.DevicePasswordLoginRequest
import com.ferrex.android.core.api.FerrexApi
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.api.messageOrFallback
import com.ferrex.android.core.auth.tv.*
import com.ferrex.android.core.connection.SignedInIdentity
import com.ferrex.android.core.connection.SignedInSession
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.UUID

internal const val STORAGE_MESSAGE = "Sign-in changes could not be saved on this device. Try again to finish signing out. Until that succeeds, restarting the app may restore the previous sign-in."

private val UUID_REGEX = Regex(
    "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
)

internal data class AuthenticatedDeviceIdentity(
    val serverUrl: String, val accountId: String, val loginGeneration: String, val sessionKey: String,
    val serverAuthSessionId: String, val deviceSessionId: String, val clientDeviceId: String,
) { override fun toString() = "AuthenticatedDeviceIdentity(redacted)" }

class AuthManager(
    private val api: FerrexApi,
    storage: AuthStorage,
    private val serverConfig: ServerConfig,
    private val authInterceptor: AuthInterceptor,
    private val tokenRefreshAuthenticator: TokenRefreshAuthenticator,
    private val deviceName: String,
    private val appVersion: String,
    private val onResetConnectionCacheClear: (serverUrl: String, userId: String?) -> Unit = { _, _ -> },
    private val durability: AuthDurabilityCoordinator = AuthDurabilityCoordinator(storage),
    private val commandScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
    private val tvProofStore: TvAuthorizationProofStore? = null,
    /** The session the connection lifecycle bound (D6), if any. */
    private val connected: () -> SignedInSession? = { null },
    /** A login stored its tokens: the connection lifecycle verifies access next (D6 `SignedIn`). */
    private val signedIn: (server: String, identity: SignedInIdentity) -> Unit = { _, _ -> },
    /** The stored credentials are being cleared outside a lifecycle action (D6 `CredentialsCleared`), and why. */
    private val credentialsCleared: (notice: String) -> Unit = {},
) {
    var proposedDeviceName: String = deviceName

    private val _serverAuthSessionId = MutableStateFlow<String?>(null)
    /** Full-session refresh may replace this identity without changing the logical app login. */
    internal val serverAuthSessionId: StateFlow<String?> = _serverAuthSessionId.asStateFlow()

    // The application supplies this process-owned scope. A screen only awaits the
    // command; its disposal cannot cancel accepted authentication work. Attempt
    // revisions still supersede results after sign-out, server change or a new command.

    private suspend fun <T> authCommand(command: suspend (CommandIntent) -> T): T {
        currentCoroutineContext().ensureActive()
        commandScope.coroutineContext.ensureActive()
        val intent = synchronized(lock) { CommandIntent(++commandGeneration, attempt()) }
        return commandScope.async(start = CoroutineStart.UNDISPATCHED) {
            currentCoroutineContext().ensureActive()
            command(intent)
        }.await()
    }

    // This monitor protects only in-memory identity, dispatch binding and publication.
    private val lock get() = authInterceptor
    private var revision = 0L
    private var commandGeneration = 0L
    private var record: AuthSessionRecord? = null
        set(value) {
            field = value
            // Every record publication is under the auth monitor, after its load/durable commit.
            _serverAuthSessionId.value = value?.sessionId
        }
    private var pendingClear = false
        set(value) {
            field = value
            if (!value) storageReported = false
        }
    /** The storage failure of the pending clear was reported; retries of that clear report nothing more. */
    private var storageReported = false
    private var pendingReset = false
    private var tvConnectionGeneration = 0L
    private var tvServerBinding: TvServerBinding? = null
    private data class Attempt(val revision: Long, val server: String)
    private data class CommandIntent(val generation: Long, val acceptedAt: Attempt)
    private fun attempt() = Attempt(revision, serverConfig.identity)
    private fun current(a: Attempt) = a.revision == revision && a.server == serverConfig.identity
    private fun current(intent: CommandIntent) = intent.generation == commandGeneration && current(intent.acceptedAt)

    /** Durable identity for displaying a recent item while the network session is revalidated. */
    internal fun storedPlaybackIdentity(): Triple<String, String, String>? = synchronized(lock) {
        val stored = record ?: return@synchronized null
        if (pendingClear || stored.accessToken.isNullOrBlank()) return@synchronized null
        val server = stored.serverUrl?.let(ServerConfig::identity) ?: return@synchronized null
        val account = stored.userId ?: return@synchronized null
        val generation = stored.loginGeneration ?: return@synchronized null
        Triple(server, account, generation)
    }

    // The identity is a pure function of the session, the stored record and the clear flag, and the
    // remote loop asks for it every 10 ms: it is recomputed only when one of them is a new object.
    private var identitySession: SignedInSession? = null
    private var identityRecord: AuthSessionRecord? = null
    private var identityPendingClear = false
    private var identityKnown = false
    private var identityAnswer: AuthenticatedDeviceIdentity? = null

    /** Factual registered-device identity; a local UUID alone does not establish registration. */
    internal fun authenticatedDeviceIdentity(): AuthenticatedDeviceIdentity? = synchronized(lock) {
        val session = connected()
        val stored = record
        if (identityKnown && identitySession === session && identityRecord === stored && identityPendingClear == pendingClear) {
            return@synchronized identityAnswer
        }
        val answer = deviceIdentity(session, stored)
        identitySession = session; identityRecord = stored; identityPendingClear = pendingClear
        identityAnswer = answer; identityKnown = true
        answer
    }

    private fun deviceIdentity(session: SignedInSession?, stored: AuthSessionRecord?): AuthenticatedDeviceIdentity? {
        session ?: return null
        stored ?: return null
        val login = session.loginGeneration ?: return null
        if (pendingClear || stored.accessToken == null || stored.userId != session.user.id || stored.loginGeneration != login ||
            stored.serverUrl?.let(ServerConfig::identity) != ServerConfig.identity(session.serverUrl) ||
            !canonicalTvUuid(stored.sessionId) || !canonicalTvUuid(stored.deviceSessionId) || !canonicalTvUuid(stored.localDeviceId)) return null
        return AuthenticatedDeviceIdentity(session.serverUrl, session.user.id, login, session.sessionKey,
            stored.sessionId!!, stored.deviceSessionId!!, stored.localDeviceId!!)
    }

    /** Open only this current login's durable possession key; never rotate mismatched material. */
    internal suspend fun enrollmentProof(expected: AuthenticatedDeviceIdentity): TvLocalProofIdentity? {
        if (authenticatedDeviceIdentity() != expected) return null
        val store = tvProofStore ?: return null
        val proof = withContext(Dispatchers.IO) { store.open(expected.clientDeviceId) }
        return proof.takeIf { authenticatedDeviceIdentity() == expected && it.deviceId == expected.clientDeviceId }
    }

    private fun advance(invalidateTv: Boolean = true) {
        revision++
        commandGeneration++
        if (invalidateTv) { tvConnectionGeneration++; tvServerBinding = null }
        authInterceptor.beginAuthOperation(serverConfig.serverUrl)
    }

    /** Capability discovery is bound to this selected unauthenticated connection, never a QR URL. */
    fun tvAuthorizationLocation(): TvServerLocation? = synchronized(lock) {
        val url = com.ferrex.android.core.library.ServerCacheScope.canonicalizeServerUrl(serverConfig.serverUrl)
        if (url.isBlank() || record == null || pendingClear || connected() != null || record?.accessToken != null) null
        else TvServerLocation(url, tvConnectionGeneration)
    }

    fun bindTvAuthorizationServer(location: TvServerLocation, capabilities: TvCapabilities): TvServerBinding? = synchronized(lock) {
        if (tvAuthorizationLocation() != location) return@synchronized null
        if (ServerConfig.expectedServerId(location.origin)?.let { it != capabilities.server_id } == true) return@synchronized null
        val value = runCatching { TvServerBinding(location.origin, capabilities.server_id, location.generation) }.getOrNull()
            ?.takeIf { capabilities.supported(it) } ?: return@synchronized null
        value.also { tvServerBinding = it }
    }

    fun isCurrentTvAuthorization(value: TvServerBinding): Boolean = synchronized(lock) {
        value == tvServerBinding && tvAuthorizationLocation() == TvServerLocation(value.origin, value.generation)
    }
    /** Disposing this root fences an unfinished admission without affecting an accepted session. */
    fun releaseTvAuthorizationServer(value: TvServerBinding) = synchronized(lock) {
        if (tvServerBinding == value) { tvServerBinding = null; tvConnectionGeneration++ }
    }

    /** Creates a key only for a previously unkeyed device, after the normal UUID is durable. */
    suspend fun prepareTvProofIdentity(): TvLocalProofIdentity? = authCommand { intent ->
        val store = tvProofStore ?: return@authCommand null
        if (!load()) return@authCommand null
        val existingProofId = try { withContext(Dispatchers.IO) { store.existingDeviceId() } } catch (_: Exception) { return@authCommand null }
        val captured = synchronized(lock) {
            if (!current(intent) || pendingClear) return@authCommand null
            val id = record!!.localDeviceId ?: existingProofId ?: UUID.randomUUID().toString()
            if (!canonicalTvUuid(id) || existingProofId != null && existingProofId != id) return@authCommand null
            attempt() to id
        }
        if (!persist(captured.first, { old ->
                check(old.localDeviceId == null || old.localDeviceId == captured.second)
                old.copy(localDeviceId = captured.second)
            })) return@authCommand null
        val identity = try { withContext(Dispatchers.IO) { store.open(captured.second) } } catch (_: Exception) { return@authCommand null }
        synchronized(lock) { identity.takeIf { current(captured.first) && record?.localDeviceId == it.deviceId } }
    }

    /** One delivered credential is validated and committed; this never redeems or refreshes it. */
    suspend fun admitTvAuthorization(server: TvServerBinding, delivery: TvCredentialDelivery): TvAdmissionResult = authCommand { intent ->
        if (!load()) return@authCommand TvAdmissionResult.Retryable
        val tokens = delivery.tokens
        if (tokens.accessToken.isBlank() || tokens.refreshToken.isBlank() || tokens.accessToken.length > 65536 ||
            tokens.refreshToken.length > 65536 || tokens.expiresIn <= 0 || !canonicalTvUuid(tokens.userId) ||
            !canonicalTvUuid(tokens.sessionId) || !canonicalTvUuid(tokens.deviceSessionId) || !canonicalTvUuid(delivery.deviceId))
            return@authCommand TvAdmissionResult.Rejected
        val proofOwner = try { withContext(Dispatchers.IO) { tvProofStore?.existingDeviceId() } }
            catch (_: Exception) { return@authCommand TvAdmissionResult.Retryable }
        val a = synchronized(lock) {
            if (!current(intent) || !isCurrentTvAuthorization(server) || pendingClear ||
                record?.localDeviceId != delivery.deviceId || proofOwner != delivery.deviceId) return@authCommand TvAdmissionResult.Rejected
            advance(invalidateTv = false)
            authInterceptor.clearAccessToken()
            attempt()
        }
        val userBinding = synchronized(lock) {
            if (!current(a) || !isCurrentTvAuthorization(server)) return@authCommand TvAdmissionResult.Rejected
            val request = authInterceptor.bindAuthRequest(a.server)
            AuthRequestBinding(request.baseUrl, request.generation, request.epoch, tokens.accessToken, refreshAllowed = false,
                identity = request.identity)
        }
        val user = api.currentUser(userBinding)
        synchronized(lock) {
            if (!current(a) || !isCurrentTvAuthorization(server)) return@authCommand TvAdmissionResult.Rejected
        }
        if (user !is ApiResult.Success) return@authCommand when (user) {
            is ApiResult.NetworkError -> TvAdmissionResult.Retryable
            is ApiResult.HttpError -> if (user.code.isTemporaryHttpError()) TvAdmissionResult.Retryable else TvAdmissionResult.Rejected
            else -> TvAdmissionResult.Rejected
        }
        if (user.data.id != tokens.userId || user.data.username.isBlank()) return@authCommand TvAdmissionResult.Rejected
        val generation = UUID.randomUUID().toString()
        val receipt = synchronized(lock) {
            if (!current(a) || !isCurrentTvAuthorization(server)) return@authCommand TvAdmissionResult.Rejected
            durability.submit(current = { synchronized(lock) { current(a) && isCurrentTvAuthorization(server) } },
                change = { old ->
                    check(old.localDeviceId == delivery.deviceId && old.accessToken == null)
                    old.withoutAuthentication().withTokens(tokens).copy(username = user.data.username, userDisplayName = user.data.displayName,
                        userAvatarUrl = user.data.avatarUrl, loginGeneration = generation)
                }, rollbackIfSuperseded = true,
                completed = { result -> synchronized(lock) {
                    // Acceptance is linearized here, after durable IO but under the authority monitor.
                    // Rejecting a just-committed stale delivery makes the same writer undo it before
                    // its receipt or a queued replacement can proceed.
                    check(result.isFailure || current(a) && isCurrentTvAuthorization(server)) { "TV admission superseded before publication" }
                    if (current(a) && isCurrentTvAuthorization(server)) result.fold(onSuccess = { stored ->
                        record = stored
                        authInterceptor.setAccessToken(stored.accessToken)
                        tvServerBinding = null; tvConnectionGeneration++
                    }, onFailure = {
                        // Keep the current selected TV connection and in-memory delivery retryable.
                        authInterceptor.clearAccessToken()
                    })
                } })
        }
        val committed = receipt.await()
        synchronized(lock) {
            when {
                committed.isSuccess && current(a) && record?.loginGeneration == generation ->
                    SignedInIdentity(user.data, record!!.requiresPinSetup, generation)
                !current(a) -> return@authCommand TvAdmissionResult.Rejected
                else -> return@authCommand TvAdmissionResult.Retryable
            }
        }.let { identity ->
            signedIn(a.server, identity)
            TvAdmissionResult.Accepted
        }
    }

    private fun canonicalTvUuid(value: String?) = value != null && runCatching {
        UUID.fromString(value).let { it.toString() == value && it != UUID(0, 0) }
    }.getOrDefault(false)

    private suspend fun load(): Boolean {
        val a = synchronized(lock) {
            if (record != null) return true
            attempt()
        }
        val loaded = durability.submit(current = { synchronized(lock) { current(a) } }).await()
        return synchronized(lock) {
            if (!current(a)) false else loaded.fold(
                onSuccess = {
                    record = it
                    true
                },
                onFailure = {
                    storageFailed()
                    false
                },
            )
        }
    }

    /** Enqueue under the monitor; disk work and awaiting the receipt are outside it. */
    private suspend fun persist(
        a: Attempt,
        change: (AuthSessionRecord) -> AuthSessionRecord,
        publish: (AuthSessionRecord) -> Unit = {},
    ): Boolean {
        val receipt = synchronized(lock) {
            if (!current(a)) return false
            durability.submit(
                current = { synchronized(lock) { current(a) } },
                change = change,
                completed = { result ->
                    synchronized(lock) {
                        if (current(a)) result.fold(
                            onSuccess = {
                                record = it
                                publish(it)
                            },
                            onFailure = { storageFailed() },
                        )
                    }
                },
            )
        }
        val result = receipt.await()
        return synchronized(lock) { result.isSuccess && current(a) }
    }

    /**
     * `ReadStoredSession` (D6): the stored server and the account of a stored session. A clear that
     * did not reach storage completes first, so a failed sign-out never revives after a restart.
     * The stored token is applied natively; storage that cannot be read throws.
     */
    suspend fun readStoredSession(): Pair<String?, String?> {
        val initial = synchronized(lock) {
            advance()
            authInterceptor.clearAccessToken()
            attempt()
        }
        check(load()) { "Auth storage could not be read" }
        synchronized(lock) { check(current(initial)) { "Superseded" } }
        check(finishPendingClear(initial)) { "Auth storage could not be cleared" }
        return synchronized(lock) {
            check(current(initial)) { "Superseded" }
            val stored = record!!
            val url = stored.serverUrl?.let(ServerConfig::normalize).orEmpty()
            if (url.isBlank()) {
                serverConfig.clear()
                authInterceptor.beginAuthOperation("")
                return@synchronized null to null
            }
            serverConfig.setUrl(url)
            authInterceptor.beginAuthOperation(url)
            val account = stored.userId?.takeIf { it.isNotBlank() && !stored.accessToken.isNullOrBlank() }
            if (account != null) authInterceptor.setAccessToken(stored.accessToken)
            serverConfig.identity to account
        }
    }

    /**
     * A clear that did not reach storage, written now: signing in again is its retry, since the
     * login flow offers no Retry. False while storage still fails.
     */
    suspend fun finishPendingClear(): Boolean {
        if (!load()) return false
        return finishPendingClear(synchronized(lock) { attempt() })
    }

    private suspend fun finishPendingClear(a: Attempt): Boolean {
        val (reset, resetScope) = synchronized(lock) {
            if (!pendingClear) return true
            pendingReset to record!!.let { it.serverUrl to it.userId }
        }
        if (!persist(a, { old ->
                old.withoutAuthentication().let { if (reset) it.copy(serverUrl = null, localDeviceId = null) else it }
            }) {
                pendingClear = false
                pendingReset = false
            }) return false
        if (reset) withContext(Dispatchers.IO) {
            resetScope.first?.let { onResetConnectionCacheClear(it, resetScope.second) }
        }
        return true
    }

    /** `ValidateSession` (D6): the current user, read with the stored token. */
    suspend fun validateSession(): ApiResult<SignedInIdentity> {
        val a = synchronized(lock) { attempt() }
        val user = api.currentUser(binding(a) ?: return ApiResult.NetworkError("Superseded"))
        @Suppress("UNCHECKED_CAST")
        if (user !is ApiResult.Success) return user as ApiResult<Nothing>
        val stored = synchronized(lock) { record?.takeIf { current(a) } } ?: return ApiResult.NetworkError("Superseded")
        // A session of another account is the lifecycle's to refuse; only this account's names are kept.
        if (stored.userId == user.data.id) persist(a, { old ->
            old.copy(username = user.data.username, userDisplayName = user.data.displayName, userAvatarUrl = user.data.avatarUrl)
        })
        return ApiResult.Success(SignedInIdentity(user.data, stored.requiresPinSetup, stored.loginGeneration))
    }

    /**
     * The server picker's choice (D6 `ServerChosen`): stored with no session, with every bound request
     * fenced by a new auth origin. The current address again changes nothing and is an error here.
     */
    suspend fun chooseServer(url: String): ConnectResult {
        if (url.length > 32 * 1024 || url.contains("/__ferrex_connect/"))
            return ConnectResult.Error("Ask the owner for a Ferrex connection link.")
        val normalized = try { ServerConfig.normalize(url).also {
            if (ServerConfig.isDirect(it)) com.ferrex.connectivity.connectionProfile(it)
        } } catch (_: Exception) { return ConnectResult.Error("Enter a valid Ferrex connection link.") }
        if (normalized.isBlank()) return ConnectResult.Error("Enter a server address or Ferrex connection link.")
        return authCommand { intent ->
            // A reset or sign-out storage could not save completes first, so its server is not "already used".
            if (!finishPendingClear()) return@authCommand ConnectResult.Error(STORAGE_MESSAGE)
            val a = synchronized(lock) {
                if (!current(intent)) return@authCommand ConnectResult.Error("Connection request is no longer current.")
                if (record!!.serverUrl?.let(ServerConfig::normalize) == normalized &&
                    serverConfig.serverUrl == normalized && serverConfig.hasRoute)
                    return@authCommand ConnectResult.Error("Ferrex already uses this server.")
                advance()
                authInterceptor.clearAccessToken()
                serverConfig.stopDirect()
                authInterceptor.beginAuthOperation(serverConfig.serverUrl)
                attempt()
            }
            val saved = persist(a, { old ->
                // Address hints can change without granting a new peer access
                // to this account. Only the same UUID/key retains its session.
                val samePin = ServerConfig.isDirect(normalized) &&
                    old.serverUrl?.let(ServerConfig::identity) == ServerConfig.identity(normalized)
                (if (samePin) old else old.withoutAuthentication()).copy(serverUrl = normalized)
            }) { pendingClear = false }
            synchronized(lock) {
                if (!current(a)) ConnectResult.Error("Connection request is no longer current.")
                else if (!saved) ConnectResult.Error(STORAGE_MESSAGE) else {
                    try {
                        serverConfig.setUrl(normalized)
                        authInterceptor.beginAuthOperation(normalized)
                        ConnectResult.Success(serverConfig.identity)
                    } catch (_: Exception) { ConnectResult.Error("Could not start this connection. Choose it again to retry.") }
                }
            }
        }
    }

    suspend fun loginWithPassword(username: String, password: String): LoginResult =
        signIn(username, password, "", false)

    suspend fun signIn(username: String, password: String, code: String, provider: Boolean): LoginResult =
        authCommand { intent -> signInCommand(username, password, intent, null, code.trim(), provider) }

    /** Explicit consent only. A stale approval page cannot remember a different account or server. */
    suspend fun rememberDeviceWithPassword(password: String, expected: SignedInSession,
        code: String = "", provider: Boolean = false): LoginResult =
        authCommand { intent -> signInCommand(expected.user.username, password, intent, expected, code.trim(), provider) }

    private suspend fun signInCommand(username: String, password: String, intent: CommandIntent,
        rememberExpected: SignedInSession?, code: String, provider: Boolean): LoginResult {
        if (provider && code.isEmpty()) return LoginResult.Error("Enter a player code.")
        if (!provider && (username.isBlank() || password.isEmpty())) return LoginResult.Error("Enter a username and password.")
        if (!finishPendingClear()) return LoginResult.Error(STORAGE_MESSAGE)
        val a = synchronized(lock) {
            if (!current(intent)) return LoginResult.Error("Sign-in request is no longer current.")
            if (pendingClear) return LoginResult.Error(STORAGE_MESSAGE)
            if (rememberExpected != null) {
                val active = connected()
                if (active == null || active.serverUrl != rememberExpected.serverUrl || active.user.id != rememberExpected.user.id ||
                    active.loginGeneration == null || active.loginGeneration != rememberExpected.loginGeneration ||
                    active.sessionKey != rememberExpected.sessionKey) return LoginResult.Error("The account or server changed. Open TV sign-in again.")
            }
            val url = record!!.serverUrl?.let(ServerConfig::normalize).orEmpty()
            if (url.isBlank()) return LoginResult.Error("Connect to a Ferrex server before signing in.")
            serverConfig.setUrl(url)
            advance()
            if (rememberExpected == null) {
                authInterceptor.clearAccessToken()
                serverConfig.restartDirect()
                authInterceptor.beginAuthOperation(serverConfig.serverUrl)
            }
            attempt()
        }
        // Reset clears the ordinary connection UUID but deliberately retains the proof key.
        // Consult that retained owner before allocating another device for password fallback.
        val needsDeviceId = synchronized(lock) { record?.localDeviceId?.trim()?.takeIf { UUID_REGEX.matches(it) } == null }
        val retainedProofId = if (needsDeviceId) try {
            withContext(Dispatchers.IO) { tvProofStore?.existingDeviceId() }
        } catch (_: Exception) { return LoginResult.Error(STORAGE_MESSAGE) } else null
        if (!persist(a, { stored ->
                val id = stored.localDeviceId?.trim()?.takeIf { UUID_REGEX.matches(it) }
                    ?.let { UUID.fromString(it).toString() } ?: retainedProofId ?: UUID.randomUUID().toString()
                stored.copy(localDeviceId = id)
            })) return LoginResult.Error(STORAGE_MESSAGE)
        val binding = binding(a) ?: return LoginResult.Error("Sign-in request is no longer current.")
        val device = synchronized(lock) {
            if (!current(a)) return LoginResult.Error("Sign-in request is no longer current.")
            DeviceInfo(deviceId = record!!.localDeviceId!!, deviceName = proposedDeviceName.trim().take(128).ifEmpty { deviceName }, appVersion = appVersion)
        }
        val proof = if (rememberExpected != null) {
            try { withContext(Dispatchers.IO) { tvProofStore?.open(device.deviceId) } }
            catch (_: Exception) { null }
                ?: return LoginResult.Error("This phone’s secure device key could not be opened. Try again.")
        } else null
        if (!synchronized(lock) { current(a) }) return LoginResult.Error("Sign-in request is no longer current.")
        val result = api.deviceLogin(DevicePasswordLoginRequest(
            username = username.trim().takeUnless { provider },
            password = password.takeUnless { provider },
            deviceInfo = device,
            rememberDevice = proof != null,
            devicePublicKey = proof?.signer?.publicKeyBase64,
            deviceKeyAlgorithm = if (proof == null) null else "ed25519",
            twoFactorCode = code.takeIf { !provider && it.isNotEmpty() },
            oidcCode = code.takeIf { provider },
            expectedUserId = if (provider) rememberExpected?.user?.id else null,
        ), binding)
        synchronized(lock) {
            if (!current(a)) return LoginResult.Error("Sign-in request is no longer current.")
            if (result !is ApiResult.Success) {
                val message = if (result is ApiResult.HttpError) when (result.code) {
                    428 -> return LoginResult.Error("Enter your authenticator or recovery code.", requiresCode = !provider)
                    401 -> when {
                        provider -> "The player code was not accepted. Use the same account and get a new code."
                        code.isNotEmpty() -> "Verification failed. Try a new authenticator or recovery code."
                        else -> "The username or password was not accepted."
                    }
                    403 -> "This device is not eligible for authentication on that server."
                    404 -> "That account is not available on this server."
                    else -> result.messageOrFallback("Sign in failed.")
                } else result.messageOrFallback("Sign in failed.")
                return LoginResult.Error(message)
            }
        }
        result as ApiResult.Success
        if (rememberExpected != null && result.data.userId != rememberExpected.user.id) {
            return LoginResult.Error("The server returned a different account. Sign-in was not changed.")
        }
        val generation = UUID.randomUUID().toString()
        if (!persist(a, { it.withoutAuthentication().withTokens(result.data).copy(username = username.trim(), loginGeneration = generation) }) {
                authInterceptor.setAccessToken(it.accessToken)
            }) return LoginResult.Error(STORAGE_MESSAGE)
        val userBinding = binding(a) ?: return LoginResult.Error("Sign-in request is no longer current.")
        val user = api.currentUser(userBinding)
        if (user is ApiResult.Success && (rememberExpected == null || user.data.id == rememberExpected.user.id) &&
            persistValidatedUser(a, user.data)) {
            val stored = synchronized(lock) { record!! }
            signedIn(a.server, SignedInIdentity(user.data, stored.requiresPinSetup, stored.loginGeneration))
            return LoginResult.Success(result.data.requiresPinSetup)
        }
        // The login did not complete: its stored tokens go.
        synchronized(lock) { if (current(a)) enqueueClear(false) }
        return LoginResult.Error(when {
            user is ApiResult.Success && rememberExpected != null -> "The verified account did not match. Sign in again."
            user is ApiResult.Success -> "Sign-in validation did not complete."
            else -> user.messageOrFallback("Sign-in validation failed.")
        })
    }

    /**
     * `ClearSession` (D6): forget the stored tokens and, for a connection reset, the stored server,
     * the device identity and the server's scoped caches. Revocation is immediate; the durable
     * clear completes on the worker, and a failed one completes at the next stored-session read.
     */
    suspend fun clearSession(connection: Boolean) {
        synchronized(lock) { enqueueClear(connection) }.await()
    }

    /** Called under the monitor. */
    private fun enqueueClear(connection: Boolean): kotlinx.coroutines.Deferred<Result<AuthSessionRecord>> {
        advance()
        authInterceptor.clearAccessToken()
        serverConfig.restartDirect()
        authInterceptor.beginAuthOperation(serverConfig.serverUrl)
        pendingClear = true
        pendingReset = connection
        val a = attempt()
        var resetScope: Pair<String, String?>? = null
        return durability.submit(
            current = { synchronized(lock) { current(a) } },
            change = { old ->
                if (connection) resetScope = old.serverUrl?.let { it to old.userId }
                old.withoutAuthentication().let { if (connection) it.copy(serverUrl = null, localDeviceId = null) else it }
            },
            completed = { result ->
                var clearCache = false
                synchronized(lock) {
                    if (current(a)) result.fold(
                        onSuccess = {
                            record = it
                            pendingClear = false
                            pendingReset = false
                            if (connection) {
                                serverConfig.clear()
                                authInterceptor.beginAuthOperation("")
                            }
                            clearCache = connection
                        },
                        onFailure = { storageFailed() },
                    )
                }
                // Existing reset cache operation is also disk work, outside the publication monitor.
                if (clearCache) resetScope?.let { onResetConnectionCacheClear(it.first, it.second) }
            },
        )
    }

    /**
     * A commit failed: the session ends here, and its stored credentials are cleared at the next
     * stored-session read. The lifecycle hears it as `CredentialsCleared` once the native session ended,
     * and the login flow its probe starts says why.
     */
    private fun storageFailed() {
        // One report per clear: the login flow it shows retries the clear, and a retry that fails
        // again must not end the session again and start the next retry.
        val first = !storageReported
        pendingClear = true
        storageReported = true
        advance()
        authInterceptor.clearAccessToken()
        serverConfig.restartDirect()
        authInterceptor.beginAuthOperation(serverConfig.serverUrl)
        if (first) credentialsCleared(STORAGE_MESSAGE)
    }

    private fun binding(a: Attempt): AuthRequestBinding? = synchronized(lock) {
        if (current(a)) runCatching { authInterceptor.bindAuthRequest(a.server) }.getOrNull() else null
    }

    private suspend fun persistValidatedUser(a: Attempt, user: CurrentUser): Boolean = persist(a, { old ->
        old.copy(username = user.username, userId = user.id, userDisplayName = user.displayName,
            userAvatarUrl = user.avatarUrl, loginGeneration = old.loginGeneration ?: UUID.randomUUID().toString())
    }) { stored -> authInterceptor.setAccessToken(stored.accessToken) }

    private fun Int.isTemporaryHttpError(): Boolean = this == 408 || this == 429 || this >= 500

    /** The authenticator refreshes with the stored refresh token and persists what it receives. */
    private fun installTokenRefresh() {
        tokenRefreshAuthenticator.refreshTokenProvider = { synchronized(lock) { record?.refreshToken } }
        tokenRefreshAuthenticator.onTokenRefreshed = { tokens, epoch ->
            val captured = synchronized(lock) {
                if (epoch != authInterceptor.sessionEpoch || pendingClear || record == null) null
                else attempt() to record!!
            }
            if (captured == null) false else {
                val (a, before) = captured
                // Authenticator invokes this only on its OkHttp worker, never under the monitor.
                runBlocking {
                    persist(a, { stored ->
                        check(stored.loginGeneration == before.loginGeneration && stored.refreshToken == before.refreshToken)
                        check(tokens.userId == null || stored.userId == null || tokens.userId == stored.userId)
                        stored.withTokens(tokens)
                    }) { authInterceptor.setRefreshedAccessToken(tokens.accessToken, epoch) }
                }
            }
        }
    }

    init {
        installTokenRefresh()
    }
}

sealed interface ConnectResult {
    data class Success(val serverUrl: String) : ConnectResult
    data class Error(val message: String) : ConnectResult
}

sealed interface LoginResult {
    data class Success(val requiresPinSetup: Boolean) : LoginResult
    data class Error(val message: String, val requiresCode: Boolean = false) : LoginResult
}
