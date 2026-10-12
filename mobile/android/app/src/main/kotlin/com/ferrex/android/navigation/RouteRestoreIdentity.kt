package com.ferrex.android.navigation

import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.contentaccess.currentGrant
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.serialization.Serializable

@Serializable
internal data class RouteRestoreIdentity(
    val serverUrl: String,
    val accountId: String,
    val loginGeneration: String,
    val serverId: String,
) {
    fun matches(session: SessionState.Authenticated): Boolean =
        serverUrl == ServerCacheScope.canonicalizeServerUrl(session.serverUrl) &&
            accountId == session.user.id && loginGeneration == session.loginGeneration

    fun valid(): Boolean = listOf(serverUrl, accountId, loginGeneration, serverId)
        .all { it.isNotBlank() && it.length <= 2048 } &&
        serverUrl == ServerCacheScope.canonicalizeServerUrl(serverUrl)
}

internal data class RouteRestoreBinding(
    val identity: RouteRestoreIdentity,
    val sessionKey: String,
    val grantKey: String,
    val epoch: Long,
    val permittedLibraries: Set<String>,
) {
    companion object {
        fun current(session: SessionState, authority: ContentAccessState, now: Long): RouteRestoreBinding? {
            val authenticated = session as? SessionState.Authenticated ?: return null
            val generation = authenticated.loginGeneration?.takeIf { it.isNotBlank() } ?: return null
            val url = ServerCacheScope.canonicalizeServerUrl(authenticated.serverUrl)
            val grant = authority.currentGrant(now) ?: return null
            if (authority.serverUrl != url || authority.userId != authenticated.user.id ||
                grant.accountId != authenticated.user.id) return null
            val identity = RouteRestoreIdentity(url, authenticated.user.id, generation, grant.serverId)
            if (!identity.valid()) return null
            return RouteRestoreBinding(identity, authenticated.sessionKey, grant.cacheKey, authority.epoch,
                grant.permittedLibraryIds.toSet())
        }
    }
}
