package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed

import androidx.compose.foundation.background
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.PosterOnlyIidFallback
import com.ferrex.android.core.image.TmdbImageFallbackPolicy
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaRailIdentityResolver
import com.ferrex.android.core.mediaart.MediaRailItemIdentity
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.tvCompactFocusViewport
import com.ferrex.android.ui.theme.TvFocusTreatmentRole
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.android.ui.components.FerrexCompactTvMissingPoster
import com.ferrex.android.ui.components.FerrexImageFallback
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme

@Composable
internal fun TvPosterRow(
    title: String?,
    supportingText: String,
    entries: List<TvPosterEntry>,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    surfaceKey: String,
    autoFocus: Boolean,
    onSelect: (TvPosterEntry) -> Unit,
    wide: Boolean = false,
) {
    if (entries.isEmpty()) return
    val railItems = remember(surfaceKey, entries) {
        entries.zip(
            MediaRailIdentityResolver.assign(
                railKey = surfaceKey,
                stableIds = entries.map { it.stableKey },
            ),
        ).map { (entry, identity) -> TvRailPosterItem(entry, identity) }
    }
    val keys = railItems.map { it.identity.renderKey }
    val requesters = remember(keys) { keys.associateWith { FocusRequester() } }
    val restoredKey = keys.firstOrNull()?.let { fallback ->
        focusRestorer.restoreItem(surfaceKey, keys, fallback)
    }
    val focusAllowed = LocalTvFocusAllowed.current
    LaunchedEffect(focusAllowed, autoFocus, restoredKey, keys) {
        if (focusAllowed && autoFocus && restoredKey != null) {
            runCatching { requesters[restoredKey]?.requestFocus() }
        }
    }
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
    ) {
        title?.let { TvSectionHeader(it) }
        supportingText.takeIf { it.isNotBlank() }?.let {
            TvCompactText(it, maxLines = 2)
        }
        BoxWithConstraints(Modifier.fillMaxWidth()) {
        val posterWidth = (maxWidth - TvCompactGeometry.gridGap * 9 - TvCompactGeometry.focusGutter * 2) / 10
        LazyRow(
            horizontalArrangement = Arrangement.spacedBy(if (wide) 16.dp else TvCompactGeometry.gridGap),
            contentPadding = PaddingValues(TvCompactGeometry.focusGutter + TvCompactGeometry.focusViewportInset),
            modifier = Modifier
                .fillMaxWidth()
                .tvCompactFocusViewport()
                .testTag(FerrexQaTags.Tv.surface(surfaceKey))
                .focusGroup(),
        ) {
            items(railItems, key = { it.identity.focusKey }) { railItem ->
                val entry = railItem.entry
                val itemKey = railItem.identity.renderKey
                TvPosterCard(
                    entry = entry,
                    imageResolutions = imageResolutions,
                    imageLoader = imageLoader,
                    scope = scope,
                    focusRequester = requesters[itemKey],
                    semanticLabel = railItem.identity.semanticLabel(entry.title),
                    onFocused = { focusRestorer.record(surfaceKey, itemKey) },
                    onSelect = { onSelect(entry) },
                    modifier = Modifier.width(if (wide) TvCompactGeometry.continueWidth else posterWidth),
                    density = if (wide) TvPosterCardDensity.Continue else TvPosterCardDensity.Standard,
                    testTag = FerrexQaTags.Tv.poster(surfaceKey, itemKey),
                )
            }
        }
        }
    }
}

@Composable
internal fun TvPosterCard(
    entry: TvPosterEntry,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRequester: FocusRequester?,
    semanticLabel: String = entry.title,
    onFocused: () -> Unit,
    onSelect: () -> Unit,
    modifier: Modifier = Modifier,
    density: TvPosterCardDensity = TvPosterCardDensity.Standard,
    testTag: String? = null,
    enabled: Boolean = true,
) {
    TvFocusableSurface(
        onClick = onSelect,
        semanticLabel = entry.contentDescription(semanticLabel, entry.actionLabel),
        modifier = modifier,
        focusRequester = focusRequester,
        minHeight = density.minHeight,
        focusTreatmentRole = density.focusTreatmentRole,
        contentPadding = density.contentPadding,
        testTag = testTag,
        onFocused = onFocused,
        enabled = enabled,
        compact = true,
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        containerShape = RectangleShape,
    ) {
        when (density) {
            TvPosterCardDensity.Standard -> StandardTvPosterCardContent(
                entry = entry,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
            )
            TvPosterCardDensity.DenseGrid -> DenseTvPosterCardContent(
                entry = entry,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
            )
            TvPosterCardDensity.Continue -> ContinueTvPosterCardContent(entry, imageResolutions, imageLoader, scope)
        }
    }
}

@Composable
private fun StandardTvPosterCardContent(
    entry: TvPosterEntry,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        if (entry.artworkNotLoaded) PosterPlaceholder("Artwork not loaded") else Poster(
            imageKey = entry.imageKey,
            title = entry.title,
            fallbackPath = entry.publicFallbackPath,
            imageResolutions = imageResolutions,
            imageLoader = imageLoader,
            scope = scope,
        )
        TvPosterCaption(entry, showTertiary = true)
    }
}

@Composable
private fun DenseTvPosterCardContent(
    entry: TvPosterEntry,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
) {
    Column(
        modifier = Modifier.fillMaxWidth(),
    ) {
        if (entry.artworkNotLoaded) PosterPlaceholder("Artwork not loaded") else Poster(
            imageKey = entry.imageKey,
            title = entry.title,
            fallbackPath = entry.publicFallbackPath,
            imageResolutions = imageResolutions,
            imageLoader = imageLoader,
            scope = scope,
        )
        TvPosterCaption(entry, showTertiary = false)
    }
}

@Composable
private fun TvPosterCaption(entry: TvPosterEntry, showTertiary: Boolean) {
    Spacer(Modifier.height(6.dp))
    TvCompactText(entry.title, TvCompactTextRole.CardTitle, Modifier.heightIn(min = 32.dp), maxLines = 2)
    Spacer(Modifier.height(3.dp))
    TvCompactText(entry.subtitle, TvCompactTextRole.Metadata, maxLines = 1)
    if (showTertiary) entry.tertiary?.let {
        Spacer(Modifier.height(3.dp))
        TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 1)
    }
}

@Composable
private fun ContinueTvPosterCardContent(
    entry: TvPosterEntry,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.fillMaxWidth().height(TvCompactGeometry.wideBackdropHeight)) {
            TvBackdrop(entry.backdropKey, entry.title, entry.backdropFallbackPath, imageResolutions, imageLoader, scope,
                Modifier.fillMaxSize())
            entry.progressFraction?.takeIf { it.isFinite() && it in 0f..1f }?.let { progress ->
                Canvas(Modifier.fillMaxWidth().height(2.dp).align(Alignment.BottomCenter)) {
                    drawRect(ModernBrowseTheme.DetailsAction)
                    drawRect(ModernBrowseTheme.Teal, size = size.copy(width = size.width * progress))
                }
            }
        }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            TvCompactText(entry.title, TvCompactTextRole.ContinueTitle, Modifier.weight(1f), maxLines = 2)
            if (entry.playbackLabel != null) {
                Spacer(Modifier.width(6.dp))
                Canvas(Modifier.width(12.dp).height(12.dp)) {
                    drawPath(Path().apply {
                        moveTo(size.width * .25f, size.height * .1f)
                        lineTo(size.width * .85f, size.height * .5f)
                        lineTo(size.width * .25f, size.height * .9f)
                        close()
                    }, ModernBrowseTheme.Text)
                }
            }
        }
        TvCompactText(entry.playbackLabel ?: listOfNotNull(entry.subtitle.takeIf { it.isNotBlank() }, entry.tertiary).joinToString(" · "),
            TvCompactTextRole.Body, maxLines = 2)
    }
}

@Composable
internal fun Poster(
    imageKey: ImageRequestKey?,
    title: String,
    fallbackPath: String?,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    shape: Shape = TvCompactGeometry.artShape,
    compactMissingPoster: Boolean = false,
) {
    if (imageKey == null && compactMissingPoster) {
        FerrexCompactTvMissingPoster(
            modifier = Modifier.fillMaxWidth().aspectRatio(FerrexDesignTokens.Poster.AspectRatio),
        )
        return
    }
    if (imageKey == null || imageLoader == null) {
        PosterPlaceholder(if (imageKey == null) "No poster" else "Images unavailable", shape)
        return
    }
    val resolution = imageResolutions[imageKey]
    FerrexAsyncImage(
        resolution = resolution,
        imageLoader = imageLoader,
        contentDescription = title,
        category = imageKey.category,
        shape = shape,
        fallback = if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) {
            runtimeFallback(scope.canonicalServerUrl, imageKey, fallbackPath)
        } else {
            null
        },
    )
}

@Composable
internal fun PosterPlaceholder(label: String, shape: Shape = TvCompactGeometry.artShape) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(FerrexDesignTokens.Poster.AspectRatio)
            .background(FerrexDesignTokens.Palette.PosterFallback, shape),
        contentAlignment = Alignment.Center,
    ) {
        TvCompactText(label, TvCompactTextRole.Body)
    }
}

internal fun ContinueWatchingCard.toPosterEntry(): TvPosterEntry = TvPosterEntry(
    stableKey = stableKey,
    title = title,
    subtitle = subtitle,
    tertiary = progressLabel,
    imageKey = imageKey,
    publicFallbackPath = null,
    route = route,
    badges = listOfNotNull(progressLabel?.takeIf { it.isNotBlank() }?.let { "Progress: $it" }),
)

internal fun LibraryMediaCard.toPosterEntry(): TvPosterEntry = TvPosterEntry(
    stableKey = stableKey,
    title = title,
    subtitle = subtitle,
    tertiary = libraryName,
    imageKey = imageKey,
    publicFallbackPath = publicFallbackPath,
    route = route,
    libraryName = libraryName,
    badges = listOf(route.mediaType.displayName),
    backdropKey = backdropKey,
    backdropFallbackPath = backdropFallbackPath,
)

internal fun runtimeFallback(
    serverUrl: String,
    key: ImageRequestKey,
    publicFallbackPath: String?,
): FerrexImageFallback? {
    val iidUrl = PosterOnlyIidFallback.url(serverUrl, key)
    val tmdbUrl = TmdbImageFallbackPolicy.publicCdnUrl(
        publicPath = publicFallbackPath,
        category = key.category,
        productCopyAllowsPublicCdn = PRODUCT_COPY_ALLOWS_PUBLIC_CDN_IMAGES,
    )
    return when {
        iidUrl != null -> FerrexImageFallback(iidUrl, "Poster IID fallback")
        tmdbUrl != null -> FerrexImageFallback(tmdbUrl, "TMDB fallback")
        else -> null
    }
}

internal data class TvPosterEntry(
    val stableKey: String,
    val title: String,
    val subtitle: String,
    val tertiary: String?,
    val imageKey: ImageRequestKey?,
    val publicFallbackPath: String?,
    val route: MediaRouteArgs?,
    val libraryName: String? = null,
    val badges: List<String> = emptyList(),
    val backdropKey: ImageRequestKey? = null,
    val backdropFallbackPath: String? = null,
    val artworkNotLoaded: Boolean = false,
    val actionLabel: String = "Open",
    val playbackLabel: String? = null,
    val progressFraction: Float? = null,
)

internal enum class TvPosterCardDensity {
    Standard,
    DenseGrid,
    Continue,
}

internal fun TvPosterEntry.contentDescription(
    semanticLabel: String,
    actionLabel: String = "Open",
): String = buildList {
    add(semanticLabel.takeIf { it.isNotBlank() } ?: title)
    subtitle.takeIf { it.isNotBlank() }?.let(::add)
    libraryName?.takeIf { it.isNotBlank() }?.let { add("Library: $it") }
    if (libraryName == null) tertiary?.takeIf { it.isNotBlank() }?.let(::add)
    badges.filter { it.isNotBlank() }.forEach(::add)
    add("Action: $actionLabel")
}.distinct().joinToString(". ")

internal val TvPosterCardDensity.minHeight
    get() = when (this) {
        TvPosterCardDensity.Standard, TvPosterCardDensity.DenseGrid, TvPosterCardDensity.Continue -> 0.dp
    }

internal val TvPosterCardDensity.focusTreatmentRole
    get() = when (this) {
        TvPosterCardDensity.Standard,
        TvPosterCardDensity.DenseGrid, TvPosterCardDensity.Continue -> TvFocusTreatmentRole.MediaArt
    }

internal val TvPosterCardDensity.contentPadding
    get() = when (this) {
        TvPosterCardDensity.Standard, TvPosterCardDensity.DenseGrid, TvPosterCardDensity.Continue -> PaddingValues(0.dp)
    }

internal data class TvRailPosterItem(
    val entry: TvPosterEntry,
    val identity: MediaRailItemIdentity,
)

internal const val PRODUCT_COPY_ALLOWS_PUBLIC_CDN_IMAGES = false
