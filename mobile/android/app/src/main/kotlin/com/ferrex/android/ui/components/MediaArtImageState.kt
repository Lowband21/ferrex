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
    // Each publication of the lifecycle's access re-runs this: a lapse is one (D6).
    LaunchedEffect(owner, authority) {
        if (!ContentAccessAuthority.isCurrent(scope)) owner.invalidateAuthority()
    }
    return owner
}
