package com.ferrex.android.tv.ui.review

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Existing debug host may opt into this real-component reference; no controller or new Activity. */
@Composable
internal fun TvWideDensityReference(entries: List<TvPosterEntry>, presentation: (TvPosterEntry) -> BrowseMediaPresentation?,
    images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, scope: ServerCacheScope) {
    require(entries.size >= TvCompactGeometry.wideColumns)
    val first = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
    SelectedBackgroundHost(enabled = true) { ModernBrowseTypography {
        TvFullScreenSurface(paintBackground = false, allowCompactFocusOverflow = true) {
            Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                TvCompactText("Movies", TvCompactTextRole.Heading)
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    entries.take(TvCompactGeometry.wideColumns).forEachIndexed { index, entry ->
                        TvCollectionWideCard(entry, presentation(entry), images.posterResolution(entry), images.backdropResolution(entry), loader, scope,
                            detailsRequester = if (index == 0) first else null, playRequester = null,
                            onDetailsFocused = {}, onPlayFocused = {}, onDetails = {}, onPlay = {},
                            detailsTag = "wide-reference:${entry.stableKey}:details", playTag = "wide-reference:${entry.stableKey}:play",
                            modifier = Modifier.weight(1f), playLabel = "Play")
                    }
                }
                TvCompactText("Continue watching", TvCompactTextRole.Section)
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    entries.take(TvCompactGeometry.continueColumns).forEach { entry ->
                        val resume = entry.copy(actionLabel = "Resume", playbackLabel = "Resume")
                        TvPosterCard(resume, images.posterResolution(resume), images.backdropResolution(resume), loader, scope, focusRequester = null, onFocused = {}, onSelect = {},
                            modifier = Modifier.width(TvCompactGeometry.continueWidth), density = TvPosterCardDensity.Continue)
                    }
                }
            }
        }
    } }
}
