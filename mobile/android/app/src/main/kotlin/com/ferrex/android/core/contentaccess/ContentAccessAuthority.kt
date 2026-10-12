package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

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
        val window = verificationWindow() ?: return@runCatching false
        // Preserve the strict legacy millisecond cutoff; exact validation above
        // prevents overflow or intervals greater than 24h without extending it.
        window.first.toEpochMilli() <= nowMillis && nowMillis < window.second.toEpochMilli()
    }.getOrDefault(false)

    companion object { const val MAX_VERIFICATION_MILLIS: Long = 24L * 60 * 60 * 1000 }
}

data class ContentAccessState(
    val serverUrl: String? = null,
    val userId: String? = null,
    val snapshot: ContentAccessSnapshot? = null,
    val epoch: Long = 0,
    val verification: ContentAccessVerification? = null,
    val sessionKey: String? = null,
    val loginGeneration: String? = null,
    val v2Established: Boolean = false,
)

/** Only authenticated server responses establish a cache grant. Nothing is restored from disk. */
object ContentAccessAuthority {
    private val lock = Any()
    private val _state = MutableStateFlow(ContentAccessState())
    val state: StateFlow<ContentAccessState> = _state.asStateFlow()
    @Volatile private var verificationSequence = 0L
    private val knownRevisions = mutableMapOf<Pair<String, String>, Pair<Long, Long>>()

    internal fun beginVerification(): Pair<ContentAccessState, Long> = synchronized(lock) {
        verificationSequence = Math.incrementExact(verificationSequence)
        _state.value to verificationSequence
    }

    internal fun verificationCurrent(epoch: Long, sequence: Long): Boolean =
        _state.value.epoch == epoch && verificationSequence == sequence

    fun beginSession(serverUrl: String?, userId: String?, sessionKey: String? = null, loginGeneration: String? = null): Boolean = synchronized(lock) {
        val url = serverUrl?.let(ServerCacheScope::canonicalizeServerUrl)
        val user = userId?.takeIf { it.isNotBlank() }
        if (_state.value.serverUrl == url && _state.value.userId == user &&
            _state.value.sessionKey == sessionKey && _state.value.loginGeneration == loginGeneration) return@synchronized false
        _state.value = ContentAccessState(url, user, epoch = _state.value.epoch + 1, sessionKey = sessionKey, loginGeneration = loginGeneration)
        true
    }

    fun snapshot(serverUrl: String, userId: String?): ContentAccessSnapshot? = synchronized(lock) {
        val current = _state.value
        current.currentGrant()?.takeIf {
            current.serverUrl == ServerCacheScope.canonicalizeServerUrl(serverUrl) && current.userId == userId
        }
    }

    fun snapshot(scope: ServerCacheScope): ContentAccessSnapshot? = synchronized(lock) {
        val current = _state.value
        current.currentGrant()?.takeIf {
            current.serverUrl == scope.canonicalServerUrl &&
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

    /** Strict legacy admission; a v2 session can never be downgraded by this entry point. */
    fun observe(serverUrl: String, userId: String, snapshot: ContentAccessSnapshot): Boolean = synchronized(lock) {
        if (_state.value.v2Established) return@synchronized false
        admit(serverUrl, userId, snapshot, ContentAccessVerification.legacy(snapshot, AndroidContentAccessClock))
    }

    /** Response/epoch/fence admission and scope replacement are one publication transaction. */
    internal fun observeVerified(serverUrl: String, userId: String, verification: ContentAccessVerification,
                                 expectedEpoch: Long, expectedSequence: Long? = null): Boolean = synchronized(lock) {
        if ((expectedSequence != null && verificationSequence != expectedSequence) || _state.value.epoch != expectedEpoch || (_state.value.v2Established && !verification.isV2)) return@synchronized false
        admit(serverUrl, userId, verification.snapshot, verification)
    }

    private fun admit(serverUrl: String, userId: String, snapshot: ContentAccessSnapshot,
                      verification: ContentAccessVerification): Boolean {
        val current = _state.value
        if (current.serverUrl != ServerCacheScope.canonicalizeServerUrl(serverUrl) || current.userId != userId ||
            snapshot.accountId != userId) return false
        val key = snapshot.serverId to userId
        val known = knownRevisions[key]
        if (known != null && (snapshot.policyRevision < known.first || snapshot.corpusRevision < known.second)) return false
        val changed = current.snapshot?.let {
            it.cacheKey != snapshot.cacheKey || it.permittedLibraryIds != snapshot.permittedLibraryIds
        } ?: true
        val nextEpoch = current.epoch + if (changed) 1 else 0
        val next = current.copy(snapshot = snapshot, verification = verification.bind(nextEpoch),
            v2Established = current.v2Established || verification.isV2, epoch = nextEpoch)
        if (next.currentGrant() == null) return false
        knownRevisions[key] = snapshot.policyRevision to snapshot.corpusRevision
        _state.value = next
        return true
    }

    internal fun revokeVerification(expectedEpoch: Long, expectedSequence: Long, current: () -> Boolean): Boolean = synchronized(lock) {
        if (_state.value.epoch != expectedEpoch || verificationSequence != expectedSequence || !current()) return@synchronized false
        revoke()
        true
    }

    fun revoke() = synchronized(lock) {
        _state.value = _state.value.copy(snapshot = null, verification = null, epoch = _state.value.epoch + 1)
    }

    fun expire(): Boolean = synchronized(lock) {
        if (_state.value.snapshot == null || _state.value.currentGrant() != null) return@synchronized false
        revoke()
        true
    }
}
