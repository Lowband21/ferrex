package com.ferrex.android.tv.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import coil.ImageLoader
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** One displayed occurrence, using the existing scoped decode/cache/reducer and exact binding. */
internal class TvArtworkMaterial(val art: MediaArtObject, val resolution: ImageResolution?,
    val owner: MediaArtImageState, val binding: MediaArtImageBinding, val scope: ServerCacheScope, val loader: ImageLoader?)

@Composable
internal fun rememberTvArtworkMaterial(key: ImageRequestKey?, resolution: ImageResolution?, scope: ServerCacheScope,
    loader: ImageLoader?, fallback: String = "No poster", reflectionEnabled: Boolean = true): TvArtworkMaterial {
    val art = remember(key, fallback) { MediaArtObject.forCategory(key?.category ?: BrowseImageCategory.Poster,
        request = key?.let { MediaArtRequest(it) }, fallbackLabel = fallback) }
    val owner = rememberMediaArtImageState(scope, loader, reflectionEnabled = reflectionEnabled)
    val loaded = MediaArtVisualState.from(art, resolution, null) as? MediaArtVisualState.Loaded
    val binding = MediaArtImageBinding(key, resolution, loaded?.url, loaded?.quality?.name, art.treatment.category)
    return remember(art, resolution, owner, binding, scope, loader) { TvArtworkMaterial(art, resolution, owner, binding, scope, loader) }
}

@Composable
internal fun TvArtworkReadingPlane(material: TvArtworkMaterial, modifier: Modifier = Modifier,
    content: @Composable BoxScope.() -> Unit) {
    val prepared = material.owner.reflectedFor(material.binding)
    val bitmap = remember(prepared) { prepared?.bitmap?.asImageBitmap() }
    Box(modifier.clipToBounds().background(phoneWideMissingBackdropColor(prepared?.seed?.argb))) {
        if (bitmap != null) {
            Image(bitmap, null, Modifier.matchParentSize().graphicsLayer { scaleY = -1f; alpha = .42f }, contentScale = ContentScale.Crop)
            Box(Modifier.matchParentSize().background(ModernBrowseTheme.Canvas.copy(alpha = 0xB8 / 255f)))
        }
        content()
    }
}

@Composable
internal fun TvArtworkForeground(material: TvArtworkMaterial, title: String, modifier: Modifier) {
    if (material.loader != null && ContentAccessAuthority.isCurrent(material.scope))
        FerrexMediaArt(material.art, material.resolution, material.loader, title, modifier, shape = TvCompactGeometry.artShape, imageState = material.owner)
    else Box(modifier.background(androidx.compose.material3.MaterialTheme.colorScheme.surfaceVariant)) { TvCompactText(material.art.fallbackLabel) }
}
