package com.ferrex.android.tv.ui

import com.ferrex.android.ui.library.librarySweep
import com.ferrex.android.ui.library.LibraryCaption
import com.ferrex.android.ui.library.LibraryFactLine

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed

import com.ferrex.android.ui.connections.PosterShape
import com.ferrex.android.ui.connections.TurnablePoster
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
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
    listState: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
    enabled: (TvPosterEntry) -> Boolean = { true },
    /** The focused card while this row holds focus, then null. */
    onFocusedEntry: ((TvPosterEntry?) -> Unit)? = null,
    /** Opens the row's whole collection from a See all card after the last poster (poster rows only). */
    onSeeAll: (() -> Unit)? = null,
    rowTitle: String = title.orEmpty(),
    onRemoteKey: ((TvPosterEntry, android.view.KeyEvent) -> Boolean)? = null,
    onConnections: ((TvPosterEntry) -> Unit)? = null,
    placedLibraries: com.ferrex.android.ui.home.PersonalLibraries? = null,
) {
    if (entries.isEmpty()) return
    val seeAll = onSeeAll?.takeIf { !wide }
    val railItems = remember(surfaceKey, entries) {
        entries.zip(
            MediaRailIdentityResolver.assign(
                railKey = surfaceKey,
                stableIds = entries.map { it.stableKey },
            ),
        ).map { (entry, identity) -> TvRailPosterItem(entry, identity) }
    }
    val keys = railItems.filter { enabled(it.entry) }.map { it.identity.renderKey } +
        listOfNotNull(TvRailSeeAllKey.takeIf { seeAll != null })
    val requesters = remember(keys) { keys.associateWith { FocusRequester() } }
    // Focus history changes on every D-pad move anywhere on Home; read it only through this derived
    // value so the rail recomposes only when its own restore target changes.
    val restoredKey = remember(focusRestorer, surfaceKey, keys) {
        derivedStateOf { keys.firstOrNull()?.let { fallback -> focusRestorer.restoreItem(surfaceKey, keys, fallback) } }
    }.value
    val focusAllowed = LocalTvFocusAllowed.current
    val renderKeysByLazyKey = remember(railItems, seeAll != null) {
        railItems.associate { it.identity.focusKey to it.identity.renderKey } +
            listOfNotNull((TvRailSeeAllKey to TvRailSeeAllKey).takeIf { seeAll != null })
    }
    RestoreTvHomeRailFocus(listState, keys, restoredKey, focusAllowed && autoFocus,
        visibleKeys = { listState.layoutInfo.visibleItemsInfo.mapNotNull { renderKeysByLazyKey[it.key] } },
        reveal = { index ->
            val key = keys[index]
            listState.scrollToItem(if (key == TvRailSeeAllKey) railItems.size else railItems.indexOfFirst { it.identity.renderKey == key })
        },
        request = { key -> requesters[key]?.let { requester -> runCatching { requester.requestFocus(); true }.getOrDefault(false) } ?: false })
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
    ) {
        title?.let { TvSectionHeader(it) }
        supportingText.takeIf { it.isNotBlank() }?.let {
            TvCompactText(it, maxLines = 2)
        }
        BoxWithConstraints(Modifier.fillMaxWidth()) {
        // Inside Home the row metrics own every size; outside it (debug references) the authored fit applies.
        val base = LocalTvRowMetrics.current
        val music = remember(entries) { entries.all { it.placed?.kind?.startsWith("music.") == true } }
        val rowMetrics = if (base != null && music) base.copy(posterWidth = base.posterHeight) else base
        val columns = tvPosterColumns(maxWidth)
        val fittedWidth = (maxWidth - TvCompactGeometry.gridGap * (columns - 1) - TvCompactGeometry.focusGutter * 2) / columns
        val cardWidth = rowMetrics?.posterWidth?.tvPx() ?: fittedWidth
        val resumeWidth = rowMetrics?.resumeWidth?.tvPx() ?: TvCompactGeometry.continueWidth
        LazyRow(
            state = listState,
            horizontalArrangement = Arrangement.spacedBy(rowMetrics?.cardGap?.tvPx() ?: TvCompactGeometry.gridGap),
            contentPadding = rowMetrics?.let { PaddingValues(start = it.railStart.tvPx(), end = it.railEnd.tvPx()) }
                ?: TvCompactGeometry.homeRailPadding,
            modifier = Modifier
                .fillMaxWidth()
                .tvCompactFocusViewport()
                .testTag(FerrexQaTags.Tv.surface(surfaceKey))
                .then(if (onFocusedEntry != null) Modifier.onFocusChanged { if (!it.hasFocus) onFocusedEntry(null) } else Modifier)
                .focusGroup(),
        ) {
            items(railItems, key = { it.identity.focusKey }) { railItem ->
                val entry = railItem.entry
                val itemKey = railItem.identity.renderKey
                val active = enabled(entry)
                val remote = if (active && onRemoteKey != null) Modifier.onPreviewKeyEvent { event ->
                    onRemoteKey(entry, event.nativeKeyEvent)
                } else Modifier
                TurnablePoster(entry.title, onConnections?.takeIf { active && entry.route != null }
                    ?.let { links -> { links(entry) } }, onDetails = { onSelect(entry) },
                    identity = scope to (entry.route ?: entry.stableKey),
                    shape = if (wide) PosterShape.Landscape else PosterShape.Portrait,
                ) {
                    TvPosterCard(
                        entry = entry,
                        enabled = active,
                        posterResolution = imageResolutions.posterResolution(entry),
                        backdropResolution = imageResolutions.backdropResolution(entry),
                        imageLoader = imageLoader,
                        scope = scope,
                        focusRequester = requesters[itemKey],
                        semanticLabel = railItem.identity.semanticLabel(entry.title),
                        onFocused = { focusRestorer.record(surfaceKey, itemKey); onFocusedEntry?.invoke(entry) },
                        onSelect = { onSelect(entry) },
                        modifier = remote.width(if (wide) resumeWidth else cardWidth),
                        density = if (wide) TvPosterCardDensity.Continue else TvPosterCardDensity.Standard,
                        testTag = FerrexQaTags.Tv.poster(surfaceKey, itemKey),
                        rowMetrics = rowMetrics,
                        posterContent = entry.placed?.let { title ->
                            {
                                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                                    TvCompactText(title.title.take(1), TvCompactTextRole.CardTitle)
                                    if (placedLibraries != null && title.coverPath != null) {
                                        val art = if (title.kind.startsWith("music.")) Modifier.fillMaxWidth().aspectRatio(1f)
                                            else Modifier.fillMaxSize()
                                        com.ferrex.android.ui.home.CatalogCover(
                                            placedLibraries.browser, placedLibraries.screen.visit, title, art,
                                        )
                                    }
                                }
                            }
                        },
                    )
                }
            }
            if (seeAll != null) item(key = TvRailSeeAllKey) {
                TvSeeAllCard(rowTitle, seeAll, requesters[TvRailSeeAllKey], cardWidth, rowMetrics,
                    testTag = FerrexQaTags.Tv.action(surfaceKey, "see-all"),
                    onFocused = { focusRestorer.record(surfaceKey, TvRailSeeAllKey); onFocusedEntry?.invoke(null) })
            }
        }
        }
    }
}

/** A rail's See all card among its focus keys and lazy keys. Item keys never contain a space. */
internal const val TvRailSeeAllKey = "see all"

/**
 * The last card of a row with a whole collection behind it. It has a poster's art and caption slots,
 * so focus moving right off the last poster lands on a card like the others and the rail keeps its
 * height. It says "this row continues": a large chevron with its label on the art, which reads at
 * every caption tier, and no outline until focused, like a poster.
 */
@Composable
internal fun TvSeeAllCard(
    rowTitle: String,
    onClick: () -> Unit,
    focusRequester: FocusRequester?,
    width: Dp,
    m: TvRowMetrics?,
    testTag: String,
    enabled: Boolean = true,
    onFocused: () -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    TvFocusableSurface(
        onClick = onClick,
        enabled = enabled,
        semanticLabel = if (rowTitle.isBlank()) "See all" else "See all $rowTitle",
        modifier = Modifier.width(width),
        focusRequester = focusRequester,
        minHeight = TvPosterCardDensity.Standard.minHeight,
        focusTreatmentRole = TvPosterCardDensity.Standard.focusTreatmentRole,
        contentPadding = TvPosterCardDensity.Standard.contentPadding,
        testTag = testTag,
        onFocused = onFocused,
        compact = true,
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        containerShape = RectangleShape,
        showFocusDecoration = false,
        onFocusStateChanged = { focused = it },
    ) {
        val ink = if (focused) ModernBrowseTheme.Text else ModernBrowseTheme.Muted
        Column(Modifier.width(width)) {
            Box(Modifier.fillMaxWidth()
                .then(if (m != null) Modifier.height(m.posterHeight.tvPx()) else Modifier.aspectRatio(FerrexDesignTokens.Poster.AspectRatio))
                .clip(TvCompactGeometry.artShape)
                .background(ModernBrowseTheme.Text.copy(alpha = if (focused) .14f else .08f))
                .then(if (focused) Modifier.border(m?.focusRing?.tvPx() ?: 1.5.dp, ModernBrowseTheme.Teal,
                    TvCompactGeometry.artShape) else Modifier),
                contentAlignment = Alignment.Center) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    com.ferrex.android.ui.components.BrowseIcon("down", Modifier.rotate(-90f),
                        size = m?.let { (it.posterWidth / 3).tvPx() } ?: 40.dp, tint = ink)
                    if (m != null) Text("See all", color = ink, style = tvRowTextStyle(m, TvCompactTextRole.CardTitle), maxLines = 1)
                    else Text("See all", color = ink, maxLines = 1)
                }
            }
            // Empty caption slots: the card is exactly a poster card's height.
            if (m != null && m.density.caption != TvRowCaption.None) Spacer(Modifier.height((m.captionGap + m.cardTitleLine).tvPx()))
            if (m != null && m.density.caption == TvRowCaption.TitleAndMetadata) Spacer(Modifier.height((m.captionLineGap + m.metadataLine).tvPx()))
        }
    }
}

@Composable
internal fun TvPosterCard(
    entry: TvPosterEntry,
    posterResolution: ImageResolution?,
    backdropResolution: ImageResolution?,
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
    artworkWidth: Dp? = null,
    rowMetrics: TvRowMetrics? = null,
    posterContent: (@Composable () -> Unit)? = null,
) {
    val imageResolutions = rememberEntryImages(entry, posterResolution, backdropResolution)
    var artFocused by remember { mutableStateOf(false) }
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
        showFocusDecoration = false,
        onFocusStateChanged = { artFocused = it },
    ) {
        when (density) {
            TvPosterCardDensity.Standard -> if (rowMetrics != null) RowTvPosterCardContent(
                entry, artFocused, imageResolutions, imageLoader, scope, rowMetrics, posterContent,
            ) else StandardTvPosterCardContent(
                entry = entry, focused = artFocused,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
            )
            TvPosterCardDensity.DenseGrid -> DenseTvPosterCardContent(
                entry = entry, focused = artFocused,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
                artworkWidth = artworkWidth,
                posterContent = posterContent,
            )
            TvPosterCardDensity.Continue -> TvResumeWideContent(entry, imageResolutions, imageLoader, scope, artFocused, rowMetrics)
        }
    }
}

@Composable
private fun StandardTvPosterCardContent(
    entry: TvPosterEntry,
    focused: Boolean,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Box(Modifier.fillMaxWidth().clip(TvCompactGeometry.artShape)
            .then(if (focused) Modifier.border(1.5.dp, ModernBrowseTheme.Teal, TvCompactGeometry.artShape) else Modifier)) {
            if (entry.artworkNotLoaded) PosterPlaceholder("Artwork not loaded") else Poster(
                imageKey = entry.imageKey, title = entry.title, fallbackPath = entry.publicFallbackPath,
                imageResolutions = imageResolutions, imageLoader = imageLoader, scope = scope,
            )
            // Progress sits on the art, as on Continue Watching; the caption never grows for it.
            entry.progressFraction?.takeIf { it.isFinite() && it in 0f..1f }?.let { progress ->
                Canvas(Modifier.fillMaxWidth().height(2.dp).align(Alignment.BottomCenter)) {
                    drawRect(ModernBrowseTheme.DetailsAction)
                    drawRect(ModernBrowseTheme.Progress, size = size.copy(width = size.width * progress))
                }
            }
        }
        TvPosterCaption(entry, titleLines = 1)
    }
}

/** Home rail card on the row metrics: exact art and caption slots, so every rail is one shelf tall. */
@Composable
private fun RowTvPosterCardContent(
    entry: TvPosterEntry,
    focused: Boolean,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    m: TvRowMetrics,
    posterContent: (@Composable () -> Unit)?,
) {
    Column(Modifier.width(m.posterWidth.tvPx())) {
        Box(Modifier.size(m.posterWidth.tvPx(), m.posterHeight.tvPx()).clip(TvCompactGeometry.artShape)
            .then(if (focused) Modifier.border(m.focusRing.tvPx(), ModernBrowseTheme.Teal, TvCompactGeometry.artShape) else Modifier)) {
            if (posterContent != null) posterContent()
            else if (entry.artworkNotLoaded) PosterPlaceholder("Artwork not loaded") else Poster(
                imageKey = entry.imageKey, title = entry.title, fallbackPath = entry.publicFallbackPath,
                imageResolutions = imageResolutions, imageLoader = imageLoader, scope = scope,
            )
            entry.progressFraction?.takeIf { it.isFinite() && it in 0f..1f }?.let { progress ->
                Canvas(Modifier.fillMaxWidth().height(2.dp).align(Alignment.BottomCenter)) {
                    drawRect(ModernBrowseTheme.DetailsAction)
                    drawRect(ModernBrowseTheme.Progress, size = size.copy(width = size.width * progress))
                }
            }
        }
        if (m.density.caption != TvRowCaption.None) {
            Spacer(Modifier.height(m.captionGap.tvPx()))
            Text(entry.title, Modifier.height(m.cardTitleLine.tvPx()), color = ModernBrowseTheme.Text,
                style = tvRowTextStyle(m, TvCompactTextRole.CardTitle), maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (m.density.caption == TvRowCaption.TitleAndMetadata) {
            Spacer(Modifier.height(m.captionLineGap.tvPx()))
            Text(entry.subtitle, Modifier.height(m.metadataLine.tvPx()), color = ModernBrowseTheme.Muted,
                style = tvRowTextStyle(m, TvCompactTextRole.Metadata), maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun DenseTvPosterCardContent(
    entry: TvPosterEntry,
    focused: Boolean,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    artworkWidth: Dp?,
    posterContent: (@Composable () -> Unit)?,
) {
    // Art narrower than its column sits at the column's start, and the caption starts at the same edge
    // and keeps the column's full width, which the column count sized for a complete details line.
    Column(Modifier.fillMaxWidth()) {
        Box(Modifier.then(if (artworkWidth == null) Modifier else Modifier.widthIn(max = artworkWidth))
            .fillMaxWidth().clip(TvCompactGeometry.artShape).librarySweep()
            .then(if (focused) Modifier.border(1.5.dp, ModernBrowseTheme.Teal, TvCompactGeometry.artShape) else Modifier)) {
            if (posterContent != null) posterContent()
            else if (entry.artworkNotLoaded) PosterPlaceholder("Artwork not loaded") else Poster(
                imageKey = entry.imageKey, title = entry.title, fallbackPath = entry.publicFallbackPath,
                imageResolutions = imageResolutions, imageLoader = imageLoader, scope = scope,
            )
        }
        Spacer(Modifier.height(TvDenseCaptionGap))
        TvCompactText(entry.title, TvCompactTextRole.CardTitle, Modifier.fillMaxWidth(), maxLines = 1)
        Spacer(Modifier.height(TvDenseCaptionLineGap))
        if (entry.libraryCaption != null) {
            LibraryFactLine(entry.subtitle, tvCompactTextStyle(TvCompactTextRole.Metadata), ModernBrowseTheme.Muted, Modifier.fillMaxWidth())
        } else TvCompactText(entry.subtitle, TvCompactTextRole.Metadata, Modifier.fillMaxWidth(), maxLines = 1)
    }
}

private val TvDenseCaptionGap = 6.dp
private val TvDenseCaptionLineGap = 3.dp

/**
 * The grid caption under a poster: one title line and one details line, the same on every card. The
 * lines are the drawn ones, which keep their floors when the app draws smaller ([tvUiScale] < 1).
 */
internal fun tvDenseCaptionHeight(density: Density, uiScale: Float = 1f): Dp = TvDenseCaptionGap + TvDenseCaptionLineGap +
    with(density) { (TvCompactTextRole.CardTitle.flooredLineSp(uiScale) + TvCompactTextRole.Metadata.flooredLineSp(uiScale)).sp.toDp() }

/** A fixed number of lines, so every card in a rail, and so the rail itself, has one height. */
@Composable
private fun TvPosterCaption(entry: TvPosterEntry, titleLines: Int) {
    Spacer(Modifier.height(6.dp))
    TvCompactText(entry.title, TvCompactTextRole.CardTitle, minLines = titleLines, maxLines = titleLines)
    Spacer(Modifier.height(3.dp))
    TvCompactText(entry.subtitle, TvCompactTextRole.Metadata, minLines = 1, maxLines = 1)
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
            .background(MaterialTheme.colorScheme.surfaceVariant, shape),
        contentAlignment = Alignment.Center,
    ) {
        TvCompactText(label, TvCompactTextRole.Body)
    }
}

/** This entry's own poster resolution; per-cell lookups keep card params independent of the whole map. */
internal fun Map<ImageRequestKey, ImageResolution>.posterResolution(entry: TvPosterEntry): ImageResolution? =
    entry.imageKey?.let { this[it] }

/** This entry's own backdrop resolution (Wide/Continue material reads only [TvPosterEntry.backdropKey]). */
internal fun Map<ImageRequestKey, ImageResolution>.backdropResolution(entry: TvPosterEntry): ImageResolution? =
    entry.backdropKey?.let { this[it] }

/**
 * The art composables index their map only by [TvPosterEntry.imageKey] (Poster) and
 * [TvPosterEntry.backdropKey] (TvBackdrop/TvWideMaterial), so this two-entry view yields identical
 * lookups. It keeps one instance until this entry's own keys or resolutions change, so a manifest
 * publish for other cards leaves this card's art subtree skippable.
 */
@Composable
internal fun rememberEntryImages(
    entry: TvPosterEntry,
    posterResolution: ImageResolution?,
    backdropResolution: ImageResolution?,
): Map<ImageRequestKey, ImageResolution> {
    val posterKey = entry.imageKey
    val backdropKey = entry.backdropKey
    return remember(posterKey, posterResolution, backdropKey, backdropResolution) {
        buildMap {
            if (posterKey != null && posterResolution != null) put(posterKey, posterResolution)
            if (backdropKey != null && backdropResolution != null) put(backdropKey, backdropResolution)
        }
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

/**
 * Immutable: [badges] always comes from listOf/listOfNotNull/emptyList and is never mutated, and the
 * other fields are value types, so Compose compares entries by equality and skips unchanged cards.
 */
@Immutable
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
    val channelId: String? = null,
    val channelBackdrop: com.ferrex.android.core.artwork.ArtworkVariant? = null,
    val libraryCaption: LibraryCaption? = null,
    val placed: com.ferrex.connectivity.CatalogTitle? = null,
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
    libraryCaption?.secondary?.let(::add)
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
