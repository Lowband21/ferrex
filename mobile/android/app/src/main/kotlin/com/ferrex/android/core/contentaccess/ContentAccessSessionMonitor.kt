package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.diagnostics.BootstrapDiagnostics
import com.ferrex.android.core.diagnostics.BootstrapDiagnostics.MonitorOutcome
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import okhttp3.CacheControl
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.IOException
import java.security.SecureRandom
import java.util.concurrent.TimeUnit

@Serializable
private data class VerificationEnvelope(val status: String, val data: ContentAccessSnapshot? = null,
                                        val lease: ContentAccessLeaseWire? = null)

/** Authenticated verification; I/O failure retains only the existing, unrenewed deadline. */
class ContentAccessSessionMonitor private constructor(
    private val authManager: AuthManager,
    private val authInterceptor: AuthInterceptor,
    httpClient: OkHttpClient,
    private val onRevoked: (ServerCacheScope?) -> Unit,
    private val clock: ContentAccessClock,
) {
    constructor(authManager: AuthManager, authInterceptor: AuthInterceptor, httpClient: OkHttpClient,
                onRevoked: (ServerCacheScope?) -> Unit) :
        this(authManager, authInterceptor, httpClient, onRevoked, AndroidContentAccessClock)

    internal constructor(authManager: AuthManager, authInterceptor: AuthInterceptor, httpClient: OkHttpClient,
                         clock: ContentAccessClock, onRevoked: (ServerCacheScope?) -> Unit) :
        this(authManager, authInterceptor, httpClient, onRevoked, clock)

    private val json = Json { ignoreUnknownKeys = true }
    private val client = httpClient.newBuilder().cache(null).followRedirects(false).followSslRedirects(false)
        .retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS).build()
    private val random = SecureRandom()
    private val wake = Channel<Unit>(Channel.CONFLATED)

    /** Called synchronously at application Activity resume, before waiting for uptime timers. */
    fun onForeground() {
        val state = ContentAccessAuthority.state.value
        val oldScope = ServerCacheScope.fromOrNull(state.serverUrl, state.userId)
        if (ContentAccessAuthority.expire()) onRevoked(oldScope)
        wake.trySend(Unit)
    }

    fun start(scope: CoroutineScope) = scope.launch {
        combine(authManager.sessionState, authInterceptor.credentialRevision) { session, _ -> session }
            .collectLatest { session ->
                val previous = ContentAccessAuthority.state.value
                val previousScope = ServerCacheScope.fromOrNull(previous.serverUrl, previous.userId)
                val authenticated = session as? SessionState.Authenticated
                if (ContentAccessAuthority.beginSession(authenticated?.serverUrl, authenticated?.user?.id,
                        authenticated?.sessionKey, authenticated?.loginGeneration)) onRevoked(previousScope)
                if (authenticated == null) return@collectLatest
                coroutineScope {
                    launch {
                        while (isActive) {
                            val current = ContentAccessAuthority.state.value
                            val oldScope = ServerCacheScope.fromOrNull(current.serverUrl, current.userId)
                            if (ContentAccessAuthority.expire()) onRevoked(oldScope)
                            delay(if (current.snapshot == null) 1000L else current.remainingValidityMillis().coerceIn(1L, 1000L))
                        }
                    }
                    while (isActive) {
                        verify(authenticated)
                        withTimeoutOrNull(30_000L) { wake.receive() }
                    }
                }
            }
    }

    internal suspend fun verify(session: SessionState.Authenticated) {
        val diagnostic = BootstrapDiagnostics.monitorProbe()
        val credential = authInterceptor.contentAccessCredential()
        val authEpoch = credential.epoch
        val credentialRevision = credential.revision
        val (state, sequence) = ContentAccessAuthority.beginVerification()
        val identity = ContentAccessSessionIdentity(ServerCacheScope.canonicalizeServerUrl(session.serverUrl),
            session.user.id, session.sessionKey, session.loginGeneration)
        // These reads never acquire AuthInterceptor's synchronized monitor.
        fun sessionCurrent(): Boolean {
            val active = authManager.sessionState.value as? SessionState.Authenticated ?: return false
            return active.serverUrl == session.serverUrl && active.user.id == session.user.id &&
                active.sessionKey == session.sessionKey && active.loginGeneration == session.loginGeneration &&
                authInterceptor.sessionEpoch == authEpoch && authInterceptor.credentialRevision.value == credentialRevision
        }
        fun requestCurrent() = sessionCurrent() && ContentAccessAuthority.verificationCurrent(state.epoch, sequence)
        if (!requestCurrent()) return
        val token = credential.bearer ?: run {
            diagnostic?.emit(MonitorOutcome.NoTokenRevoke)
            return revoke(state.epoch, sequence, ::sessionCurrent)
        }
        val bytes = ByteArray(16).also(random::nextBytes)
        val nonce = bytes.joinToString("") { (it.toInt() and 255).toString(16).padStart(2, '0') }
        val result = withContext(Dispatchers.IO) {
            runCatching {
                val request = Request.Builder().url("${session.serverUrl.trimEnd('/')}/api/v1/users/me/content-access")
                    .header("Authorization", "Bearer $token")
                    .header("X-Ferrex-Content-Lease", "2")
                    .header("X-Ferrex-Verification-Nonce", nonce)
                    .cacheControl(CacheControl.Builder().noCache().noStore().build()).get().build()
                val receipt = VerificationRequestReceipt(nonce, clock.elapsedRealtimeNanos(), identity,
                    state.v2Established, ::requestCurrent, ::sessionCurrent)
                client.newCall(request).execute().use { response ->
                    diagnostic?.httpSuccess = BootstrapDiagnostics.flag(response.isSuccessful && response.cacheResponse == null)
                    if (response.code in 500..599) throw IOException("Content access verification temporarily unavailable")
                    if (!response.isSuccessful || response.cacheResponse != null) return@use null
                    diagnostic?.envelopeDecoded = BootstrapDiagnostics.Flag.No
                    val element = json.parseToJsonElement(response.body?.string().orEmpty())
                    val envelope = json.decodeFromJsonElement<VerificationEnvelope>(element)
                    diagnostic?.envelopeDecoded = BootstrapDiagnostics.Flag.Yes
                    diagnostic?.snapshotPresent = BootstrapDiagnostics.flag(envelope.data != null)
                    diagnostic?.envelopeSuccess = BootstrapDiagnostics.flag(envelope.status == "success")
                    diagnostic?.accountMatches = BootstrapDiagnostics.flag(envelope.data?.accountId == session.user.id)
                    if (envelope.status != "success" || envelope.data == null) return@use null
                    validateVerification(envelope.data, envelope.lease, element.jsonObject.containsKey("lease"), receipt, clock)
                        .also {
                            diagnostic?.verification = BootstrapDiagnostics.verification(it)
                            runCatching {
                                if (!element.jsonObject.containsKey("lease")) diagnostic?.clock = BootstrapDiagnostics.clock(
                                    envelope.data, clock.wallInstant().toEpochMilli(), it is VerificationResult.Accepted)
                            }
                        }
                }
            }
        }
        val active = authManager.sessionState.value as? SessionState.Authenticated
        diagnostic?.activeAuthenticated = BootstrapDiagnostics.flag(active != null)
        diagnostic?.serverMatches = BootstrapDiagnostics.flag(active?.serverUrl == session.serverUrl)
        diagnostic?.userMatches = BootstrapDiagnostics.flag(active?.user?.id == session.user.id)
        diagnostic?.tokenMatches = BootstrapDiagnostics.flag(authInterceptor.accessToken == token)
        diagnostic?.sessionEpochMatches = BootstrapDiagnostics.flag(authInterceptor.sessionEpoch == authEpoch)
        diagnostic?.emit(MonitorOutcome.Response)
        if (!requestCurrent()) {
            diagnostic?.emit(MonitorOutcome.RequestStaleIgnored)
            return
        }
        val verified = result.getOrElse { error ->
            if (error is IOException) {
                onExpiryOnly()
                diagnostic?.emit(MonitorOutcome.TransportIoRetained)
                return
            }
            diagnostic?.emit(if (diagnostic?.envelopeDecoded == BootstrapDiagnostics.Flag.No)
                MonitorOutcome.DecodeFailedRevoke else MonitorOutcome.NonIoFailedRevoke)
            return revoke(state.epoch, sequence, ::sessionCurrent)
        }
        val proof = (verified as? VerificationResult.Accepted)?.verification ?: run {
            diagnostic?.emit(if (diagnostic?.httpSuccess == BootstrapDiagnostics.Flag.No)
                MonitorOutcome.HttpRejectedRevoke else MonitorOutcome.SnapshotRejectedRevoke)
            return revoke(state.epoch, sequence, ::sessionCurrent)
        }
        val old = ContentAccessAuthority.state.value
        val oldScope = ServerCacheScope.fromOrNull(old.serverUrl, old.userId)
        val admitted = ContentAccessAuthority.observeVerified(session.serverUrl, session.user.id, proof, state.epoch, sequence)
        if (admitted && old.epoch != ContentAccessAuthority.state.value.epoch) {
            diagnostic?.emit(MonitorOutcome.ScopeReplacementRevoke)
            onRevoked(oldScope)
        }
        diagnostic?.emit(if (admitted) MonitorOutcome.ObserveAdmitted else MonitorOutcome.ObserveRefused)
    }

    private fun onExpiryOnly() {
        val state = ContentAccessAuthority.state.value
        val scope = ServerCacheScope.fromOrNull(state.serverUrl, state.userId)
        if (ContentAccessAuthority.expire()) onRevoked(scope)
    }

    private fun revoke(epoch: Long, sequence: Long, current: () -> Boolean) {
        val state = ContentAccessAuthority.state.value
        val oldScope = ServerCacheScope.fromOrNull(state.serverUrl, state.userId)
        if (ContentAccessAuthority.revokeVerification(epoch, sequence, current)) onRevoked(oldScope)
    }
}
