package com.ferrex.android.tv.ui.review

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.image.*
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.channels.TvChannelPlayerPresentation
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Existing debug host opt-in only. Every command is inert; no account or runtime owner is installed. */
@Composable
internal fun TvApprovedCompactReference(scene: String, entries: List<TvPosterEntry>,
    images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, scope: ServerCacheScope) {
    require(entries.isNotEmpty())
    SelectedBackgroundHost(enabled = true) { ModernBrowseTypography {
        if (scene == "player-compact-reference") {
            val safe = remember { FocusRequester() }
            LaunchedEffect(Unit) { runCatching { safe.requestFocus() } }
            val media = entries.firstOrNull { it.title == "Annihilation" } ?: entries.first()
            Box(Modifier.fillMaxSize()) {
                TvBackdrop(media.backdropKey, media.title, media.backdropFallbackPath, images, loader, scope, Modifier.fillMaxSize())
                TvCompactPlayerControls(0, 0, true, "Default", "Off", safe,
                    {}, {}, {}, {}, {}, {}, TvChannelPlayerPresentation("Next turn", true, {}),
                    Modifier.align(Alignment.BottomCenter))
            }
        } else {
            require(scene == "home-compact-reference")
            val focus = remember { TvFocusRestorer("approved-home-reference") }
            val rails = rememberTvHomeRailStates(scope)
            TvFullScreenSurface(paintBackground = false, allowCompactFocusOverflow = true) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    TvCompactText("Home", TvCompactTextRole.Heading)
                    TvPosterRow("Continue watching", "", entries.map { it.copy(actionLabel = "Resume", playbackLabel = "Resume") }, images, loader, scope, focus,
                        "continue-reference", true, {}, wide = true,
                        listState = rails.getOrPut("continue") { androidx.compose.foundation.lazy.LazyListState() })
                    TvPosterRow("Movies", "", entries.map { it.copy(actionLabel = "Details", playbackLabel = null) }, images, loader, scope, focus,
                        "movies-reference", false, {}, wide = false,
                        listState = rails.getOrPut("movies") { androidx.compose.foundation.lazy.LazyListState() })
                }
            }
        }
    } }
}
