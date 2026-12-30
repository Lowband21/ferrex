package com.ferrex.android.ui.components

import com.ferrex.android.ui.library.librarySweep
import com.ferrex.android.ui.library.LibraryCaption
import com.ferrex.android.ui.library.LibraryFactLine
import com.ferrex.android.ui.library.LibraryWideFacts

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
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
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.zIndex
import coil.ImageLoader
import coil.compose.AsyncImage
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.home.ContinueDetailsAvailability
import com.ferrex.android.core.home.HomeContinueCaption
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.MediaArtImageState
import com.ferrex.android.core.library.ServerCacheScope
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
@OptIn(ExperimentalFoundationApi::class)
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
    alignTitleRows: Boolean = false,
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
    fitFacts: Boolean = false,
    posterContent: (@Composable (Modifier) -> Unit)? = null,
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
            .then(if (onClick == null) Modifier else Modifier.combinedClickable(
                enabled = cardState.enabled, role = Role.Button, onClick = onClick, onLongClick=onLongClick, onLongClickLabel=onLongClick?.let { "Select $title" },
            ))
            .semantics(mergeDescendants = true) {
                this.contentDescription = description
                if (onClick != null) role = Role.Button
            },
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        if (posterContent != null) posterContent(Modifier.fillMaxWidth().aspectRatio(2f / 3f))
        else MobileMediaArtwork(art, resolution, imageLoader, fallback, title, Modifier.librarySweep())
        cardState.progressFraction?.let { MobileMediaProgressBar(it, cardState.progressLabel ?: "$title progress") }
        Text(
            title, modifier = Modifier.padding(top = 4.dp),
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight(550)),
            // Peer cards reserve measured lines at the current font scale; single columns stay natural.
            color = PhoneMediaColors.Primary, minLines = if (alignTitleRows) layout.titleMaxLines else 1,
            maxLines = layout.titleMaxLines, overflow = TextOverflow.Ellipsis,
        )
        // Peer rows also keep one copy line when a card has none (a summary without a year), so
        // a row cannot shrink under the reader when its cards' summaries arrive.
        val copies = listOfNotNull(subtitle?.takeIf(String::isNotBlank), metadata?.takeIf(String::isNotBlank)).distinct()
        copies.ifEmpty { if (alignTitleRows) listOf("") else emptyList() }.forEach { copy ->
            val style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 15.sp)
            if (fitFacts) LibraryFactLine(copy, style, PhoneMediaColors.Secondary)
            else Text(copy, style = style,
                color = PhoneMediaColors.Secondary, maxLines = layout.subtitleMaxLines, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** A channel can share its programme artwork with a direct Resume card.
 * Keep its identity legible even when the TV layout has a single caption line. */
@Composable
internal fun ChannelArtworkLabel(modifier: Modifier = Modifier) {
    Text("Channel", modifier.padding(6.dp).background(ModernBrowseTheme.Canvas.copy(alpha = 0xDE / 255f), RoundedCornerShape(4.dp))
        .padding(horizontal = 6.dp, vertical = 2.dp),
        color = ModernBrowseTheme.Text, fontSize = 11.sp, lineHeight = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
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
    onPlay: (() -> Unit)? = null,
    playLabel: String? = null,
    resumeLabel: String? = null,
    channel: Boolean = false,
    channelBackdrop: com.ferrex.android.core.artwork.ArtworkVariant? = null,
    caption: HomeContinueCaption? = HomeContinueCaption(
        if (state.enabled) ContinueDetailsAvailability.Available else ContinueDetailsAvailability.Unavailable,
        subtitle,
    ),
) {
    val fallback = remember(art, resolution, serverUrl) {
        if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) art.runtimeFallback(serverUrl) else null
    }
    val progress = resumeLabel?.takeIf(String::isNotBlank) ?: state.progressLabel?.takeIf(String::isNotBlank)
    val unavailableBlocks = caption?.let { unavailableContinueCaptionBlocks(it, resumeLabel, state.progressLabel) }
    val lettermark = channel && channelBackdrop == null && fallback == null &&
        (art.requestKey == null || imageLoader == null || resolution is ImageResolution.Failed)
    Column(
        modifier = modifier
            .heightIn(min = 48.dp)
            .then(if (testTag == null) Modifier else Modifier.testTag(testTag))
            .clickable(enabled = state.enabled, role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                // An explicit channel backdrop owns its own image state. The
                // absent programme request says nothing about that override.
                val labels = if (channelBackdrop != null || lettermark) emptyList()
                    else MobileMediaCardPresenter.artworkLabels(art, resolution, fallback)
                val channelProgress = state.progressFraction?.takeIf { channel }?.let { "${(it * 100).toInt()}% watched" }
                contentDescription = state.copy(artworkLabels = labels)
                    .contentDescription(if (channel) "Channel · $title" else title, unavailableBlocks?.joinToString(". ") ?: subtitle,
                        (channelProgress ?: progress).takeIf { unavailableBlocks == null })
            },
    ) {
        Box {
            if (lettermark) com.ferrex.android.ui.artwork.ChannelCover(title,
                Modifier.fillMaxWidth().aspectRatio(art.displaySize.aspectRatio))
            else if (channelBackdrop == null) MobileMediaArtwork(art, resolution, imageLoader, fallback, title)
            else com.ferrex.android.ui.artwork.ArtworkImage(channelBackdrop, com.ferrex.android.core.artwork.ArtworkSlot.Backdrop,
                title, Modifier.fillMaxWidth().aspectRatio(art.displaySize.aspectRatio).clip(RoundedCornerShape(4.dp)), channelCover = true)
            if (channel) ChannelArtworkLabel(Modifier.align(Alignment.TopStart))
            state.progressFraction?.let {
                // Source043 overlays the 2dp progress strip on the bottom of the artwork.
                MobileMediaProgressBar(it, state.progressLabel ?: "$title progress", Modifier.align(Alignment.BottomCenter))
            }
        }
        // Source008 keeps the independent 48dp Play semantics above adjacent text. Approved051
        // starts unavailable captions below max(actual title height, Play extent); available
        // cards retain the 40dp minimum, with two title lines reserved as text scales.
        Row(Modifier.fillMaxWidth().padding(top = 7.dp)
            .heightIn(min = if (unavailableBlocks != null && onPlay != null) 48.dp else 40.dp).zIndex(1f), verticalAlignment = Alignment.Top) {
            Text(title, modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.2.sp, fontWeight = FontWeight(550)),
                color = PhoneMediaColors.Primary, minLines = 2, maxLines = 2, overflow = TextOverflow.Ellipsis)
            onPlay?.let { play ->
                Box(Modifier.width(48.dp).height(40.dp).wrapContentHeight(Alignment.Top, unbounded = true)
                    .height(48.dp).clickable(role = Role.Button, onClick = play)
                    .then(if (testTag == null) Modifier else Modifier.testTag("$testTag.play"))
                    .semantics { contentDescription = "${playLabel?.takeIf(String::isNotBlank) ?: "Play"} $title" },
                    contentAlignment = Alignment.TopEnd) {
                    Canvas(Modifier.padding(top = 2.dp).size(16.dp)) {
                        val triangle = Path().apply {
                            moveTo(size.width / 3f, size.height / 6f)
                            lineTo(size.width * 5f / 6f, size.height / 2f)
                            lineTo(size.width / 3f, size.height * 5f / 6f)
                            close()
                        }
                        drawPath(triangle, PhoneMediaColors.Primary, style = Stroke(width = 1.6.dp.toPx()))
                    }
                }
            }
        }
        if (unavailableBlocks != null) {
            unavailableBlocks.forEach { block ->
                Text(block, style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.8.sp),
                    color = PhoneMediaColors.Secondary)
            }
        } else {
            val copy = progress ?: subtitle?.takeIf(String::isNotBlank)
            copy?.let {
                Text(it, style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.8.sp),
                    color = PhoneMediaColors.Secondary, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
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
    imageScope: ServerCacheScope? = null,
    backdropKnown: Boolean = true,
    alignActionRows: Boolean = false,
    libraryCaption: LibraryCaption? = null,
    posterContent: (@Composable (Modifier) -> Unit)? = null,
) {
    val posterFallback = remember(poster, posterResolution, serverUrl) {
        if (posterResolution is ImageResolution.Pending || posterResolution is ImageResolution.Failed) poster.runtimeFallback(serverUrl) else null
    }
    val metadata = presentation?.identityLine() ?: subtitle
    val genres = presentation?.genres?.asSequence()?.filter(String::isNotBlank)?.take(2)?.joinToString(" · ")
    val resolvedBackdrop = MediaArtVisualState.from(backdrop, backdropResolution)
    val backdropAbsent = phoneWideBackdropIsAbsent(backdrop, backdropResolution, backdropKnown)
    val posterImageState = imageScope?.let { scope ->
        rememberMediaArtImageState(scope, imageLoader, enabled = backdropAbsent)
    }
    // Resolve exactly the URL selected by FerrexMediaArt, including its permitted fallback.
    // The parent may paint before that child rebinds, so all current inputs fence the seed.
    val displayedPosterUrl = (MediaArtVisualState.from(poster, posterResolution, posterFallback) as? MediaArtVisualState.Loaded)?.url
    val posterSeedArgb = phoneWidePosterSeedArgb(poster, posterResolution, displayedPosterUrl, posterImageState?.snapshot)
    Surface(
        modifier = modifier.fillMaxWidth().then(if (testTag == null) Modifier else Modifier.testTag(testTag)),
        color = ModernBrowseTheme.Card, contentColor = PhoneMediaColors.Primary,
        shape = RoundedCornerShape(4.dp), border = BorderStroke(1.dp, ModernBrowseTheme.CardLine),
    ) {
        Column {
            BoxWithConstraints(Modifier.fillMaxWidth().height(148.dp).librarySweep()) {
                // The source crops within the 148dp window itself. A forced 16:9 backing zooms
                // wider artwork before the window clips it; match the actual measured window.
                val windowAspectRatio = constraints.maxWidth.toFloat() / constraints.maxHeight
                if (backdropAbsent) {
                    PhoneWideMissingBackdrop(title, posterSeedArgb, Modifier.fillMaxSize())
                } else {
                    MobileMediaArtwork(
                        backdrop.copy(displaySize = MediaArtDisplaySize(windowAspectRatio, 148f, 148f)),
                        backdropResolution, imageLoader, null, "$title backdrop", Modifier.fillMaxSize(), cornerRadius = 0.dp,
                    )
                }
            }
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
                Box(Modifier.matchParentSize().background(ModernBrowseTheme.Canvas.copy(alpha = 0xB8 / 255f)))
                Column(modifier = Modifier.padding(start = 12.dp, end = 12.dp, bottom = 6.dp)) {
                    Row(modifier = Modifier.heightIn(min = 74.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
                        // Measure beyond the64dp slot from its top, then overlap20dp above the seam.
                        Box(Modifier.width(56.dp).height(64.dp)) {
                            val slot = Modifier.width(56.dp).wrapContentHeight(Alignment.Top, unbounded = true)
                                .height(84.dp).offset(y = (-20).dp)
                            if (posterContent != null) posterContent(slot)
                            else MobileMediaArtwork(poster, posterResolution, imageLoader, posterFallback, "$title poster",
                                slot, cornerRadius = 2.dp,
                                placeholderRole = MediaArtPlaceholderRole.CompactMissingPoster,
                                imageState = posterImageState)
                        }
                        Column(modifier = Modifier.weight(1f).padding(top = 9.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            val headingStyle = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, lineHeight = 21.sp)
                            Text(title, modifier = Modifier.librarySweep(underline = true), style = headingStyle,
                                color = PhoneMediaColors.Primary, minLines = if (alignActionRows) 2 else 1,
                                maxLines = if (alignActionRows) 2 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
                            if (libraryCaption != null) {
                                LibraryWideFacts(libraryCaption, title, headingStyle,
                                    MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 16.sp),
                                    PhoneMediaColors.Secondary, textHeight = 74.dp - 9.dp, gap = 4.dp,
                                    hasSecondLine = !genres.isNullOrBlank(), reserved = alignActionRows)
                            } else if (alignActionRows || !metadata.isNullOrBlank()) {
                                Text(metadata.orEmpty(), style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 16.sp),
                                    color = PhoneMediaColors.Secondary, minLines = 1,
                                    maxLines = if (alignActionRows) 1 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
                            }
                            if (libraryCaption == null && (alignActionRows || !genres.isNullOrBlank())) {
                                Text(genres.orEmpty(), style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 16.sp),
                                    color = PhoneMediaColors.Secondary, minLines = 1,
                                    maxLines = if (alignActionRows) 1 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                    // Multi-column rows reserve actual text lines, including absent metadata.
                    // Text measures these slots at the current font scale; single-column cards
                    // keep their natural height. Ellipsized Text retains its full semantics.
                    val synopsis = presentation?.synopsis?.takeIf(String::isNotBlank)
                    if (alignActionRows || synopsis != null) {
                        Text(synopsis.orEmpty(), modifier = Modifier.padding(top = 10.dp, bottom = 4.dp).heightIn(min = 38.dp),
                            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 19.sp), color = PhoneMediaColors.Primary,
                            minLines = if (alignActionRows) 3 else 1, maxLines = if (alignActionRows) 3 else Int.MAX_VALUE,
                            overflow = TextOverflow.Ellipsis)
                    }
                    if (alignActionRows || !availability.isNullOrBlank()) {
                        Text(availability.orEmpty(), modifier = Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodySmall,
                            color = PhoneMediaColors.Secondary, minLines = if (alignActionRows) 2 else 1,
                            maxLines = if (alignActionRows) 2 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        MobileMediaCardAction("Play", "▶", ModernBrowseTheme.PlayAction, "Play $title", onPlay, ModernBrowseTheme.Canvas)
                        MobileMediaCardAction("Details", "ⓘ", ModernBrowseTheme.DetailsAction, "Details for $title", onDetails)
                    }
                }
            }
        }
    }
}

@Composable
private fun MobileMediaCardAction(label: String, icon: String, color: Color, description: String, onClick: (() -> Unit)?, foreground: Color = PhoneMediaColors.Primary) {
    Box(
        modifier = Modifier.heightIn(min = 48.dp).widthIn(min = 48.dp)
            .clickable(enabled = onClick != null, role = Role.Button) { onClick?.invoke() }
            .semantics(mergeDescendants = true) { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier.heightIn(min = 34.dp).background(color.copy(alpha = if (onClick == null) .4f else 1f), RoundedCornerShape(2.dp))
                .border(1.dp, ModernBrowseTheme.BadgeLine, RoundedCornerShape(2.dp)).padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            Canvas(Modifier.size(16.dp)) {
                if (icon == "▶") {
                    drawPath(Path().apply { moveTo(size.width * .22f, size.height * .12f); lineTo(size.width * .88f, size.height * .5f); lineTo(size.width * .22f, size.height * .88f); close() }, foreground)
                } else {
                    drawCircle(PhoneMediaColors.Primary, radius = size.minDimension * .44f, style = Stroke(1.2.dp.toPx()))
                    drawCircle(PhoneMediaColors.Primary, radius = 1.dp.toPx(), center = Offset(size.width * .5f, size.height * .29f))
                    drawLine(PhoneMediaColors.Primary, Offset(size.width * .5f, size.height * .45f), Offset(size.width * .5f, size.height * .74f), strokeWidth = 1.3.dp.toPx())
                }
            }
            Text(label, style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp), color = foreground)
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
    headerActionLabel: String? = null,
    onHeaderAction: (() -> Unit)? = null,
    itemContent: @Composable (item: T, identity: MediaRailItemIdentity) -> Unit,
) {
    val identities = remember(railKey, items) { MediaRailIdentityResolver.assign(railKey, items.map(itemStableId)) }
    Column(modifier = modifier.fillMaxWidth().then(if (testTag == null) Modifier else Modifier.testTag(testTag))) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(title, modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold), color = PhoneMediaColors.Primary)
            if (headerActionLabel != null && onHeaderAction != null) {
                TextButton(onClick = onHeaderAction, modifier = Modifier.heightIn(min = 48.dp).widthIn(min = 48.dp)
                    .semantics { this.contentDescription = "$headerActionLabel $title" },
                    contentPadding = PaddingValues(horizontal = 8.dp)) {
                    Text(headerActionLabel, style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp), color = PhoneMediaColors.Accent)
                }
            }
        }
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
    placeholderRole: MediaArtPlaceholderRole = MediaArtPlaceholderRole.Default,
    imageState: MediaArtImageState? = null,
) {
    val shape = RoundedCornerShape(cornerRadius)
    val clipped = modifier.clip(shape)
    if (imageLoader != null) {
        FerrexMediaArt(art, resolution, imageLoader, contentDescription, clipped, fallback,
            shape = shape, placeholderRole = placeholderRole, imageState = imageState)
    } else {
        val sized = clipped.fillMaxWidth().aspectRatio(art.displaySize.aspectRatio)
            .heightIn(min = art.displaySize.minHeightDp?.dp ?: 0.dp, max = art.displaySize.maxHeightDp?.dp ?: Dp.Infinity)
        val compactMissing = placeholderRole == MediaArtPlaceholderRole.CompactMissingPoster &&
            art.treatment.category == BrowseImageCategory.Poster && art.requestKey == null && resolution == null && fallback == null
        if (compactMissing) {
            FerrexCompactMissingPoster(sized, contentDescription)
        } else {
            Box(sized.background(FerrexDesignTokens.Palette.PosterFallback, shape), contentAlignment = Alignment.Center) {
                Text(if (art.requestKey == null) art.fallbackLabel else "Images unavailable", modifier = Modifier.padding(8.dp),
                    style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary, maxLines = 3)
            }
        }
    }
}

@Composable
internal fun MobileMediaProgressBar(progress: Float, label: String, modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().height(2.dp).background(ModernBrowseTheme.Track).semantics { contentDescription = label }) {
        Box(Modifier.fillMaxWidth(progress.coerceIn(0f, 1f)).height(2.dp).background(ModernBrowseTheme.Progress))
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
    val Primary get() = ModernBrowseTheme.Text
    val Secondary get() = ModernBrowseTheme.Muted
    val Accent get() = ModernBrowseTheme.Teal
    val Line get() = ModernBrowseTheme.Line
}
