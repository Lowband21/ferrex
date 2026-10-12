package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.diagnostics.BootstrapDiagnostics
import com.ferrex.android.core.diagnostics.BootstrapDiagnostics.MonitorOutcome
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.IOException
import java.time.Instant

@Serializable
private data class VerificationEnvelope(val status: String, val data: ContentAccessSnapshot? = null)

/** Polls the authenticated server; transport failure retains only a still-current grant. */
class ContentAccessSessionMonitor(
    private val authManager: AuthManager,
    private val authInterceptor: AuthInterceptor,
    private val httpClient: OkHttpClient,
    private val onRevoked: (ServerCacheScope?) -> Unit,
) {
    private val json = Json { ignoreUnknownKeys = true }

    fun start(scope: CoroutineScope) = scope.launch {
        authManager.sessionState.collectLatest { session ->
            val previous = ContentAccessAuthority.state.value
            val previousScope = ServerCacheScope.fromOrNull(previous.serverUrl, previous.userId)
            val authenticated = session as? SessionState.Authenticated
            if (ContentAccessAuthority.beginSession(authenticated?.serverUrl, authenticated?.user?.id)) {
                onRevoked(previousScope)
            }
            if (authenticated == null) return@collectLatest
            coroutineScope {
                launch {
                    while (isActive) {
                        val current = ContentAccessAuthority.state.value
                        val oldScope = ServerCacheScope.fromOrNull(current.serverUrl, current.userId)
                        if (ContentAccessAuthority.expire()) onRevoked(oldScope)
                        val deadline = current.snapshot?.expiresAt?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() }
                        delay(deadline?.minus(System.currentTimeMillis())?.coerceIn(1L, 1000L) ?: 1000L)
                    }
                }
                while (isActive) {
                    verify(authenticated)
                    delay(30_000L)
                }
            }
        }
    }

    private suspend fun verify(session: SessionState.Authenticated) {
        val diagnostic = BootstrapDiagnostics.monitorProbe()
        val token = authInterceptor.accessToken ?: run {
            diagnostic?.emit(MonitorOutcome.NoTokenRevoke)
            return revoke()
        }
        val sessionEpoch = authInterceptor.sessionEpoch
        val result = withContext(Dispatchers.IO) {
            runCatching {
                val request = Request.Builder().url("${session.serverUrl.trimEnd('/')}/api/v1/users/me/content-access")
                    .header("Authorization", "Bearer $token").get().build()
                httpClient.newCall(request).execute().use { response ->
                    diagnostic?.httpSuccess = BootstrapDiagnostics.flag(response.isSuccessful)
                    if (!response.isSuccessful) return@use null
                    diagnostic?.envelopeDecoded = BootstrapDiagnostics.Flag.No
                    val envelope = json.decodeFromString<VerificationEnvelope>(response.body?.string().orEmpty())
                    diagnostic?.envelopeDecoded = BootstrapDiagnostics.Flag.Yes
                    diagnostic?.snapshotPresent = BootstrapDiagnostics.flag(envelope.data != null)
                    envelope.data?.takeIf {
                        (envelope.status == "success").also { diagnostic?.envelopeSuccess = BootstrapDiagnostics.flag(it) } &&
                            (it.accountId == session.user.id).also { diagnostic?.accountMatches = BootstrapDiagnostics.flag(it) } && run {
                                val now = System.currentTimeMillis()
                                it.currentAt(now).also { admitted ->
                                    if (diagnostic != null) diagnostic.clock = BootstrapDiagnostics.clock(it, now, admitted)
                                }
                            }
                    }
                }
            }
        }
        val active = authManager.sessionState.value as? SessionState.Authenticated
        diagnostic?.emit(MonitorOutcome.Response)
        if ((active == null).also { diagnostic?.activeAuthenticated = BootstrapDiagnostics.flag(!it) } ||
            (active?.serverUrl != session.serverUrl).also { diagnostic?.serverMatches = BootstrapDiagnostics.flag(!it) } ||
            (active?.user?.id != session.user.id).also { diagnostic?.userMatches = BootstrapDiagnostics.flag(!it) } ||
            (authInterceptor.accessToken != token).also { diagnostic?.tokenMatches = BootstrapDiagnostics.flag(!it) } ||
            (authInterceptor.sessionEpoch != sessionEpoch).also { diagnostic?.sessionEpochMatches = BootstrapDiagnostics.flag(!it) }) {
            diagnostic?.emit(MonitorOutcome.RequestStaleIgnored)
            return
        }
        val snapshot = result.getOrElse { error ->
            if (error is IOException) {
                diagnostic?.emit(MonitorOutcome.TransportIoRetained)
                return // Expiry task still closes the retained grant at its deadline.
            }
            diagnostic?.emit(if (diagnostic?.envelopeDecoded == BootstrapDiagnostics.Flag.No)
                MonitorOutcome.DecodeFailedRevoke else MonitorOutcome.NonIoFailedRevoke)
            return revoke()
        } ?: run {
            diagnostic?.emit(if (diagnostic?.httpSuccess == BootstrapDiagnostics.Flag.No)
                MonitorOutcome.HttpRejectedRevoke else MonitorOutcome.SnapshotRejectedRevoke)
            return revoke()
        }
        val old = ContentAccessAuthority.snapshot(session.serverUrl, session.user.id)
        if (old != null && old.serverId == snapshot.serverId &&
            (snapshot.policyRevision < old.policyRevision || snapshot.corpusRevision < old.corpusRevision)) {
            diagnostic?.emit(MonitorOutcome.RevisionRegressionIgnored)
            return
        }
        if (old?.cacheKey != snapshot.cacheKey || old?.permittedLibraryIds != snapshot.permittedLibraryIds) {
            diagnostic?.emit(MonitorOutcome.ScopeReplacementRevoke)
            revoke()
        }
        val admitted = ContentAccessAuthority.observe(session.serverUrl, session.user.id, snapshot)
        diagnostic?.emit(if (admitted) MonitorOutcome.ObserveAdmitted else MonitorOutcome.ObserveRefused)
    }

    private fun revoke() {
        val state = ContentAccessAuthority.state.value
        val oldScope = ServerCacheScope.fromOrNull(state.serverUrl, state.userId)
        ContentAccessAuthority.revoke()
        onRevoked(oldScope)
    }
}
