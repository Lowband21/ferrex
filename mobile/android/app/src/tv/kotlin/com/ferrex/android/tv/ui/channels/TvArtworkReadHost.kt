package com.ferrex.android.tv.ui.channels

import androidx.compose.runtime.*
import coil.ImageLoader
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.image.*
import com.ferrex.android.ui.artwork.ArtworkUi
import com.ferrex.android.ui.artwork.LocalArtworkUi

/** TV consumes the existing controller's reads, with no authoring journal or editor. */
@Composable
internal fun rememberTvArtworkController(authority: CollectionAuthority?, transport: ArtworkTransport?): ArtworkController? {
    val jobs = rememberCoroutineScope()
    val liveAuthority by rememberUpdatedState(authority)
    val controller = remember(authority, transport) {
        if (authority == null || transport == null) null else ArtworkController(authority, transport, jobs,
            object : ArtworkJournal {
                override fun load(): ArtworkDraft? = null
                override fun save(draft: ArtworkDraft?) = Unit
            }, current = { liveAuthority == authority && CollectionAuthority.fromVerifiedSession(authority.serverUrl, authority.userId, authority.sessionKey) == authority })
    }
    DisposableEffect(controller) { onDispose { controller?.close() } }
    return controller
}

@Composable
internal fun TvArtworkReadHost(controller: ArtworkController?, resolutions: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, demand: MutableMap<ImageRequestKey, Int>, content: @Composable () -> Unit) {
    val ui = remember(controller, resolutions, loader, demand) { ArtworkUi(controller, resolutions, loader, demand, emptyList()) }
    CompositionLocalProvider(LocalArtworkUi provides ui, content = content)
}
