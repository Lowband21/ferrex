package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.library.ServerCacheScope
import java.time.Instant
import java.util.UUID

/**
 * Test support: what the connection host publishes. A session's start is a new lifecycle epoch with
 * no grant, and an accepted verification publishes its snapshot under that epoch (D6).
 */
@Suppress("UNUSED_PARAMETER")
fun ContentAccessAuthority.beginSession(serverUrl: String?, userId: String?, sessionKey: String? = null,
                                        loginGeneration: String? = null): Boolean {
    publish(serverUrl, userId, null, state.value.epoch + 1)
    return true
}

/**
 * Test support: the lifecycle accepted [snapshot] for the session begun last. Access that changed
 * within the login (policy, server identity or libraries) is published under a new epoch, as the
 * lifecycle mints one for it.
 */
fun ContentAccessAuthority.observe(serverUrl: String, userId: String, snapshot: ContentAccessSnapshot): Boolean {
    val current = state.value
    if (current.serverUrl != ServerCacheScope.canonicalizeServerUrl(serverUrl) || current.userId != userId) return false
    val changed = current.snapshot?.let { it.policyRevision != snapshot.policyRevision || it.serverId != snapshot.serverId ||
        it.permittedLibraryIds != snapshot.permittedLibraryIds } == true
    publish(serverUrl, userId, snapshot, current.epoch + if (changed) 1 else 0)
    return state.value.snapshot == snapshot
}

/** Test server response establishing an explicit grant before cache fixtures write data. */
fun verifiedTestScope(serverUrl: String, userId: String, libraryIds: List<String> = emptyList()): ServerCacheScope {
    ContentAccessAuthority.beginSession(serverUrl, userId)
    val now = Instant.now()
    check(ContentAccessAuthority.observe(serverUrl, userId, ContentAccessSnapshot(
        accountId = userId,
        serverId = UUID.nameUUIDFromBytes(ServerCacheScope.canonicalizeServerUrl(serverUrl).toByteArray()).toString(),
        policyRevision = 1, corpusRevision = 1, permittedLibraryIds = libraryIds,
        verifiedAt = now.toString(), expiresAt = now.plusSeconds(24 * 60 * 60).toString(),
    )))
    return ServerCacheScope.from(serverUrl, userId)
}

/** Test support: the published grant lapses (the lifecycle left Ready); the session stays published. */
fun ContentAccessAuthority.lapse() = state.value.let { publish(it.serverUrl, it.userId, null, it.epoch) }
