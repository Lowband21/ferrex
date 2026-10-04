package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.time.Instant

@Serializable
data class ContentAccessSnapshot(
    @SerialName("account_id") val accountId: String,
    @SerialName("server_id") val serverId: String,
    @SerialName("policy_revision") val policyRevision: Long,
    @SerialName("corpus_revision") val corpusRevision: Long,
    @SerialName("permitted_library_ids") val permittedLibraryIds: List<String>,
    @SerialName("verified_at") val verifiedAt: String,
    @SerialName("expires_at") val expiresAt: String,
) {
    val cacheKey: String get() = "$serverId:$policyRevision:$corpusRevision:${permittedLibraryIds.sorted().joinToString(",")}"
    fun currentAt(nowMillis: Long): Boolean = runCatching {
        val verified = Instant.parse(verifiedAt).toEpochMilli()
        val expires = Instant.parse(expiresAt).toEpochMilli()
        policyRevision > 0 && corpusRevision > 0 && verified <= nowMillis && nowMillis < expires &&
            expires - verified in 1..MAX_VERIFICATION_MILLIS
    }.getOrDefault(false)

    companion object { const val MAX_VERIFICATION_MILLIS: Long = 24L * 60 * 60 * 1000 }
}

data class ContentAccessState(
    val serverUrl: String? = null,
    val userId: String? = null,
    val snapshot: ContentAccessSnapshot? = null,
    val epoch: Long = 0,
)

/** Only authenticated server responses establish a cache grant. Nothing is restored from disk. */
object ContentAccessAuthority {
    private val lock = Any()
    private val _state = MutableStateFlow(ContentAccessState())
    val state: StateFlow<ContentAccessState> = _state.asStateFlow()
    private val knownRevisions = mutableMapOf<Pair<String, String>, Pair<Long, Long>>()

    fun beginSession(serverUrl: String?, userId: String?): Boolean = synchronized(lock) {
        val url = serverUrl?.let(ServerCacheScope::canonicalizeServerUrl)
        val user = userId?.takeIf { it.isNotBlank() }
        if (_state.value.serverUrl == url && _state.value.userId == user) return@synchronized false
        _state.value = ContentAccessState(url, user, epoch = _state.value.epoch + 1)
        true
    }

    fun snapshot(serverUrl: String, userId: String?): ContentAccessSnapshot? = synchronized(lock) {
        val current = _state.value
        current.snapshot?.takeIf {
            current.serverUrl == ServerCacheScope.canonicalizeServerUrl(serverUrl) && current.userId == userId &&
                it.currentAt(System.currentTimeMillis())
        }
    }

    fun snapshot(scope: ServerCacheScope): ContentAccessSnapshot? = synchronized(lock) {
        val current = _state.value
        current.snapshot?.takeIf {
            it.currentAt(System.currentTimeMillis()) && current.serverUrl == scope.canonicalServerUrl &&
                current.userId == scope.userId && scope.authorizationKey == it.cacheKey && scope.authorizationEpoch == current.epoch
        }
    }

    fun isCurrent(scope: ServerCacheScope): Boolean = snapshot(scope) != null

    fun permits(scope: ServerCacheScope, libraryId: String): Boolean = synchronized(lock) {
        snapshot(scope)?.permittedLibraryIds?.contains(libraryId) == true
    }

    /** A denied or newer-policy response may close only the generation that sent it. */
    fun invalidate(scope: ServerCacheScope, policyRevision: Long? = null): Boolean = synchronized(lock) {
        val grant = snapshot(scope) ?: return@synchronized false
        if (policyRevision != null && policyRevision > grant.policyRevision) {
            val key = grant.serverId to grant.accountId
            val known = knownRevisions[key]
            knownRevisions[key] = maxOf(policyRevision, known?.first ?: grant.policyRevision) to
                maxOf(grant.corpusRevision, known?.second ?: grant.corpusRevision)
        }
        revoke()
        true
    }

    /** Returns false for a mismatched session or a response older than a known revocation. */
    fun observe(serverUrl: String, userId: String, snapshot: ContentAccessSnapshot): Boolean = synchronized(lock) {
        val current = _state.value
        if (current.serverUrl != ServerCacheScope.canonicalizeServerUrl(serverUrl) || current.userId != userId ||
            snapshot.accountId != userId || !snapshot.currentAt(System.currentTimeMillis())) return@synchronized false
        val key = snapshot.serverId to userId
        val known = knownRevisions[key]
        if (known != null && (snapshot.policyRevision < known.first || snapshot.corpusRevision < known.second)) return@synchronized false
        knownRevisions[key] = snapshot.policyRevision to snapshot.corpusRevision
        val changed = current.snapshot?.let {
            it.cacheKey != snapshot.cacheKey || it.permittedLibraryIds != snapshot.permittedLibraryIds
        } ?: true
        _state.value = current.copy(snapshot = snapshot, epoch = current.epoch + if (changed) 1 else 0)
        true
    }

    fun revoke() = synchronized(lock) {
        _state.value = _state.value.copy(snapshot = null, epoch = _state.value.epoch + 1)
    }

    fun expire(): Boolean = synchronized(lock) {
        if (_state.value.snapshot?.currentAt(System.currentTimeMillis()) != false) return@synchronized false
        revoke()
        true
    }
}
