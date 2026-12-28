package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.Transient

@Serializable
data class ContentAccessSnapshot(
    @SerialName("account_id") val accountId: String,
    @SerialName("server_id") val serverId: String,
    @SerialName("policy_revision") val policyRevision: Long,
    @SerialName("corpus_revision") val corpusRevision: Long,
    @SerialName("permitted_library_ids") val permittedLibraryIds: List<String>,
    @SerialName("verified_at") val verifiedAt: String,
    @SerialName("expires_at") val expiresAt: String,
    /** Server UI hint for this login. It never grants access or changes a cache key. */
    @Transient val storySupported: Boolean = true,
    @Transient val storyTools: Boolean = false,
) {
    val cacheKey: String get() = "$serverId:$policyRevision:$corpusRevision:${permittedLibraryIds.sorted().joinToString(",")}"
}

/** The access the connection lifecycle (D6) accepted, as the native caches read it. */
data class ContentAccessState(
    val serverUrl: String? = null,
    val userId: String? = null,
    /** Present only while the lifecycle is Ready, or Unavailable on a grant still current. */
    val snapshot: ContentAccessSnapshot? = null,
    /** The lifecycle's session epoch it was published under. */
    val epoch: Long = 0,
)

/**
 * The native copy of the access the connection lifecycle accepted. Only the connection host
 * publishes it, after each lifecycle step; nothing is restored from disk. The lifecycle decides
 * currency (the lease, its lapse, refusals); this copy only scopes the caches that read it.
 */
object ContentAccessAuthority {
    private val lock = Any()
    private val _state = MutableStateFlow(ContentAccessState())
    val state: StateFlow<ContentAccessState> = _state.asStateFlow()

    /** The connection host's `AccessStale` report (D6), by the epoch a grant was published under. */
    @Volatile var onStale: ((Long) -> Unit)? = null

    /** The connection host's publication after a lifecycle step. */
    fun publish(serverUrl: String?, userId: String?, snapshot: ContentAccessSnapshot?, epoch: Long) = synchronized(lock) {
        _state.value = ContentAccessState(serverUrl?.let(ServerCacheScope::canonicalizeServerUrl), userId,
            snapshot?.takeIf { it.accountId == userId }, epoch)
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

    /**
     * A request under [scope]'s grant learned that access changed: its answer names a newer access
     * policy than the grant's, or it was refused (403). The lifecycle verifies access again (D6
     * `AccessStale`, under the epoch the grant was published under); nothing closes natively.
     */
    fun stale(scope: ServerCacheScope) {
        if (isCurrent(scope)) onStale?.invoke(scope.authorizationEpoch)
    }
}

/** One decision for gate, route restore and disk/cache checks: the published grant of this scope. */
fun ContentAccessState.currentGrant(): ContentAccessSnapshot? {
    val grant = snapshot ?: return null
    if (serverUrl != ServerCacheScope.canonicalizeServerUrl(serverUrl ?: return null) || userId != grant.accountId) return null
    return grant
}
