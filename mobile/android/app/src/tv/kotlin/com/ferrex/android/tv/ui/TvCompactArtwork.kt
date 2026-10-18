package com.ferrex.android.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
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
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.theme.FerrexDesignTokens

/** Exact backdrop request/category through the normal manifest, auth and Coil pipeline. */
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
) {
    val resolution = imageKey?.let(resolutions::get)
    BoxWithConstraints(modifier) {
        if (imageLoader != null && imageKey != null && (!reflection || resolution is ImageResolution.Ready)) {
            val aspect = if (maxHeight.value.isFinite() && maxHeight.value > 0) maxWidth.value / maxHeight.value else 16f / 9f
            val art = MediaArtObject.forCategory(
                BrowseImageCategory.Backdrop,
                request = MediaArtRequest(imageKey, fallbackPath),
                fallbackLabel = placeholderLabel,
                grounding = MediaArtGrounding.Flat,
            ).copy(displaySize = MediaArtDisplaySize(aspectRatio = aspect))
            FerrexMediaArt(
                art = art,
                resolution = resolution,
                imageLoader = imageLoader,
                contentDescription = if (reflection) null else "$title backdrop",
                shape = shape,
                modifier = Modifier.fillMaxSize().then(if (reflection) Modifier
                    .graphicsLayer { scaleY = -1f; alpha = 0.42f }
                    .blur(18.dp, BlurredEdgeTreatment.Unbounded) else Modifier),
                fallback = if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) {
                    runtimeFallback(scope.canonicalServerUrl, imageKey, fallbackPath)
                } else null,
            )
        } else if (!reflection) {
            Box(Modifier.fillMaxSize().background(androidx.compose.material3.MaterialTheme.colorScheme.surfaceVariant, shape), contentAlignment = Alignment.Center) {
                TvCompactText(placeholderLabel)
            }
        }
    }
}
