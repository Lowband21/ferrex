package com.ferrex.android.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import coil.compose.AsyncImage
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.mediaart.*
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Touch-native card layouts for phone Theater Plate media surfaces. */
enum class MobileMediaCardLayout {
    Hero,
    Rail,
    CompactRail,
    Grid,
    DenseGrid,
    ;

    val horizontal: Boolean get() = this == Hero

    val titleMaxLines: Int
        get() = when (this) {
            Hero -> 2
            Rail,
            Grid -> 2
            CompactRail,
            DenseGrid -> 1
        }

    val subtitleMaxLines: Int
        get() = when (this) {
            Hero -> 2
            Rail,
            Grid -> 2
            CompactRail,
            DenseGrid -> 1
        }

    val metadataMaxLines: Int
        get() = when (this) {
            DenseGrid -> 1
            else -> 2
        }

    val visibleBadgeLimit: Int
        get() = when (this) {
            DenseGrid -> 2
            else -> 5
        }

    val showsActionBadge: Boolean get() = this != DenseGrid

    val copyGap: Dp
        get() = when (this) {
            DenseGrid -> FerrexDesignTokens.Space.Xxs
            else -> FerrexDesignTokens.Space.Xs
        }
}

enum class MobileMediaWatchState(val label: String) {
    Unknown("Watch state unavailable"),
    Unwatched("Unwatched"),
    InProgress("In progress"),
    Watched("Watched"),
}

@Immutable
data class MobileMediaCardState(
    val progressFraction: Float? = null,
    val progressLabel: String? = null,
    val watchState: MobileMediaWatchState? = null,
    val artworkLabels: List<String> = emptyList(),
    val actionLabel: String? = null,
    val actionRole: FerrexActionRole = FerrexActionRole.Primary,
    val enabled: Boolean = true,
) {
    init {
        require(progressFraction == null || progressFraction in 0f..1f) { "Progress must be normalized" }
    }

    val visibleBadges: List<String> = buildList {
        watchState?.takeIf { it != MobileMediaWatchState.Unknown }?.let { add(it.label) }
        progressLabel?.takeIf { it.isNotBlank() }?.let { add(it) }
        artworkLabels.filter { it.isNotBlank() }.forEach(::add)
        actionLabel?.takeIf { it.isNotBlank() }?.let { add("Action: $it") }
        if (!enabled) add("Unavailable")
    }.distinct()

    fun contentDescription(
        title: String,
        subtitle: String?,
        metadata: String?,
    ): String = buildList {
        add(title)
        subtitle?.takeIf { it.isNotBlank() }?.let(::add)
        metadata?.takeIf { it.isNotBlank() }?.let(::add)
        visibleBadges.forEach(::add)
    }.joinToString(". ")
}

object MobileMediaCardPresenter {
    fun state(
        art: MediaArtObject,
        resolution: ImageResolution?,
        fallback: MediaArtFallback?,
        progressFraction: Float? = null,
        progressLabel: String? = null,
        watchState: MobileMediaWatchState? = inferredWatchState(progressFraction),
        actionLabel: String? = null,
        actionRole: FerrexActionRole = FerrexActionRole.Primary,
        enabled: Boolean = true,
    ): MobileMediaCardState = MobileMediaCardState(
        progressFraction = progressFraction?.coerceIn(0f, 1f),
        progressLabel = progressLabel,
        watchState = watchState,
        artworkLabels = artworkLabels(art, resolution, fallback),
        actionLabel = actionLabel,
        actionRole = actionRole,
        enabled = enabled,
    )

    fun artworkLabels(
        art: MediaArtObject,
        resolution: ImageResolution?,
        fallback: MediaArtFallback?,
    ): List<String> = MediaArtVisualState.from(art, resolution, fallback).screenshotLabels

    fun inferredWatchState(progressFraction: Float?): MobileMediaWatchState? = when {
        progressFraction == null -> null
        progressFraction >= 0.95f -> MobileMediaWatchState.Watched
        progressFraction > 0f -> MobileMediaWatchState.InProgress
        else -> MobileMediaWatchState.Unwatched
    }
}

/** Source043 uses compact copy below the artwork, without another card shell or action badges. */
@Composable
fun FerrexMobileMediaCard(
    title: String,
    subtitle: String?,
    metadata: String?,
    art: MediaArtObject,
    resolution: ImageResolution?,
    imageLoader: ImageLoader?,
    serverUrl: String,
    modifier: Modifier = Modifier,
    density: FerrexStageDensityFamily = FerrexStageDensityFamily.Standard,
    layout: MobileMediaCardLayout = MobileMediaCardLayout.Rail,
    state: MobileMediaCardState? = null,
    fallbackPolicy: MediaArtFallbackPolicy = MediaArtFallbackPolicy(),
    testTag: String? = null,
    contentDescription: String? = null,
    onClick: (() -> Unit)? = null,
) {
    val fallback = remember(art, resolution, serverUrl, fallbackPolicy) {
        if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) {
            art.runtimeFallback(serverUrl, fallbackPolicy)
        } else null
    }
    val baseState = state ?: MobileMediaCardPresenter.state(art, resolution, fallback)
    val cardState = if (baseState.artworkLabels.isEmpty()) baseState.copy(artworkLabels = MobileMediaCardPresenter.artworkLabels(art, resolution, fallback)) else baseState
    val description = contentDescription ?: cardState.contentDescription(title, subtitle, metadata)
    Column(
        modifier = modifier
            .heightIn(min = 48.dp)
            .then(if (testTag == null) Modifier else Modifier.testTag(testTag))
            .then(if (onClick == null) Modifier else Modifier.clickable(
                enabled = cardState.enabled, role = Role.Button, onClick = onClick,
            ))
            .semantics(mergeDescendants = true) {
                this.contentDescription = description
                if (onClick != null) role = Role.Button
            },
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        MobileMediaArtwork(art, resolution, imageLoader, fallback, title)
        cardState.progressFraction?.let { MobileMediaProgressBar(it, cardState.progressLabel ?: "$title progress") }
        Text(
            title, modifier = Modifier.padding(top = 4.dp),
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.SemiBold),
            color = PhoneMediaColors.Primary, maxLines = layout.titleMaxLines, overflow = TextOverflow.Ellipsis,
        )
        listOfNotNull(subtitle?.takeIf(String::isNotBlank), metadata?.takeIf(String::isNotBlank)).distinct().forEach { copy ->
            Text(copy, style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 15.sp),
                color = PhoneMediaColors.Secondary, maxLines = layout.subtitleMaxLines, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** The complete real Continue row uses one wide artwork card per item, with no separate hero. */
@Composable
fun FerrexMobileContinueCard(
    title: String,
    subtitle: String?,
    art: MediaArtObject,
    resolution: ImageResolution?,
    imageLoader: ImageLoader?,
    serverUrl: String,
    state: MobileMediaCardState,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    testTag: String? = null,
) {
    val fallback = remember(art, resolution, serverUrl) {
        if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) art.runtimeFallback(serverUrl) else null
    }
    Column(
        modifier = modifier
            .heightIn(min = 48.dp)
            .then(if (testTag == null) Modifier else Modifier.testTag(testTag))
            .clickable(enabled = state.enabled, role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = state.copy(artworkLabels = MobileMediaCardPresenter.artworkLabels(art, resolution, fallback))
                    .contentDescription(title, subtitle, state.progressLabel)
            },
    ) {
        MobileMediaArtwork(art, resolution, imageLoader, fallback, title)
        state.progressFraction?.let { MobileMediaProgressBar(it, state.progressLabel ?: "$title progress") }
        Text(title, modifier = Modifier.padding(top = 7.dp),
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold),
            color = PhoneMediaColors.Primary, maxLines = 2, overflow = TextOverflow.Ellipsis)
        val copy = listOfNotNull(subtitle?.takeIf(String::isNotBlank), state.progressLabel?.takeIf(String::isNotBlank)).distinct().joinToString(" · ")
        if (copy.isNotBlank()) Text(copy, modifier = Modifier.padding(top = 3.dp),
            style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary,
            maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

/** Source044: full-width backdrop, overlapping poster, real metadata and independent actions. */
@Composable
fun FerrexMobileWideMediaCard(
    title: String,
    presentation: BrowseMediaPresentation?,
    subtitle: String?,
    poster: MediaArtObject,
    backdrop: MediaArtObject,
    posterResolution: ImageResolution?,
    backdropResolution: ImageResolution?,
    imageLoader: ImageLoader?,
    serverUrl: String,
    onDetails: (() -> Unit)?,
    onPlay: (() -> Unit)?,
    modifier: Modifier = Modifier,
    availability: String? = null,
    testTag: String? = null,
) {
    val posterFallback = remember(poster, posterResolution, serverUrl) {
        if (posterResolution is ImageResolution.Pending || posterResolution is ImageResolution.Failed) poster.runtimeFallback(serverUrl) else null
    }
    val metadata = presentation?.identityLine() ?: subtitle
    val genres = presentation?.genres?.asSequence()?.filter(String::isNotBlank)?.take(2)?.joinToString(" · ")
    val resolvedBackdrop = MediaArtVisualState.from(backdrop, backdropResolution)
    Surface(
        modifier = modifier.fillMaxWidth().then(if (testTag == null) Modifier else Modifier.testTag(testTag)),
        color = Color(0xFF111B23), contentColor = PhoneMediaColors.Primary,
        shape = RoundedCornerShape(4.dp), border = BorderStroke(1.dp, Color(0xFF293C44)),
    ) {
        Column {
            MobileMediaArtwork(
                backdrop.copy(displaySize = MediaArtDisplaySize(16f / 9f, 148f, 148f)),
                backdropResolution, imageLoader, null, "$title backdrop", Modifier.height(148.dp), cornerRadius = 0.dp,
            )
            Box {
                // Reuse the exact already-resolved backdrop and scoped Coil cache; no image API work.
                if (resolvedBackdrop is MediaArtVisualState.Loaded && imageLoader != null) {
                    AsyncImage(
                        model = resolvedBackdrop.url, imageLoader = imageLoader, contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.matchParentSize().clip(RoundedCornerShape(bottomStart = 4.dp, bottomEnd = 4.dp))
                            .graphicsLayer { scaleY = -1f; alpha = .42f }.blur(18.dp),
                    )
                }
                Box(Modifier.matchParentSize().background(Color(0xB80A1117)))
                Column(modifier = Modifier.padding(start = 12.dp, end = 12.dp, bottom = 6.dp)) {
                    Row(modifier = Modifier.heightIn(min = 74.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
                        // Measure beyond the64dp slot from its top, then overlap20dp above the seam.
                        Box(Modifier.width(56.dp).height(64.dp)) {
                            MobileMediaArtwork(poster, posterResolution, imageLoader, posterFallback, "$title poster",
                                Modifier.width(56.dp).wrapContentHeight(Alignment.Top, unbounded = true)
                                    .height(84.dp).offset(y = (-20).dp), cornerRadius = 2.dp)
                        }
                        Column(modifier = Modifier.weight(1f).padding(top = 9.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(title, style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, lineHeight = 21.sp),
                                color = PhoneMediaColors.Primary)
                            metadata?.takeIf(String::isNotBlank)?.let {
                                Text(it, style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 16.sp), color = PhoneMediaColors.Secondary)
                            }
                            genres?.takeIf(String::isNotBlank)?.let {
                                Text(it, style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 16.sp), color = PhoneMediaColors.Secondary)
                            }
                        }
                    }
                    presentation?.synopsis?.takeIf(String::isNotBlank)?.let {
                        Text(it, modifier = Modifier.padding(top = 10.dp, bottom = 4.dp).heightIn(min = 38.dp),
                            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 19.sp), color = PhoneMediaColors.Primary)
                    }
                    availability?.takeIf(String::isNotBlank)?.let {
                        Text(it, modifier = Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        MobileMediaCardAction("Play", "▶", Color(0xFFB77A53), "Play $title", onPlay)
                        MobileMediaCardAction("Details", "ⓘ", Color(0xFF1B343C), "Details for $title", onDetails)
                    }
                }
            }
        }
    }
}

@Composable
private fun MobileMediaCardAction(label: String, icon: String, color: Color, description: String, onClick: (() -> Unit)?) {
    Box(
        modifier = Modifier.heightIn(min = 48.dp).widthIn(min = 48.dp)
            .clickable(enabled = onClick != null, role = Role.Button) { onClick?.invoke() }
            .semantics(mergeDescendants = true) { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier.heightIn(min = 34.dp).background(color.copy(alpha = if (onClick == null) .4f else 1f), RoundedCornerShape(2.dp))
                .border(1.dp, Color(0xFF52656B), RoundedCornerShape(2.dp)).padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            Canvas(Modifier.size(16.dp)) {
                if (icon == "▶") {
                    drawPath(Path().apply { moveTo(size.width * .22f, size.height * .12f); lineTo(size.width * .88f, size.height * .5f); lineTo(size.width * .22f, size.height * .88f); close() }, PhoneMediaColors.Primary)
                } else {
                    drawCircle(PhoneMediaColors.Primary, radius = size.minDimension * .44f, style = Stroke(1.2.dp.toPx()))
                    drawCircle(PhoneMediaColors.Primary, radius = 1.dp.toPx(), center = Offset(size.width * .5f, size.height * .29f))
                    drawLine(PhoneMediaColors.Primary, Offset(size.width * .5f, size.height * .45f), Offset(size.width * .5f, size.height * .74f), strokeWidth = 1.3.dp.toPx())
                }
            }
            Text(label, style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp), color = PhoneMediaColors.Primary)
        }
    }
}

@Composable
fun <T> FerrexMobileMediaRail(
    railKey: String,
    title: String,
    items: List<T>,
    itemStableId: (T) -> String,
    density: FerrexStageDensityFamily,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    testTag: String? = null,
    contentDescription: String? = null,
    itemContent: @Composable (item: T, identity: MediaRailItemIdentity) -> Unit,
) {
    val identities = remember(railKey, items) { MediaRailIdentityResolver.assign(railKey, items.map(itemStableId)) }
    Column(modifier = modifier.fillMaxWidth().then(if (testTag == null) Modifier else Modifier.testTag(testTag))) {
        Text(title, modifier = Modifier.padding(vertical = 12.dp),
            style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, lineHeight = 24.sp), color = PhoneMediaColors.Primary)
        subtitle?.takeIf(String::isNotBlank)?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary) }
        LazyRow(modifier = Modifier.fillMaxWidth().semantics { this.contentDescription = contentDescription ?: "$title rail" },
            horizontalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(vertical = 3.dp)) {
            items(items.size, key = { identities[it].renderKey }) { index -> itemContent(items[index], identities[index]) }
        }
    }
}

@Composable
fun <T> FerrexMobileMediaGrid(
    gridKey: String,
    items: List<T>,
    itemStableId: (T) -> String,
    columns: GridCells,
    modifier: Modifier = Modifier,
    state: LazyGridState? = null,
    testTag: String? = null,
    contentDescription: String? = null,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    horizontalArrangement: Arrangement.Horizontal = Arrangement.spacedBy(10.dp),
    verticalArrangement: Arrangement.Vertical = Arrangement.spacedBy(16.dp),
    itemContent: @Composable (item: T, identity: MediaRailItemIdentity) -> Unit,
) {
    LazyVerticalGrid(
        columns = columns, state = state ?: rememberLazyGridState(),
        modifier = modifier.fillMaxWidth().then(if (testTag == null) Modifier else Modifier.testTag(testTag))
            .semantics { this.contentDescription = contentDescription ?: "Media grid. ${items.size} items." },
        contentPadding = contentPadding, horizontalArrangement = horizontalArrangement, verticalArrangement = verticalArrangement,
    ) {
        // Library/collection stable IDs are unique. Construct presentation identities only as cells compose.
        items(count = items.size, key = { itemStableId(items[it]) }) { index ->
            val item = items[index]
            itemContent(item, MediaRailItemIdentity(gridKey, itemStableId(item), 0))
        }
    }
}

@Composable
private fun MobileMediaArtwork(
    art: MediaArtObject,
    resolution: ImageResolution?,
    imageLoader: ImageLoader?,
    fallback: MediaArtFallback?,
    contentDescription: String,
    modifier: Modifier = Modifier,
    cornerRadius: Dp = 4.dp,
) {
    val clipped = modifier.clip(RoundedCornerShape(cornerRadius))
    if (imageLoader != null) {
        FerrexMediaArt(art, resolution, imageLoader, contentDescription, clipped, fallback)
    } else {
        Box(clipped.fillMaxWidth().aspectRatio(art.displaySize.aspectRatio)
            .heightIn(min = art.displaySize.minHeightDp?.dp ?: 0.dp, max = art.displaySize.maxHeightDp?.dp ?: Dp.Infinity)
            .background(FerrexDesignTokens.Palette.PosterFallback, RoundedCornerShape(4.dp)), contentAlignment = Alignment.Center) {
            Text(if (art.requestKey == null) art.fallbackLabel else "Images unavailable", modifier = Modifier.padding(8.dp),
                style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary, maxLines = 3)
        }
    }
}

@Composable
private fun MobileMediaProgressBar(progress: Float, label: String) {
    Box(Modifier.fillMaxWidth().height(2.dp).background(Color(0xFF33464B)).semantics { contentDescription = label }) {
        Box(Modifier.fillMaxWidth(progress.coerceIn(0f, 1f)).height(2.dp).background(PhoneMediaColors.Accent))
    }
}

/** Optional admitted cache facts; absent facts do not create synthetic metadata. */
private fun BrowseMediaPresentation.identityLine(): String? = buildList {
    year?.takeIf(String::isNotBlank)?.let(::add)
    runtimeMinutes?.takeIf { it > 0 }?.let { minutes ->
        add(if (minutes < 60) "${minutes}m" else "${minutes / 60}h ${minutes % 60}m")
    }
}.takeIf { it.isNotEmpty() }?.joinToString(" · ")

/** Shared modern text/accent palette, with the approved043 divider color. */
internal object PhoneMediaColors {
    val Primary = ModernBrowseTheme.Text
    val Secondary = ModernBrowseTheme.Muted
    val Accent = ModernBrowseTheme.Teal
    val Line = Color(0xFF30454B)
}
