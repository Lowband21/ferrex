package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.library.ServerCacheScope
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
        val token = authInterceptor.accessToken ?: return revoke()
        val sessionEpoch = authInterceptor.sessionEpoch
        val result = withContext(Dispatchers.IO) {
            runCatching {
                val request = Request.Builder().url("${session.serverUrl.trimEnd('/')}/api/v1/users/me/content-access")
                    .header("Authorization", "Bearer $token").get().build()
                httpClient.newCall(request).execute().use { response ->
                    if (!response.isSuccessful) return@use null
                    val envelope = json.decodeFromString<VerificationEnvelope>(response.body?.string().orEmpty())
                    envelope.data?.takeIf { envelope.status == "success" && it.accountId == session.user.id && it.currentAt(System.currentTimeMillis()) }
                }
            }
        }
        val active = authManager.sessionState.value as? SessionState.Authenticated
        if (active == null || active.serverUrl != session.serverUrl || active.user.id != session.user.id || authInterceptor.accessToken != token || authInterceptor.sessionEpoch != sessionEpoch) return
        val snapshot = result.getOrElse { error ->
            if (error is IOException) return // Expiry task still closes the retained grant at its deadline.
            return revoke()
        } ?: return revoke()
        val old = ContentAccessAuthority.snapshot(session.serverUrl, session.user.id)
        if (old != null && old.serverId == snapshot.serverId &&
            (snapshot.policyRevision < old.policyRevision || snapshot.corpusRevision < old.corpusRevision)) return
        if (old?.cacheKey != snapshot.cacheKey || old?.permittedLibraryIds != snapshot.permittedLibraryIds) revoke()
        ContentAccessAuthority.observe(session.serverUrl, session.user.id, snapshot)
    }

    private fun revoke() {
        val state = ContentAccessAuthority.state.value
        val oldScope = ServerCacheScope.fromOrNull(state.serverUrl, state.userId)
        ContentAccessAuthority.revoke()
        onRevoked(oldScope)
    }
}
