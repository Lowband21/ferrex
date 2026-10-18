package com.ferrex.android.core.auth

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.AuthTokens
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.DeviceInfo
import com.ferrex.android.core.api.FerrexApi
import com.ferrex.android.core.api.RefreshInvalidationReason
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.api.messageOrFallback
import com.ferrex.android.core.auth.tv.*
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

private const val STORAGE_MESSAGE = "Sign-in changes could not be saved on this device. Retry to finish signing out. Until that succeeds, restarting the app may restore the previous sign-in."

private val UUID_REGEX = Regex(
    "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
)

private enum class AuthValidationOutcome {
    Online,
    TemporaryOffline,
    NeedsLogin,
    RecoverableFailure,
}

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
    reconnectScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
    reconnectBackoffDelaysMillis: List<Long> = AuthReconnectCoordinator.DEFAULT_BACKOFF_DELAYS_MILLIS,
    private val tvProofStore: TvAuthorizationProofStore? = null,
) {
    private val _sessionState = MutableStateFlow<SessionState>(SessionState.Loading)
    val sessionState: StateFlow<SessionState> = _sessionState.asStateFlow()
    private val _serverAuthSessionId = MutableStateFlow<String?>(null)
    /** Full-session refresh may replace this identity without changing the logical app login. */
    internal val serverAuthSessionId: StateFlow<String?> = _serverAuthSessionId.asStateFlow()

    // The application supplies this process-owned scope. A screen only awaits the
    // command; its disposal cannot cancel accepted authentication work. Attempt
    // revisions still supersede results after sign-out, server change or a new command.
    private val commandScope = reconnectScope

    private suspend fun <T> authCommand(command: suspend (CommandIntent) -> T): T {
        currentCoroutineContext().ensureActive()
        commandScope.coroutineContext.ensureActive()
        val intent = synchronized(lock) { CommandIntent(++commandGeneration, attempt()) }
        return commandScope.async(start = CoroutineStart.UNDISPATCHED) {
            currentCoroutineContext().ensureActive()
            command(intent)
        }.await()
    }

    private val reconnectCoordinator = AuthReconnectCoordinator(
        scope = reconnectScope,
        backoffDelaysMillis = reconnectBackoffDelaysMillis,
        attemptReconnect = ::attemptReconnect,
    )

    init {
        configureTokenRefreshCallbacks()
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
    private var pendingReset = false
    private var tvConnectionGeneration = 0L
    private var tvServerBinding: TvServerBinding? = null
    private data class Attempt(val revision: Long, val server: String)
    private data class CommandIntent(val generation: Long, val acceptedAt: Attempt)
    private fun attempt() = Attempt(revision, serverConfig.serverUrl)
    private fun current(a: Attempt) = a.revision == revision && a.server == serverConfig.serverUrl
    private fun current(intent: CommandIntent) = intent.generation == commandGeneration && current(intent.acceptedAt)

    /** Factual registered-device identity; a local UUID alone does not establish registration. */
    internal fun authenticatedDeviceIdentity(): AuthenticatedDeviceIdentity? = synchronized(lock) {
        val session = _sessionState.value as? SessionState.Authenticated ?: return@synchronized null
        val stored = record ?: return@synchronized null
        val login = session.loginGeneration ?: return@synchronized null
        if (pendingClear || stored.accessToken == null || stored.userId != session.user.id || stored.loginGeneration != login ||
            stored.serverUrl?.let(ServerConfig::normalize) != ServerConfig.normalize(session.serverUrl) ||
            !canonicalTvUuid(stored.sessionId) || !canonicalTvUuid(stored.deviceSessionId) || !canonicalTvUuid(stored.localDeviceId)) return@synchronized null
        AuthenticatedDeviceIdentity(session.serverUrl, session.user.id, login, session.sessionKey,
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
        if (url.isBlank() || record == null || pendingClear || _sessionState.value is SessionState.Loading ||
            _sessionState.value is SessionState.Authenticated || record?.accessToken != null) null
        else TvServerLocation(url, tvConnectionGeneration)
    }

    fun bindTvAuthorizationServer(location: TvServerLocation, capabilities: TvCapabilities): TvServerBinding? = synchronized(lock) {
        if (tvAuthorizationLocation() != location) return@synchronized null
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
            reconnectCoordinator.cancel()
            authInterceptor.clearAccessToken()
            attempt()
        }
        val userBinding = synchronized(lock) {
            if (!current(a) || !isCurrentTvAuthorization(server)) return@authCommand TvAdmissionResult.Rejected
            val request = authInterceptor.bindAuthRequest(a.server)
            AuthRequestBinding(request.baseUrl, request.generation, request.epoch, tokens.accessToken, refreshAllowed = false)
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
                        _sessionState.value = SessionState.Authenticated(a.server, user.data, stored.requiresPinSetup,
                            sessionKey = authenticatedSessionKey(user.data.id), loginGeneration = stored.loginGeneration)
                        tvServerBinding = null; tvConnectionGeneration++
                        reconnectCoordinator.markOnline()
                    }, onFailure = {
                        // Keep the current selected TV connection and in-memory delivery retryable.
                        authInterceptor.clearAccessToken()
                    })
                } })
        }
        val committed = receipt.await()
        synchronized(lock) {
            val authenticated = _sessionState.value as? SessionState.Authenticated
            when {
                committed.isSuccess && current(a) && authenticated?.loginGeneration == generation -> TvAdmissionResult.Accepted
                !current(a) -> TvAdmissionResult.Rejected
                else -> TvAdmissionResult.Retryable
            }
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

    suspend fun initialize() {
        val initial = synchronized(lock) {
            advance()
            reconnectCoordinator.cancel()
            authInterceptor.clearAccessToken()
            _sessionState.value = SessionState.Loading
            attempt()
        }
        if (!load()) return
        val needsClear = synchronized(lock) {
            if (!current(initial)) return
            pendingClear
        }
        if (needsClear) {
            val a = initial
            val reset = synchronized(lock) { pendingReset }
            val resetScope = synchronized(lock) { record!!.let { it.serverUrl to it.userId } }
            if (!persist(a, { old ->
                    old.withoutAuthentication().let {
                        if (reset) it.copy(serverUrl = null, localDeviceId = null) else it
                    }
                }) {
                    pendingClear = false
                    pendingReset = false
                }) return
            if (reset) withContext(Dispatchers.IO) {
                resetScope.first?.let { onResetConnectionCacheClear(it, resetScope.second) }
            }
        }
        val a = synchronized(lock) {
            if (!current(initial)) return
            val url = record!!.serverUrl?.let(ServerConfig::normalize).orEmpty()
            if (url.isBlank()) {
                serverConfig.clear()
                authInterceptor.beginAuthOperation("")
                _sessionState.value = SessionState.NoServer()
                return
            }
            serverConfig.setUrl(url)
            authInterceptor.beginAuthOperation(url)
            attempt()
        }
        validateSavedSession(a, true)
    }

    suspend fun retryRestoredSession() {
        val retry = synchronized(lock) {
            val state = _sessionState.value
            state is SessionState.Authenticated && state.connectionHealth != AuthConnectionHealth.Online
        }
        if (retry) retryAuthenticatedConnection() else initialize()
    }

    fun retryAuthenticatedConnection() = synchronized(lock) {
        val state = _sessionState.value
        if (state is SessionState.Authenticated && state.connectionHealth != AuthConnectionHealth.Online) {
            reconnectCoordinator.retryNow()
        }
    }

    fun notifyConnectivityAvailable() = synchronized(lock) {
        val state = _sessionState.value
        if (state is SessionState.Authenticated && state.connectionHealth != AuthConnectionHealth.Online) {
            reconnectCoordinator.notifyConnectivityAvailable()
        }
    }

    suspend fun connectToServer(url: String): ConnectResult {
        if (ServerConfig.normalize(url).isBlank()) return ConnectResult.Error("Enter a Ferrex server URL.")
        return authCommand { intent -> connectCommand(url, intent) }
    }

    private suspend fun connectCommand(url: String, intent: CommandIntent): ConnectResult {
        val normalized = ServerConfig.normalize(url)
        if (normalized.isBlank()) return ConnectResult.Error("Enter a Ferrex server URL.")
        if (!load()) return ConnectResult.Error(STORAGE_MESSAGE)
        val a = synchronized(lock) {
            if (!current(intent)) return ConnectResult.Error("Connection request is no longer current.")
            advance()
            attempt()
        }
        val result = api.getSetupStatus(normalized)
        if (result !is ApiResult.Success) return synchronized(lock) {
            if (!current(a)) return@synchronized ConnectResult.Error("Connection request is no longer current.")
            val previous = record!!.serverUrl
            val state = _sessionState.value
            _sessionState.value = when {
                state is SessionState.NoServer -> state.copy(previousServerUrl = state.previousServerUrl ?: previous ?: normalized)
                previous.isNullOrBlank() -> SessionState.NoServer(previousServerUrl = normalized)
                else -> SessionState.RecoverableFailure(previous, RecoverableFailureReason.ServerUnreachable)
            }
            ConnectResult.Error(result.messageOrFallback("Could not reach that Ferrex server."))
        }
        synchronized(lock) {
            if (!current(a)) return ConnectResult.Error("Connection request is no longer current.")
            authInterceptor.clearAccessToken()
            _sessionState.value = SessionState.Loading
        }
        val previous = synchronized(lock) { record!!.serverUrl }
        val saved = persist(a, { it.withoutAuthentication().copy(serverUrl = normalized) }) {
            pendingClear = false
            val reason = when {
                result.data.needsSetup -> LoginRequiredReason.SetupRequired
                !result.data.hasAdmin -> LoginRequiredReason.RegistrationClosed
                previous != null && ServerConfig.normalize(previous) != normalized -> LoginRequiredReason.ChangedServer
                else -> LoginRequiredReason.NoSavedSession
            }
            _sessionState.value = SessionState.NeedsLogin(normalized, reason, result.data)
        }
        return synchronized(lock) {
            if (!current(a)) ConnectResult.Error("Connection request is no longer current.")
            else if (!saved) ConnectResult.Error(STORAGE_MESSAGE) else {
                serverConfig.setUrl(normalized)
                authInterceptor.beginAuthOperation(normalized)
                ConnectResult.Success(result.data)
            }
        }
    }

    suspend fun loginWithPassword(username: String, password: String): LoginResult {
        if (username.isBlank() || password.isEmpty()) return LoginResult.Error("Enter a username and password.")
        return authCommand { intent -> passwordLoginCommand(username, password, intent) }
    }

    /** Explicit consent only; a stale approval page cannot remember a different account or server. */
    suspend fun rememberDeviceWithPassword(password: String, expected: SessionState.Authenticated): LoginResult {
        if (password.isBlank()) return LoginResult.Error("Enter your password.")
        return authCommand { intent -> passwordLoginCommand(expected.user.username, password, intent, expected) }
    }

    private suspend fun passwordLoginCommand(username: String, password: String, intent: CommandIntent,
        rememberExpected: SessionState.Authenticated? = null): LoginResult {
        if (username.isBlank() || password.isEmpty()) return LoginResult.Error("Enter a username and password.")
        if (!load()) return LoginResult.Error(STORAGE_MESSAGE)
        val a = synchronized(lock) {
            if (!current(intent)) return LoginResult.Error("Sign-in request is no longer current.")
            if (pendingClear) return LoginResult.Error(STORAGE_MESSAGE)
            if (rememberExpected != null) {
                val active = _sessionState.value as? SessionState.Authenticated
                if (active == null || active.serverUrl != rememberExpected.serverUrl || active.user.id != rememberExpected.user.id ||
                    active.loginGeneration == null || active.loginGeneration != rememberExpected.loginGeneration ||
                    active.sessionKey != rememberExpected.sessionKey) return LoginResult.Error("The account or server changed. Open TV sign-in again.")
            }
            val url = record!!.serverUrl?.let(ServerConfig::normalize).orEmpty()
            if (url.isBlank()) return LoginResult.Error("Connect to a Ferrex server before signing in.")
            serverConfig.setUrl(url)
            advance()
            reconnectCoordinator.cancel()
            if (rememberExpected == null) {
                authInterceptor.clearAccessToken()
                _sessionState.value = SessionState.NeedsLogin(url)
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
            DeviceInfo(deviceId = record!!.localDeviceId!!, deviceName = deviceName, appVersion = appVersion)
        }
        val proof = if (rememberExpected != null) {
            try { withContext(Dispatchers.IO) { tvProofStore?.open(device.deviceId) } }
            catch (_: Exception) { null }
                ?: return LoginResult.Error("This phone’s secure device key could not be opened. Try again.")
        } else null
        if (!synchronized(lock) { current(a) }) return LoginResult.Error("Sign-in request is no longer current.")
        val result = if (proof != null) api.rememberedDevicePasswordLogin(username.trim(), password, device,
            proof.signer.publicKeyBase64, binding)
        else api.devicePasswordLogin(username.trim(), password, device, false, binding)
        synchronized(lock) {
            if (!current(a)) return LoginResult.Error("Sign-in request is no longer current.")
            if (result !is ApiResult.Success) {
                val message = if (result is ApiResult.HttpError) when (result.code) {
                    401 -> "The username or password was not accepted."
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
        if (user is ApiResult.Success) {
            if (rememberExpected != null && user.data.id != rememberExpected.user.id) {
                synchronized(lock) { if (current(a)) invalidateLocalSession(LoginRequiredReason.SessionRevoked) }
                return LoginResult.Error("The verified account did not match. Sign in again.")
            }
            return if (persistValidatedUser(a, user.data, true)) LoginResult.Success(result.data.requiresPinSetup)
            else LoginResult.Error("Sign-in validation did not complete.")
        }
        synchronized(lock) {
            if (current(a)) {
                if (user is ApiResult.HttpError && user.code in listOf(401, 403)) invalidateLocalSession(LoginRequiredReason.SessionExpired)
                else recoverable(a.server, RecoverableFailureReason.ValidationUnavailable)
            }
        }
        return LoginResult.Error(user.messageOrFallback("Sign-in validation failed."))
    }

    fun signOut() = synchronized(lock) { invalidateLocalSession(LoginRequiredReason.SignedOut) }

    fun changeServer() = synchronized(lock) {
        enqueueClear(false) { stored ->
            _sessionState.value = SessionState.NoServer(NoServerReason.ChangeServer, stored.serverUrl)
        }
    }

    fun resetConnection() = synchronized(lock) {
        enqueueClear(true) { _ ->
            serverConfig.clear()
            authInterceptor.beginAuthOperation("")
            _sessionState.value = SessionState.NoServer(NoServerReason.ResetConnection)
        }
    }

    fun invalidateSessionFromPlayback() = synchronized(lock) { invalidateLocalSession(LoginRequiredReason.SessionRevoked) }

    /** Called under the monitor. Revocation is immediate; durability completes on the worker. */
    private fun enqueueClear(connection: Boolean, publish: (AuthSessionRecord) -> Unit) {
        advance()
        reconnectCoordinator.cancel()
        authInterceptor.clearAccessToken()
        pendingClear = true
        pendingReset = connection
        _sessionState.value = SessionState.Loading
        val a = attempt()
        var resetScope: Pair<String, String?>? = null
        durability.submit(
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
                            publish(it)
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

    private fun storageFailed() {
        pendingClear = true
        advance()
        reconnectCoordinator.cancel()
        authInterceptor.clearAccessToken()
        _sessionState.value = SessionState.RecoverableFailure(
            serverConfig.serverUrl.ifBlank { record?.serverUrl.orEmpty() },
            RecoverableFailureReason.ValidationUnavailable,
            storageError = STORAGE_MESSAGE,
        )
    }

    private fun binding(a: Attempt): AuthRequestBinding? = synchronized(lock) {
        if (current(a)) authInterceptor.bindAuthRequest(a.server) else null
    }

    private suspend fun validateSavedSession(a: Attempt, scheduleReconnect: Boolean): AuthValidationOutcome {
        synchronized(lock) {
            if (!current(a)) return AuthValidationOutcome.NeedsLogin
            if (record!!.accessToken.isNullOrBlank()) {
                authInterceptor.clearAccessToken()
                _sessionState.value = SessionState.NeedsLogin(a.server)
                return AuthValidationOutcome.NeedsLogin
            }
            authInterceptor.setAccessToken(record!!.accessToken)
        }
        val result = api.currentUser(binding(a) ?: return AuthValidationOutcome.NeedsLogin)
        val refresh = synchronized(lock) {
            if (!current(a)) return AuthValidationOutcome.NeedsLogin
            result is ApiResult.HttpError && result.code in listOf(401, 403)
        }
        return if (refresh) refreshAndValidate(a, scheduleReconnect) else applyValidation(a, result, scheduleReconnect)
    }

    private suspend fun refreshAndValidate(a: Attempt, scheduleReconnect: Boolean): AuthValidationOutcome {
        val captured = synchronized(lock) {
            if (!current(a)) return AuthValidationOutcome.NeedsLogin
            record!!
        }
        val token = captured.refreshToken
        if (token.isNullOrBlank()) {
            synchronized(lock) { if (current(a)) invalidateLocalSession(LoginRequiredReason.SessionExpired) }
            return AuthValidationOutcome.NeedsLogin
        }
        val result = api.refreshToken(token, binding(a) ?: return AuthValidationOutcome.NeedsLogin)
        synchronized(lock) {
            if (!current(a)) return AuthValidationOutcome.NeedsLogin
            if (result !is ApiResult.Success) {
                if (result is ApiResult.NetworkError || result is ApiResult.HttpError && result.code.isTemporaryHttpError())
                    return authenticatedOfflineOrRecoverable(a.server, RecoverableFailureReason.RefreshUnavailable, scheduleReconnect)
                if (result is ApiResult.HttpError && result.code !in listOf(401, 403)) {
                    recoverable(a.server, RecoverableFailureReason.RefreshUnavailable)
                    return AuthValidationOutcome.RecoverableFailure
                }
                invalidateLocalSession(if (result is ApiResult.HttpError) LoginRequiredReason.SessionRevoked else LoginRequiredReason.RefreshFailed)
                return AuthValidationOutcome.NeedsLogin
            }
            if (result.data.userId != null && captured.userId != null && result.data.userId != captured.userId) {
                invalidateLocalSession(LoginRequiredReason.SessionRevoked)
                return AuthValidationOutcome.NeedsLogin
            }
        }
        result as ApiResult.Success
        if (!persist(a, {
                check(it.refreshToken == captured.refreshToken && it.loginGeneration == captured.loginGeneration)
                it.withTokens(result.data)
            }) { authInterceptor.setAccessToken(it.accessToken) }) return AuthValidationOutcome.RecoverableFailure
        val user = api.currentUser(binding(a) ?: return AuthValidationOutcome.NeedsLogin)
        return applyValidation(a, user, scheduleReconnect, RecoverableFailureReason.ValidationUnavailable)
    }

    private suspend fun applyValidation(
        a: Attempt,
        result: ApiResult<CurrentUser>,
        scheduleReconnect: Boolean,
        networkReason: RecoverableFailureReason = RecoverableFailureReason.ServerUnreachable,
    ): AuthValidationOutcome {
        if (result is ApiResult.Success) return if (persistValidatedUser(a, result.data)) AuthValidationOutcome.Online else AuthValidationOutcome.RecoverableFailure
        return synchronized(lock) {
            if (!current(a)) return@synchronized AuthValidationOutcome.NeedsLogin
            when (result) {
                is ApiResult.NetworkError -> authenticatedOfflineOrRecoverable(a.server, networkReason, scheduleReconnect)
                is ApiResult.HttpError -> when {
                    result.code in listOf(401, 403) -> {
                        invalidateLocalSession(LoginRequiredReason.SessionRevoked)
                        AuthValidationOutcome.NeedsLogin
                    }
                    result.code.isTemporaryHttpError() -> authenticatedOfflineOrRecoverable(a.server, RecoverableFailureReason.ValidationUnavailable, scheduleReconnect)
                    else -> {
                        recoverable(a.server, RecoverableFailureReason.ValidationUnavailable)
                        AuthValidationOutcome.RecoverableFailure
                    }
                }
                else -> {
                    recoverable(a.server, RecoverableFailureReason.InvalidServerResponse)
                    AuthValidationOutcome.RecoverableFailure
                }
            }
        }
    }

    private suspend fun attemptReconnect(trigger: AuthReconnectTrigger): AuthReconnectResult {
        val a = synchronized(lock) {
            val state = _sessionState.value as? SessionState.Authenticated ?: return AuthReconnectResult.Terminal
            markAuthenticatedProbing(state.serverUrl, state.offlineReason ?: RecoverableFailureReason.ServerUnreachable)
            attempt()
        }
        return when (validateSavedSession(a, false)) {
            AuthValidationOutcome.Online -> AuthReconnectResult.Online
            AuthValidationOutcome.TemporaryOffline -> AuthReconnectResult.TemporaryOffline
            else -> AuthReconnectResult.Terminal
        }
    }

    private fun authenticatedOfflineOrRecoverable(
        serverUrl: String,
        reason: RecoverableFailureReason,
        scheduleReconnect: Boolean,
    ): AuthValidationOutcome = if (markAuthenticatedOffline(serverUrl, reason, scheduleReconnect)) {
        AuthValidationOutcome.TemporaryOffline
    } else {
        recoverable(serverUrl, reason)
        AuthValidationOutcome.RecoverableFailure
    }

    private fun markAuthenticatedOffline(
        serverUrl: String,
        reason: RecoverableFailureReason,
        scheduleReconnect: Boolean,
    ): Boolean {
        val normalizedServerUrl = ServerConfig.normalize(serverUrl)
        if (normalizedServerUrl.isBlank()) return false
        val user = (_sessionState.value as? SessionState.Authenticated)?.user ?: cachedCurrentUser() ?: return false

        serverConfig.setUrl(normalizedServerUrl)
        authInterceptor.setAccessToken(record!!.accessToken)
        _sessionState.value = SessionState.Authenticated(
            serverUrl = normalizedServerUrl,
            user = user,
            requiresPinSetup = record!!.requiresPinSetup,
            sessionKey = authenticatedSessionKey(user.id),
            loginGeneration = record!!.loginGeneration,
            connectionHealth = AuthConnectionHealth.Offline,
            offlineReason = reason,
        )
        if (scheduleReconnect) {
            reconnectCoordinator.scheduleBackoffRetry()
        }
        return true
    }

    private fun markAuthenticatedProbing(serverUrl: String, reason: RecoverableFailureReason): Boolean {
        val normalizedServerUrl = ServerConfig.normalize(serverUrl)
        if (normalizedServerUrl.isBlank()) return false
        val user = (_sessionState.value as? SessionState.Authenticated)?.user ?: cachedCurrentUser() ?: return false

        serverConfig.setUrl(normalizedServerUrl)
        authInterceptor.setAccessToken(record!!.accessToken)
        _sessionState.value = SessionState.Authenticated(
            serverUrl = normalizedServerUrl,
            user = user,
            requiresPinSetup = record!!.requiresPinSetup,
            sessionKey = authenticatedSessionKey(user.id),
            loginGeneration = record!!.loginGeneration,
            connectionHealth = AuthConnectionHealth.Probing,
            offlineReason = reason,
        )
        return true
    }

    private fun markAuthenticatedOnlineAfterTokenRefresh() {
        val serverUrl = record!!.serverUrl?.let(ServerConfig::normalize).orEmpty()
        if (serverUrl.isBlank()) return
        val user = (_sessionState.value as? SessionState.Authenticated)?.user ?: cachedCurrentUser() ?: return

        serverConfig.setUrl(serverUrl)
        _sessionState.value = SessionState.Authenticated(
            serverUrl = serverUrl,
            user = user,
            requiresPinSetup = record!!.requiresPinSetup,
            sessionKey = authenticatedSessionKey(user.id),
            loginGeneration = record!!.loginGeneration,
            connectionHealth = AuthConnectionHealth.Online,
        )
        reconnectCoordinator.markOnline()
    }

    private fun markRefreshTemporarilyUnavailable() {
        val serverUrl = record!!.serverUrl?.let(ServerConfig::normalize).orEmpty()
        if (serverUrl.isBlank()) {
            invalidateLocalSession(LoginRequiredReason.RefreshFailed)
            return
        }
        if (!markAuthenticatedOffline(
                serverUrl = serverUrl,
                reason = RecoverableFailureReason.RefreshUnavailable,
                scheduleReconnect = true,
            )
        ) {
            recoverable(serverUrl, RecoverableFailureReason.RefreshUnavailable)
        }
    }

    private fun authenticatedSessionKey(userId: String): String =
        (_sessionState.value as? SessionState.Authenticated)
            ?.takeIf { it.user.id == userId && it.serverUrl == serverConfig.requireUrl() && it.loginGeneration == record!!.loginGeneration }
            ?.sessionKey ?: UUID.randomUUID().toString()

    private suspend fun persistValidatedUser(a: Attempt, user: CurrentUser, newLogin: Boolean = false): Boolean {
        synchronized(lock) {
            if (!current(a)) return false
            if (!newLogin && record!!.userId != null && record!!.userId != user.id) {
                invalidateLocalSession(LoginRequiredReason.SessionRevoked)
                return false
            }
        }
        return persist(a, { old ->
            old.copy(username = user.username, userId = user.id, userDisplayName = user.displayName,
                userAvatarUrl = user.avatarUrl, loginGeneration = old.loginGeneration ?: UUID.randomUUID().toString())
        }) { stored ->
            authInterceptor.setAccessToken(stored.accessToken)
            _sessionState.value = SessionState.Authenticated(a.server, user, stored.requiresPinSetup,
                sessionKey = authenticatedSessionKey(user.id), loginGeneration = stored.loginGeneration)
            reconnectCoordinator.markOnline()
        }
    }

    private fun invalidateLocalSession(reason: LoginRequiredReason) {
        enqueueClear(false) { stored ->
            val server = stored.serverUrl?.let(ServerConfig::normalize).orEmpty()
            if (server.isBlank()) {
                serverConfig.clear()
                authInterceptor.beginAuthOperation("")
                _sessionState.value = SessionState.NoServer()
            } else {
                serverConfig.setUrl(server)
                _sessionState.value = SessionState.NeedsLogin(server, reason)
            }
        }
    }

    private fun recoverable(serverUrl: String, reason: RecoverableFailureReason) {
        reconnectCoordinator.cancel()
        authInterceptor.clearAccessToken()
        serverConfig.setUrl(serverUrl)
        _sessionState.value = SessionState.RecoverableFailure(serverUrl, reason)
    }

    private fun cachedCurrentUser(): CurrentUser? {
        val stored = record ?: return null
        val userId = stored.userId?.takeIf { it.isNotBlank() } ?: return null
        val username = stored.username?.takeIf { it.isNotBlank() } ?: return null
        return CurrentUser(userId, username, stored.userDisplayName, stored.userAvatarUrl)
    }

    private fun Int.isTemporaryHttpError(): Boolean = this == 408 || this == 429 || this >= 500

    private fun configureTokenRefreshCallbacks() {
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
                    }) {
                        if (authInterceptor.setRefreshedAccessToken(tokens.accessToken, epoch)) markAuthenticatedOnlineAfterTokenRefresh()
                    }
                }
            }
        }
        tokenRefreshAuthenticator.onRefreshTemporarilyUnavailable = {
            synchronized(lock) { if (record != null && !pendingClear) markRefreshTemporarilyUnavailable() }
        }
        tokenRefreshAuthenticator.onSessionInvalidated = { reason ->
            synchronized(lock) {
                if (reason == RefreshInvalidationReason.RefreshFailed && record != null && !pendingClear) markRefreshTemporarilyUnavailable()
                else invalidateLocalSession(LoginRequiredReason.SessionRevoked)
            }
        }
    }
}

sealed interface ConnectResult {
    data class Success(val setupStatus: com.ferrex.android.core.api.SetupStatus) : ConnectResult
    data class Error(val message: String) : ConnectResult
}

sealed interface LoginResult {
    data class Success(val requiresPinSetup: Boolean) : LoginResult
    data class Error(val message: String) : LoginResult
}
