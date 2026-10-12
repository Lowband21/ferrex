package com.ferrex.android.ui.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import coil.ImageLoader
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.MediaArtImageState
import com.ferrex.android.core.library.ServerCacheScope
import java.time.Instant
import kotlinx.coroutines.delay

/** One optional state per displayed poster occurrence; observing it never starts an image load. */
@Composable
fun rememberMediaArtImageState(
    scope: ServerCacheScope,
    imageLoader: ImageLoader?,
    enabled: Boolean = true,
): MediaArtImageState {
    val authority by ContentAccessAuthority.state.collectAsState()
    val jobs = rememberCoroutineScope()
    val owner = remember(scope, imageLoader, enabled, authority.epoch) { MediaArtImageState(scope, imageLoader, enabled, jobs) }
    DisposableEffect(owner) { onDispose { owner.close() } }
    LaunchedEffect(owner, authority) {
        val grant = ContentAccessAuthority.snapshot(scope)
        if (grant == null) owner.invalidateAuthority() else {
            val remaining = (Instant.parse(grant.expiresAt).toEpochMilli() - System.currentTimeMillis()).coerceAtLeast(0L)
            delay(remaining)
            if (!ContentAccessAuthority.isCurrent(scope)) owner.invalidateAuthority()
        }
    }
    return owner
}
