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
import com.ferrex.android.core.contentaccess.remainingValidityMillis
import kotlinx.coroutines.delay

/** One optional state per displayed poster occurrence; observing it never starts an image load. */
@Composable
fun rememberMediaArtImageState(
    scope: ServerCacheScope,
    imageLoader: ImageLoader?,
    enabled: Boolean = true,
    reflectionEnabled: Boolean = false,
): MediaArtImageState {
    val authority by ContentAccessAuthority.state.collectAsState()
    val jobs = rememberCoroutineScope()
    val owner = remember(scope, imageLoader, enabled, reflectionEnabled, authority.epoch) { MediaArtImageState(scope, imageLoader, enabled, jobs, reflectionEnabled) }
    DisposableEffect(owner) { onDispose { owner.close() } }
    LaunchedEffect(owner, authority) {
        val grant = ContentAccessAuthority.snapshot(scope)
        if (grant == null) owner.invalidateAuthority() else {
            while (ContentAccessAuthority.isCurrent(scope)) {
                delay(ContentAccessAuthority.state.value.remainingValidityMillis().coerceAtLeast(1L))
            }
            owner.invalidateAuthority()
        }
    }
    return owner
}
