package com.ferrex.android.tv.ui

import com.ferrex.android.ui.library.librarySweep

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Shared normal Wide substrate: the same sharp source and reflected reading-plane treatment. */
@Composable
internal fun TvWideMaterial(entry: TvPosterEntry, images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?,
    scope: ServerCacheScope, modifier: Modifier = Modifier, artworkFocused: Boolean = false, artworkHeight: Dp? = null, content: @Composable BoxScope.() -> Unit) {
    Column(modifier) {
        Box(Modifier.fillMaxWidth().then(if (artworkHeight == null) Modifier.aspectRatio(16f / 9f) else Modifier.height(artworkHeight)).clip(TvCompactGeometry.artShape).librarySweep()
            .then(if (artworkFocused) Modifier.border(1.5.dp, ModernBrowseTheme.Teal, TvCompactGeometry.artShape) else Modifier)) {
            if (entry.channelBackdrop != null) com.ferrex.android.ui.artwork.ArtworkImage(entry.channelBackdrop,
                com.ferrex.android.core.artwork.ArtworkSlot.Backdrop, entry.title, Modifier.fillMaxSize(), channelCover = true)
            else if (entry.channelId != null && entry.backdropFallbackPath == null &&
                (entry.backdropKey == null || loader == null || entry.backdropKey?.let(images::get) is ImageResolution.Failed))
                com.ferrex.android.ui.artwork.ChannelCover(entry.title, Modifier.fillMaxSize())
            else TvBackdrop(entry.backdropKey, entry.title, entry.backdropFallbackPath, images, loader, scope,
                Modifier.fillMaxSize(), placeholderLabel = if (entry.artworkNotLoaded) "Artwork not loaded" else "No backdrop",
                shape = RectangleShape, aspect = 16f / 9f) // exactly this Box's ratio: no subcomposition
            if (entry.channelId != null) com.ferrex.android.ui.components.ChannelArtworkLabel(Modifier.align(Alignment.TopStart))
            entry.progressFraction?.takeIf { it.isFinite() && it in 0f..1f }?.let { progress ->
                Canvas(Modifier.fillMaxWidth().height(2.dp).align(Alignment.BottomCenter)) {
                    drawRect(ModernBrowseTheme.DetailsAction); drawRect(ModernBrowseTheme.Progress, size = size.copy(width = size.width * progress))
                }
            }
        }
        Box(Modifier.fillMaxWidth()) {
            // The reflection fills a text-height slot, not 16:9, so it keeps the measured aspect.
            if (entry.channelId == null) TvBackdrop(entry.backdropKey, entry.title, entry.backdropFallbackPath, images, loader, scope,
                Modifier.matchParentSize(), reflection = true, shape = RectangleShape)
            Box(Modifier.matchParentSize().background(ModernBrowseTheme.Canvas.copy(alpha = .72f)))
            content()
        }
    }
}

/** Resume is the normal Wide material with its synopsis/second action omitted. */
@Composable
internal fun TvResumeWideContent(entry: TvPosterEntry, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope, focused: Boolean = false, rowMetrics: TvRowMetrics? = null) {
    if (rowMetrics != null) {
        TvRowResumeContent(entry, images, loader, scope, focused, rowMetrics)
        return
    }
    TvWideMaterial(entry, images, loader, scope, Modifier.fillMaxWidth(), artworkFocused = focused) {
        Column(Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            // Text reserves measured line slots at the current font scale for the whole rail.
            TvCompactText(entry.title, TvCompactTextRole.WideTitle, maxLines = 2, minLines = 2)
            TvCompactText(entry.subtitle, TvCompactTextRole.Metadata, maxLines = 2, minLines = 2)
            TvCompactText(entry.playbackLabel ?: entry.actionLabel, TvCompactTextRole.Body, maxLines = 1)
        }
    }
}

/** Resume on the row metrics: exact art and reading-plane slots; reserved lines fall at the block's end. */
@Composable
private fun TvRowResumeContent(entry: TvPosterEntry, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope, focused: Boolean, m: TvRowMetrics) {
    TvWideMaterial(entry, images, loader, scope, Modifier.width(m.resumeWidth.tvPx()), artworkFocused = focused,
        artworkHeight = m.resumeHeight.tvPx()) {
        Column(Modifier.fillMaxWidth().height(m.resumeReading.tvPx())
            .padding(horizontal = m.readingPadding.tvPx(), vertical = m.readingPadding.tvPx())) {
            val title = tvRowTextStyle(m, TvCompactTextRole.WideTitle)
            val metadata = tvRowTextStyle(m, TvCompactTextRole.Metadata)
            when (m.density.resumeReading) {
                TvResumeReading.Line -> Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(entry.title, Modifier.weight(1f, fill = false), color = ModernBrowseTheme.Text, style = title,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    entry.tertiary?.takeIf { it.isNotBlank() }?.let {
                        Text(" · $it", color = ModernBrowseTheme.Muted, style = metadata, maxLines = 1)
                    }
                }
                TvResumeReading.TitleAndSubtitle -> {
                    Text(entry.title, color = ModernBrowseTheme.Text, style = title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Spacer(Modifier.height(m.readingGap.tvPx()))
                    Text(entry.subtitle, color = ModernBrowseTheme.Muted, style = metadata, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                TvResumeReading.Full -> {
                    Text(entry.title, color = ModernBrowseTheme.Text, style = title, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Spacer(Modifier.height(m.readingGap.tvPx()))
                    Text(entry.subtitle, color = ModernBrowseTheme.Muted, style = metadata, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Spacer(Modifier.height(m.readingGap.tvPx()))
                    Text(entry.playbackLabel ?: entry.actionLabel, color = ModernBrowseTheme.Text,
                        style = tvRowTextStyle(m, TvCompactTextRole.Body), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}
