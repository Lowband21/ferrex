package com.ferrex.android.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.diagnostics.BootstrapDiagnostics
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
    val diagnostic = BootstrapDiagnostics.gateProbe(current.snapshot != null)
    val grant = current.snapshot?.takeIf {
        (current == authorities.value).also { diagnostic?.emissionCurrent = BootstrapDiagnostics.flag(it) } &&
            (current.serverUrl == ServerCacheScope.canonicalizeServerUrl(serverUrl)).also { diagnostic?.serverMatches = BootstrapDiagnostics.flag(it) } &&
            (current.userId == userId).also { diagnostic?.userMatches = BootstrapDiagnostics.flag(it) } &&
            (it.accountId == userId).also { diagnostic?.accountMatches = BootstrapDiagnostics.flag(it) } && run {
                val now = System.currentTimeMillis()
                it.currentAt(now).also { admitted ->
                    if (diagnostic != null) diagnostic.clock = BootstrapDiagnostics.clock(it, now, admitted)
                }
            }
    }
    SideEffect { diagnostic?.emit(grant != null) }
    if (grant == null) {
        unavailable()
    } else {
        key(grant.cacheKey, current.epoch) { content() }
    }
}
