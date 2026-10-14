package com.ferrex.android.tv.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope

/** Shared normal Wide substrate: the same sharp source and reflected reading-plane treatment. */
@Composable
internal fun TvWideMaterial(entry: TvPosterEntry, images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?,
    scope: ServerCacheScope, modifier: Modifier = Modifier, content: @Composable BoxScope.() -> Unit) {
    Column(modifier) {
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f)) {
            TvBackdrop(entry.backdropKey, entry.title, entry.backdropFallbackPath, images, loader, scope,
                Modifier.fillMaxSize(), placeholderLabel = if (entry.artworkNotLoaded) "Artwork not loaded" else "No backdrop",
                shape = RectangleShape)
            entry.progressFraction?.takeIf { it.isFinite() && it in 0f..1f }?.let { progress ->
                Canvas(Modifier.fillMaxWidth().height(2.dp).align(Alignment.BottomCenter)) {
                    drawRect(Color(0xFF1B343C)); drawRect(Color(0xFF85C6C8), size = size.copy(width = size.width * progress))
                }
            }
        }
        Box(Modifier.fillMaxWidth()) {
            TvBackdrop(entry.backdropKey, entry.title, entry.backdropFallbackPath, images, loader, scope,
                Modifier.matchParentSize(), reflection = true, shape = RectangleShape)
            Box(Modifier.matchParentSize().background(Color(0xB80A1117)))
            content()
        }
    }
}

/** Resume is the normal Wide material with its synopsis/second action omitted. */
@Composable
internal fun TvResumeWideContent(entry: TvPosterEntry, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope) {
    TvWideMaterial(entry, images, loader, scope, Modifier.fillMaxWidth()) {
        Column(Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            TvCompactText(entry.title, TvCompactTextRole.WideTitle, maxLines = 2)
            entry.subtitle.takeIf { it.isNotBlank() }?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 2) }
            TvCompactText(entry.playbackLabel ?: entry.actionLabel, TvCompactTextRole.Body, maxLines = 1)
        }
    }
}
