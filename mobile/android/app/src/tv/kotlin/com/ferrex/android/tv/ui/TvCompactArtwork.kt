package com.ferrex.android.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.BlurredEdgeTreatment
import androidx.compose.ui.draw.blur
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtDisplaySize
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.ui.components.FerrexImageFallback
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.theme.FerrexDesignTokens

/**
 * Exact backdrop request/category through the normal manifest, auth and Coil pipeline.
 *
 * [aspect] is for callers whose slot is already fixed at exactly that aspect (Wide's 16:9 box).
 * The art then lays out in a plain Box instead of a BoxWithConstraints subcomposition that would
 * only re-derive the same ratio. Leave it null for any other bounds (matchParentSize reflections,
 * full-screen hosts): Modifier.aspectRatio does not defer to tight constraints, so a mismatched
 * ratio would re-measure and re-center the art instead of filling the slot.
 */
@Composable
internal fun TvBackdrop(
    imageKey: ImageRequestKey?,
    title: String,
    fallbackPath: String?,
    resolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    modifier: Modifier,
    reflection: Boolean = false,
    placeholderLabel: String = "No backdrop",
    shape: Shape = TvCompactGeometry.artShape,
    aspect: Float? = null,
) {
    val resolution = imageKey?.let(resolutions::get)
    if (aspect != null) {
        Box(modifier) {
            TvBackdropArt(imageKey, title, fallbackPath, resolution, imageLoader, scope, reflection, placeholderLabel, shape, aspect)
        }
    } else {
        BoxWithConstraints(modifier) {
            val measured = if (maxHeight.value.isFinite() && maxHeight.value > 0) maxWidth.value / maxHeight.value else 16f / 9f
            TvBackdropArt(imageKey, title, fallbackPath, resolution, imageLoader, scope, reflection, placeholderLabel, shape, measured)
        }
    }
}

@Composable
private fun TvBackdropArt(
    imageKey: ImageRequestKey?,
    title: String,
    fallbackPath: String?,
    resolution: ImageResolution?,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    reflection: Boolean,
    placeholderLabel: String,
    shape: Shape,
    aspect: Float,
) {
    if (imageLoader != null && imageKey != null && (!reflection || resolution is ImageResolution.Ready)) {
        // Both values are pure functions of their keys; remembering them only skips rebuilding
        // equal objects on every recomposition of the card.
        val art = remember(imageKey, fallbackPath, placeholderLabel, aspect) {
            wideBackdropArt(imageKey, fallbackPath, placeholderLabel, aspect)
        }
        val needsFallback = resolution is ImageResolution.Pending || resolution is ImageResolution.Failed
        val fallback = remember(needsFallback, imageKey, fallbackPath, scope.canonicalServerUrl) {
            wideBackdropFallback(needsFallback, scope.canonicalServerUrl, imageKey, fallbackPath)
        }
        FerrexMediaArt(
            art = art,
            resolution = resolution,
            imageLoader = imageLoader,
            contentDescription = if (reflection) null else "$title backdrop",
            shape = shape,
            modifier = Modifier.fillMaxSize().then(if (reflection) Modifier
                .graphicsLayer { scaleY = -1f; alpha = 0.42f }
                .blur(18.dp, BlurredEdgeTreatment.Unbounded) else Modifier),
            fallback = fallback,
        )
    } else if (!reflection) {
        Box(Modifier.fillMaxSize().background(androidx.compose.material3.MaterialTheme.colorScheme.surfaceVariant, shape), contentAlignment = Alignment.Center) {
            TvCompactText(placeholderLabel)
        }
    }
}

/** The flat backdrop art object TvBackdrop draws for [aspect]-shaped bounds. */
internal fun wideBackdropArt(
    imageKey: ImageRequestKey,
    fallbackPath: String?,
    placeholderLabel: String,
    aspect: Float,
): MediaArtObject = MediaArtObject.forCategory(
    BrowseImageCategory.Backdrop,
    request = MediaArtRequest(imageKey, fallbackPath),
    fallbackLabel = placeholderLabel,
    grounding = MediaArtGrounding.Flat,
).copy(displaySize = MediaArtDisplaySize(aspectRatio = aspect))

/** Runtime fallback for Pending/Failed resolutions only; Ready, Placeholder and unresolved art draw none. */
internal fun wideBackdropFallback(
    needsFallback: Boolean,
    serverUrl: String,
    imageKey: ImageRequestKey,
    fallbackPath: String?,
): FerrexImageFallback? = if (needsFallback) runtimeFallback(serverUrl, imageKey, fallbackPath) else null
