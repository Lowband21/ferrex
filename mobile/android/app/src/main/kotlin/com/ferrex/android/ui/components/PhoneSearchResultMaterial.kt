package com.ferrex.android.ui.components

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.image.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.mediaart.*
import com.ferrex.android.core.search.PhoneSearchRow
import com.ferrex.android.core.search.SearchResultRow
import com.ferrex.android.ui.search.PhoneSearchArtwork
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Opaque to the composition leaf: a source-fenced displayed decode, never a load operation. */
internal class PhoneSearchRowArtwork internal constructor(
    internal val source: PhoneSearchArtwork,
    internal val art: MediaArtObject,
    internal val resolution: ImageResolution?,
    internal val imageState: MediaArtImageState,
    internal val binding: MediaArtImageBinding,
)

@Composable
internal fun rememberPhoneSearchRowArtwork(artwork: PhoneSearchArtwork, row: PhoneSearchRow): PhoneSearchRowArtwork = key(artwork.identityKey, row.key) {
    val resolved = row.row as? SearchResultRow.Resolved
    val imageKey = resolved?.imageKey
    val resolution = imageKey?.let(artwork.resolutionFor)
    val category = imageKey?.category ?: if (resolved?.isEpisodeMatch == true) BrowseImageCategory.Episode else BrowseImageCategory.Poster
    val art = remember(imageKey, category) { MediaArtObject.forCategory(category,
        request = imageKey?.let { MediaArtRequest(it) }, fallbackLabel = if (category == BrowseImageCategory.Episode) "No still" else "No poster") }
    val owner = rememberMediaArtImageState(artwork.scope, artwork.imageLoader, reflectionEnabled = true)
    val loaded = MediaArtVisualState.from(art, resolution, null) as? MediaArtVisualState.Loaded
    val binding = MediaArtImageBinding(imageKey, resolution, loaded?.url, loaded?.quality?.name, art.treatment.category)
    remember(artwork, art, resolution, owner, binding) { PhoneSearchRowArtwork(artwork, art, resolution, owner, binding) }
}

@Composable
internal fun PhoneSearchResultMaterial(artwork: PhoneSearchRowArtwork, modifier: Modifier = Modifier, content: @Composable BoxScope.() -> Unit) {
    val prepared = artwork.imageState.reflectedFor(artwork.binding)
    val bitmap = remember(prepared) { prepared?.bitmap?.asImageBitmap() }
    Box(modifier.clipToBounds().background(phoneWideMissingBackdropColor(prepared?.seed?.argb))) {
        if (bitmap != null) {
            Image(bitmap, contentDescription = null, contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize().graphicsLayer { scaleY = -1f; alpha = .42f })
            Box(Modifier.matchParentSize().background(ModernBrowseTheme.Canvas.copy(alpha = 0xB8 / 255f)))
        }
        content()
    }
}

@Composable
internal fun PhoneSearchResultArtwork(artwork: PhoneSearchRowArtwork, contentDescription: String?, modifier: Modifier = Modifier) {
    val loader = artwork.source.imageLoader
    if (loader != null && ContentAccessAuthority.isCurrent(artwork.source.scope)) FerrexMediaArt(artwork.art, artwork.resolution, loader, contentDescription, modifier,
        shape = RoundedCornerShape(4.dp), placeholderRole = MediaArtPlaceholderRole.CompactStatus, imageState = artwork.imageState)
    else FerrexMissingArtPlaceholder(artwork.art.fallbackLabel, modifier, contentDescription)
}
