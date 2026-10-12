package com.ferrex.android.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.flow.StateFlow

/** Both branches observe the same authority emission; a delayed grant must invalidate reconnect. */
@Composable
internal fun ContentAccessGate(
    serverUrl: String,
    userId: String,
    unavailable: @Composable () -> Unit,
    authorities: StateFlow<ContentAccessState> = ContentAccessAuthority.state,
    content: @Composable () -> Unit,
) {
    val observed by authorities.collectAsState()
    val current = observed
    val grant = current.snapshot?.takeIf {
        current == authorities.value && current.serverUrl == ServerCacheScope.canonicalizeServerUrl(serverUrl) &&
            current.userId == userId && it.accountId == userId && it.currentAt(System.currentTimeMillis())
    }
    if (grant == null) {
        unavailable()
    } else {
        key(grant.cacheKey, current.epoch) { content() }
    }
}
