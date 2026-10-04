package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.library.ServerCacheScope
import java.time.Instant
import java.util.UUID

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
