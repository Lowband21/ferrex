package com.ferrex.android.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import coil.compose.AsyncImage
import coil.compose.AsyncImagePainter
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.MediaArtImageBinding
import com.ferrex.android.core.image.MediaArtImageState
import com.ferrex.android.core.mediaart.MediaArtFallback
import com.ferrex.android.core.mediaart.MediaArtFitPolicy
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.mediaart.MediaArtVisualState
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme

typealias FerrexImageFallback = MediaArtFallback

/** Explicit presentation only; pending, failed, denied and queued requests keep their normal states. */
enum class MediaArtPlaceholderRole { Default, CompactMissingPoster, CompactStatus }

@Composable
fun FerrexAsyncImage(
    resolution: ImageResolution?,
    imageLoader: ImageLoader,
    contentDescription: String?,
    modifier: Modifier = Modifier,
    category: BrowseImageCategory = resolution?.key?.category ?: BrowseImageCategory.Poster,
    fallback: FerrexImageFallback? = null,
    shape: Shape = FerrexDesignTokens.Shapes.PosterImage,
    placeholderRole: MediaArtPlaceholderRole = MediaArtPlaceholderRole.Default,
    imageState: MediaArtImageState? = null,
) {
    FerrexMediaArt(
        art = MediaArtObject.forCategory(
            category = category,
            request = resolution?.key?.let { MediaArtRequest(it) },
            fallbackLabel = defaultFallbackLabel(category),
        ),
        resolution = resolution,
        imageLoader = imageLoader,
        contentDescription = contentDescription,
        modifier = modifier,
        fallback = fallback,
        shape = shape,
        placeholderRole = placeholderRole,
        imageState = imageState,
    )
}

@Composable
fun FerrexMediaArt(
    art: MediaArtObject,
    resolution: ImageResolution?,
    imageLoader: ImageLoader,
    contentDescription: String?,
    modifier: Modifier = Modifier,
    fallback: MediaArtFallback? = null,
    shape: Shape = FerrexDesignTokens.Shapes.PosterImage,
    placeholderRole: MediaArtPlaceholderRole = MediaArtPlaceholderRole.Default,
    imageState: MediaArtImageState? = null,
    showPlaceholderText: Boolean = true,
) {
    val visualState = MediaArtVisualState.from(art, resolution, fallback)
    val loaded = visualState as? MediaArtVisualState.Loaded
    val imageBinding = if (imageState == null) null else remember(art.requestKey, resolution, loaded?.url, loaded?.quality, art.treatment.category) {
        MediaArtImageBinding(art.requestKey, resolution, loaded?.url, loaded?.quality?.name, art.treatment.category)
    }
    val displayToken = if (imageBinding == null) null else remember(imageState, imageLoader, imageBinding.identity) { Any() }
    if (imageState != null && imageBinding != null && displayToken != null) {
        DisposableEffect(imageState, imageLoader, displayToken) {
            imageState.begin(imageBinding, imageLoader, displayToken)
            onDispose { imageState.end(displayToken) }
        }
        SideEffect { imageState.begin(imageBinding, imageLoader, displayToken) }
    }
    val compactMissing = placeholderRole == MediaArtPlaceholderRole.CompactMissingPoster &&
        art.treatment.category == BrowseImageCategory.Poster && art.requestKey == null && resolution == null && fallback == null
    val actualShape = if (compactMissing) RoundedCornerShape(2.dp) else shape
    val baseModifier = modifier
        .fillMaxWidth()
        .aspectRatio(art.displaySize.aspectRatio)
        .mediaArtHeightBounds(art)
        .mediaArtGrounding(art.treatment.grounding, actualShape)
        .clip(actualShape)
        .background(FerrexDesignTokens.Palette.PosterFallback)
        .then(
            art.targetIdentity?.let { identity ->
                Modifier
                    .testTag("media-art.${identity.focusKey}")
                    .semantics(mergeDescendants = true) {
                        this.contentDescription = contentDescription ?: identity.semanticLabel
                    }
            } ?: contentDescription?.let { description ->
                Modifier.semantics(mergeDescendants = true) {
                    this.contentDescription = description
                }
            } ?: Modifier,
        )

    when (visualState) {
        is MediaArtVisualState.Loaded -> ResolvedMediaArt(
            url = visualState.url,
            ready = resolution as? ImageResolution.Ready,
            imageLoader = imageLoader,
            contentDescription = contentDescription,
            modifier = baseModifier,
            contentScale = art.treatment.fitPolicy.contentScale(),
            alignment = art.treatment.cropPolicy?.focalPoint?.toAlignment() ?: Alignment.Center,
            badges = if (showPlaceholderText) visualState.screenshotLabels else emptyList(),
            imageBinding = imageBinding,
            imageState = imageState,
            displayToken = displayToken,
        )
        is MediaArtVisualState.Placeholder -> if (!showPlaceholderText) Box(modifier = baseModifier) else if (compactMissing) FerrexCompactMissingPoster(baseModifier) else {
            ImageStatePlaceholder(label = visualState.label, badges = visualState.screenshotLabels, modifier = baseModifier,
                compactStatus = placeholderRole == MediaArtPlaceholderRole.CompactStatus)
        }
    }
}

private fun Modifier.mediaArtHeightBounds(art: MediaArtObject): Modifier {
    val min = art.displaySize.minHeightDp?.dp
    val max = art.displaySize.maxHeightDp?.dp
    return if (min != null || max != null) {
        this.heightIn(min = min ?: 0.dp, max = max ?: androidx.compose.ui.unit.Dp.Infinity)
    } else {
        this
    }
}

private fun Modifier.mediaArtGrounding(
    grounding: MediaArtGrounding,
    shape: Shape,
): Modifier = when (grounding) {
    MediaArtGrounding.Flat -> this
    MediaArtGrounding.CardObject -> this.shadow(
        elevation = FerrexDesignTokens.Focus.TvRestingBorder,
        shape = shape,
        clip = false,
    )
    MediaArtGrounding.TheaterPlateContactShadow -> this.shadow(
        elevation = FerrexDesignTokens.Focus.TvFocusedElevation,
        shape = shape,
        clip = false,
    )
}

/** The caller supplies an explicitly missing poster slot; this component never resolves an image. */
@Composable
fun FerrexCompactMissingPoster(modifier: Modifier = Modifier, contentDescription: String? = null) {
    Box(modifier.clip(RoundedCornerShape(2.dp)).background(ModernBrowseTheme.Drawer).semantics {
        stateDescription = "Missing artwork"
        this.contentDescription = contentDescription ?: "Missing poster"
    }, contentAlignment = Alignment.Center) {
        BrowseIcon("image", size = 20.dp, tint = ModernBrowseTheme.Muted)
    }
}

/** Approved TV-only copy for an explicitly missing 44x66dp poster; the caller owns the slot. */
@Composable
fun FerrexCompactTvMissingPoster(modifier: Modifier = Modifier, contentDescription: String = "Missing poster") {
    CompactMissingPoster("No\nposter", 2.dp, modifier, contentDescription)
}

@Composable
private fun CompactMissingPoster(label: String, inset: Dp, modifier: Modifier, contentDescription: String?) {
    Box(modifier.clip(RoundedCornerShape(2.dp)).background(ModernBrowseTheme.Drawer).semantics {
        stateDescription = "Missing artwork"
        contentDescription?.let { this.contentDescription = it }
    }, contentAlignment = Alignment.Center) {
        Text(label, modifier = Modifier.padding(inset),
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 10.sp, lineHeight = 13.sp),
            color = ModernBrowseTheme.Muted, textAlign = TextAlign.Center, maxLines = 2)
    }
}

private fun MediaArtFitPolicy.contentScale(): ContentScale = when (this) {
    MediaArtFitPolicy.Contain -> ContentScale.Fit
    MediaArtFitPolicy.ArtDirectedCrop -> ContentScale.Crop
}

private fun com.ferrex.android.core.mediaart.MediaArtFocalPoint.toAlignment(): Alignment = when {
    y < 0.4f -> Alignment.TopCenter
    y > 0.6f -> Alignment.BottomCenter
    x < 0.4f -> Alignment.CenterStart
    x > 0.6f -> Alignment.CenterEnd
    else -> Alignment.Center
}

private fun defaultFallbackLabel(category: BrowseImageCategory): String = when (category) {
    BrowseImageCategory.Poster -> "No poster"
    BrowseImageCategory.Profile -> "No profile image"
    BrowseImageCategory.Backdrop -> "No backdrop"
    BrowseImageCategory.Episode -> "No still"
}

@Composable
private fun ResolvedMediaArt(
    url: String,
    ready: ImageResolution.Ready?,
    imageLoader: ImageLoader,
    contentDescription: String?,
    modifier: Modifier,
    contentScale: ContentScale,
    alignment: Alignment,
    badges: List<String>,
    imageBinding: MediaArtImageBinding?,
    imageState: MediaArtImageState?,
    displayToken: Any?,
) {
    val owner = LocalImageDelivery.current
    val display = remember(owner, imageLoader, ready?.key, ready?.token, url) {
        if (owner != null && ready != null && ready.url == url) owner.Display(ready) else null
    }
    DisposableEffect(display) { onDispose { display?.dispose() } }
    val attempt = display?.attempt ?: 0
    val observer: ((AsyncImagePainter.State) -> Unit)? = if (imageState == null || imageBinding == null || displayToken == null) null else {
        var decoded by remember(imageLoader, imageBinding.identity, attempt) { mutableStateOf<AsyncImagePainter.State?>(null) }
        LaunchedEffect(imageState, imageBinding, displayToken, decoded) { imageState.bind(imageBinding, decoded, imageLoader, displayToken) }
        val callback: (AsyncImagePainter.State) -> Unit = { state ->
            decoded = state
            imageState.bind(imageBinding, state, imageLoader, displayToken)
        }
        callback
    }
    Box(modifier = modifier) {
        // Reset only this failed painter. The immutable URL and Coil cache key stay stable.
        key(display, attempt) {
            AsyncImage(
                model = url,
                imageLoader = imageLoader,
                contentDescription = contentDescription,
                contentScale = contentScale,
                alignment = alignment,
                modifier = Modifier.fillMaxSize(),
                onState = { state ->
                    if (display?.accepts(attempt) != false) {
                        observer?.invoke(state)
                        if (state is AsyncImagePainter.State.Error) display?.error(attempt, state.result.throwable)
                        if (state is AsyncImagePainter.State.Success) display?.success(attempt)
                    }
                },
            )
        }
        if (display?.failed == true) {
            FerrexCompactMissingPoster(Modifier.fillMaxSize(), contentDescription ?: "Image unavailable")
        }
        MediaArtBadges(badges = badges)
    }
}

@Composable
private fun MediaArtBadges(badges: List<String>) {
    val visibleBadges = badges.filter { it.isNotBlank() }.distinct().take(3)
    if (visibleBadges.isEmpty()) return

    val style = MaterialTheme.typography.labelSmall
    Box(Modifier.padding(FerrexDesignTokens.Space.Xs)) {
        Column(horizontalAlignment = Alignment.Start) {
            visibleBadges.forEach { badge ->
                Text(
                    modifier = Modifier
                        .padding(bottom = 3.dp)
                        .background(MaterialTheme.colorScheme.secondaryContainer, FerrexDesignTokens.Shapes.Pill)
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                    text = badge,
                    style = style,
                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                    maxLines = 1,
                )
            }
        }
    }
}

/** One measured label for missing art, including short Search slots at native large text sizes. */
@Composable
internal fun FerrexMissingArtPlaceholder(label: String, modifier: Modifier = Modifier, contentDescription: String? = null) {
    FerrexCompactArtPlaceholder(label, modifier, contentDescription, compactLabel = "No\nart", stateLabel = "Missing artwork",
        maxLines = 2, wholeWordsOnly = true)
}

/** Fit status text to the actual art slot without changing font scale or the underlying image state. */
@Composable
internal fun FerrexCompactArtPlaceholder(
    label: String,
    modifier: Modifier = Modifier,
    contentDescription: String? = null,
    compactLabel: String? = null,
    stateLabel: String? = null,
    maxLines: Int = Int.MAX_VALUE,
    wholeWordsOnly: Boolean = false,
) {
    val measurer = rememberTextMeasurer()
    val style = MaterialTheme.typography.bodySmall
    BoxWithConstraints(
        modifier.background(MaterialTheme.colorScheme.surfaceVariant).padding(6.dp).semantics(mergeDescendants = true) {
            stateLabel?.let { stateDescription = it }
            contentDescription?.let { this.contentDescription = it }
        },
        contentAlignment = Alignment.Center,
    ) {
        val textConstraints = constraints.copy(minWidth = 0, minHeight = 0)
        val visibleLabel = listOfNotNull(label, compactLabel).firstOrNull {
            !measurer.measure(it, style, constraints = textConstraints, maxLines = maxLines).hasVisualOverflow &&
                (!wholeWordsOnly || it.split(' ', '\n', '\t', '\r').filter(String::isNotEmpty).all { word ->
                    measurer.measure(word, style, softWrap = false, maxLines = 1).size.width <= textConstraints.maxWidth
                })
        } ?: "—"
        Text(
            text = visibleLabel,
            modifier = Modifier.clearAndSetSemantics { text = AnnotatedString(label) },
            style = style,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            maxLines = maxLines,
        )
    }
}

@Composable
private fun ImageStatePlaceholder(
    label: String,
    badges: List<String>,
    modifier: Modifier,
    compactStatus: Boolean = false,
) {
    if (badges.singleOrNull() == "Missing artwork") {
        FerrexMissingArtPlaceholder(label, modifier)
        return
    }
    if (compactStatus) {
        // A small entity cover has one status line. Keep the complete failure/retry detail accessible.
        Box(modifier.background(MaterialTheme.colorScheme.surfaceVariant).semantics(mergeDescendants = true) {
            stateDescription = label
        }, contentAlignment = Alignment.Center) {
            Text(badges.firstOrNull() ?: label, modifier = Modifier.padding(FerrexDesignTokens.Space.Xs),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
        }
        return
    }
    Column(
        modifier = modifier.background(MaterialTheme.colorScheme.surfaceVariant),
    ) {
        Box(Modifier.fillMaxWidth()) {
            MediaArtBadges(badges = badges)
        }
        Box(Modifier.fillMaxWidth().weight(1f).padding(12.dp), contentAlignment = Alignment.Center) {
            Text(
                text = label,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
    }
}
