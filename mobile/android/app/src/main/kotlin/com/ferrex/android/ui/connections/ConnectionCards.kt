package com.ferrex.android.ui.connections

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import coil.compose.AsyncImage
import com.ferrex.android.core.browse.HomeBackdropStageState
import com.ferrex.android.core.browse.HomeBackdropStageStatus
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.core.theaterplate.TheaterPlateSourceContext
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theaterplate.rememberTheaterPlateResolvedBackdropState
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors
import kotlinx.serialization.json.JsonObject

private val Round = RoundedCornerShape(12.dp)
private val Outline = Colors.Muted.copy(alpha = .18f)

/** Controls retain the same position, hit area and contrast when focus changes. */
@Composable
private fun Control(
    modifier: Modifier = Modifier,
    selected: Boolean = false,
    prominent: Boolean = false,
    press: () -> Unit,
    content: @Composable (Color) -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val active = focused || selected
    val color = if (focused) Colors.Canvas else if (active || prominent) Colors.Teal else Colors.Text
    Surface(
        onClick = press,
        modifier = modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).onFocusChanged { focused = it.isFocused },
        color = when {
            focused -> Colors.Teal
            prominent -> Colors.DetailsAction
            else -> Color.Transparent
        },
        contentColor = color,
        border = when {
            focused -> BorderStroke(2.dp, Colors.Text)
            else -> null
        },
        shape = Round,
    ) { content(color) }
}

@Composable
internal fun Choice(
    label: String,
    modifier: Modifier = Modifier,
    context: String? = null,
    icon: String? = null,
    iconOnly: Boolean = false,
    prominent: Boolean = false,
    press: () -> Unit,
) {
    Control(modifier.semantics {
        if (context != null) contentDescription = "$label, $context"
        else if (iconOnly) contentDescription = label
    }, prominent = prominent, press = press) { ink ->
        Row(Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp, Alignment.CenterHorizontally)) {
            if (icon != null) BrowseIcon(icon, tint = ink)
            if (!iconOnly) Text(label, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
        }
    }
}

@Composable
internal fun Eyebrow(label: String, modifier: Modifier = Modifier) {
    Text(label.uppercase(), modifier, color = Colors.Teal,
        style = MaterialTheme.typography.labelMedium.copy(
            letterSpacing = if (LocalDensity.current.fontScale >= 1.3f) .5.sp else 1.5.sp,
        ), fontWeight = FontWeight.Bold)
}

@Composable
internal fun GroupLink(title: String, index: Int, current: Boolean, modifier: Modifier, press: () -> Unit) {
    Control(modifier.fillMaxWidth().semantics { selected = current }, selected = current, press = press) { ink ->
        Row(Modifier.padding(10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(number(index), color = ink, style = MaterialTheme.typography.labelMedium)
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
            if (current) BrowseIcon("forward", size = 16.dp, tint = ink)
        }
    }
}

private fun number(index: Int) = (index + 1).toString().padStart(2, '0')

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
internal fun Chapter(
    group: ConnectionGroup,
    index: Int,
    count: Int,
    wide: Boolean,
    source: String,
    turned: Int?,
    remoteScroll: ScrollState?,
    read: (JsonObject) -> Unit,
    change: (ConnectionInterest) -> Unit,
    card: @Composable (Int, ConnectionCard, Boolean, FocusRequester) -> Unit,
) {
    val path = group.kind == "path"
    val singlePath = path && wide && count == 1
    val displayHeading = group.creditHeading()
    val kind = when (group.kind) {
        "credits" -> "Credits"
        "shared" -> "In common"
        "path" -> "Credit path"
        "choice" -> "Choices"
        "interest" -> "Following"
        else -> "Suggestions"
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (!singlePath) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (count > 1) Eyebrow(number(index))
                if (count == 1 || LocalDensity.current.fontScale < 1.3f) {
                    Box(Modifier.width(24.dp).height(2.dp).background(Colors.Teal))
                }
                Eyebrow(displayHeading?.first ?: kind)
            }
            if (source != group.title || count > 1) {
                Text(displayHeading?.second ?: group.title, Modifier.semantics { heading() }, fontWeight = FontWeight.Bold,
                    style = if (wide) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.titleLarge)
            }
            if (!singlePath && displayHeading == null && group.detail.isNotBlank()) Text(group.detail, color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
        }
        val pair = wide && !path && group.items.size > 1 && group.items.all { it.open != null }
        val perRow = if (pair) 2 else 1
        for (start in group.items.indices step perRow) {
            val end = minOf(group.items.size, start + perRow)
            val focus = remember(start, perRow) { List(perRow) { FocusRequester() } }
            val row = remember(start, perRow) { BringIntoViewRequester() }
            val slot = turned?.takeIf { it in start until end }
            val pathLine = if (!path || start == group.items.lastIndex) Modifier else Modifier.drawBehind {
                val x = 17.dp.toPx()
                drawLine(Colors.Teal, Offset(x, 24.dp.toPx()), Offset(x, size.height + 10.dp.toPx()), 1.dp.toPx())
            }
            Row(Modifier.fillMaxWidth().bringIntoViewRequester(row).then(pathLine), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (path) Step(start, group.items.size)
                for (i in start until end) {
                    Box(Modifier.weight(1f)) { card(i, group.items[i], pair, focus[i - start]) }
                }
                if (pair && end - start == 1) Spacer(Modifier.weight(1f))
            }
            if (slot != null) {
                val item = group.items[slot]
                key(slot) {
                    Reveal(item, source, group.title, wide, pair, slot - start, remoteScroll != null, read)
                }
            }
            var previous by remember(start, perRow) { mutableStateOf(slot) }
            var posterOffset by remember(start, perRow) { mutableIntStateOf(0) }
            LaunchedEffect(slot) {
                val old = previous
                previous = slot
                // Record the view before the reverse takes focus on the next frame.
                if (slot != null && !wide && remoteScroll != null) posterOffset = remoteScroll.value
                if (old != null && turned == null && old in start until end) {
                    if (remoteScroll != null) {
                        if (!wide) remoteScroll.scrollTo(posterOffset)
                        focus[old - start].requestFocus()
                    } else row.bringIntoView()
                }
            }
        }
        if (group.actions.isNotEmpty() || group.interest != null) {
            if (group.items.isNotEmpty()) HorizontalDivider(color = Outline)
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalArrangement = Arrangement.spacedBy(if (!wide && remoteScroll != null) 8.dp else 4.dp)) {
                group.actions.forEach { choice ->
                    Choice(choice.caption(), context = group.title, prominent = group.kind == "choice") {
                        read(choice.request)
                    }
                }
                group.interest?.let { update ->
                    Choice(if (update.follow) "Follow this connection" else "Unfollow",
                        context = group.title, icon = if (update.follow) "collections" else "check") { change(update) }
                }
            }
        }
    }
}

@Composable
private fun Step(index: Int, count: Int) {
    Box(Modifier.size(34.dp).background(Colors.DetailsAction, CircleShape)
        .clearAndSetSemantics { contentDescription = "Step ${index + 1} of $count" },
        contentAlignment = Alignment.Center) {
        Text(number(index), color = Colors.Teal, style = MaterialTheme.typography.labelMedium)
    }
}

/** A film keeps its position when it turns. Its reverse can use the width of both posters. */
@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
private fun Reveal(
    item: ConnectionCard,
    source: String,
    reason: String,
    wide: Boolean,
    pair: Boolean,
    column: Int,
    tv: Boolean,
    read: (JsonObject) -> Unit,
) {
    val first = remember { FocusRequester() }
    val reveal = remember { BringIntoViewRequester() }
    val progress = remember { androidx.compose.animation.core.Animatable(0f) }
    // Dragging can cancel a scroll request. Keep the panel animation independent.
    LaunchedEffect(progress) { progress.animateTo(1f, tween(180)) }
    LaunchedEffect(reveal) {
        withFrameNanos { }
        if (tv) first.requestFocus()
        reveal.bringIntoView()
    }
    Column(Modifier.fillMaxWidth().bringIntoViewRequester(reveal)
        .graphicsLayer { alpha = .65f + progress.value * .35f; translationY = (progress.value - 1) * 12.dp.toPx() }
        .semantics { liveRegion = LiveRegionMode.Polite }) {
        val accent = Colors.Teal
        Canvas(Modifier.fillMaxWidth().height(12.dp)) {
            val x = if (pair) size.width * (if (column == 0) .25f else .75f)
                else item.posterWidth(wide, fontScale).toPx() / 2
            drawLine(accent, Offset(x, 0f), Offset(x, size.height), 2.dp.toPx())
            drawCircle(accent, 3.dp.toPx(), Offset(x, 1.dp.toPx()))
        }
        HorizontalDivider(color = Colors.Teal)
        Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (source != reason) Text(source, style = MaterialTheme.typography.bodyMedium, color = Colors.Muted)
            Evidence(reason, Colors.Teal)
            if (item.actions.none { it.startsFrom(item) }) {
                Text(item.title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold,
                    modifier = Modifier.semantics { heading() })
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                item.actions.forEachIndexed { index, action ->
                    Choice(action.caption(item), if (index == 0) Modifier.focusRequester(first) else Modifier,
                        context = item.title.takeUnless { action.startsFrom(item) }, icon = "forward", prominent = index == 0) { read(action.request) }
                }
            }
        }
    }
}

/** The two-pick view includes each source title before its exact, actionable
 * clue. Only accent that prefix when the supplied action corroborates it. */
internal fun ConnectionCard.evidenceSource(reason: String): String? = actions.firstNotNullOfOrNull { action ->
    val suffix = " · ${action.label}"
    if (action.label.isNotBlank() && action.request["topic"] is kotlinx.serialization.json.JsonPrimitive &&
        (action.request["other"] as? JsonObject)?.containsKey("work") == true && reason.endsWith(suffix))
        reason.dropLast(suffix.length).takeIf(String::isNotBlank) else null
}

@Composable
private fun Evidence(reason: String, ink: Color, card: ConnectionCard? = null) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(6.dp).background(ink, CircleShape))
        val source = card?.evidenceSource(reason)
        if (source == null) {
            Text(reason, color = ink, style = MaterialTheme.typography.bodyMedium)
        } else {
            Text(buildAnnotatedString {
                withStyle(SpanStyle(color = Colors.Teal, fontWeight = FontWeight.Bold)) { append(source) }
                append(reason.substring(source.length))
            }, color = Colors.Text, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

private fun ConnectionCard.fullWidthReasons(wide: Boolean, scale: Float) =
    scale >= 1.45f || (!wide && reasons.any { evidenceSource(it) != null })

private fun ConnectionCard.posterWidth(wide: Boolean, scale: Float) = when {
    wide && open?.art()?.category == BrowseImageCategory.Episode -> 196.dp
    wide -> 144.dp
    scale >= 1.45f -> 70.dp
    fullWidthReasons(wide, scale) -> 80.dp
    else -> 108.dp
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ResultCard(
    item: ConnectionCard,
    group: ConnectionGroup,
    pair: Boolean,
    wide: Boolean,
    roomBesidePoster: Boolean,
    artwork: ConnectionArtwork,
    focus: Modifier,
    turnFocus: Modifier,
    turned: Boolean,
    turn: () -> Unit,
    read: (JsonObject) -> Unit,
    details: (ConnectionLink) -> Unit,
) {
    val link = item.open
    val text: @Composable (Color) -> Unit = { ink ->
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(item.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
            if (item.subtitle.isNotBlank()) Text(item.subtitle, style = MaterialTheme.typography.bodyMedium, color = ink)
            item.reasons.forEach { Evidence(it, ink, item) }
        }
    }
    Column(Modifier.fillMaxWidth()) {
        if (group.kind == "path" && wide) {
            CreditStep(item, artwork, focus, read, details)
        } else if (group.kind != "path" && link != null && item.actions.isNotEmpty()) {
            val scale = LocalDensity.current.fontScale
            val captionsBelow = item.fullWidthReasons(wide, scale)
            val feature = roomBesidePoster && group.items.size == 1 && scale < 1.3f && !captionsBelow
            val controls: @Composable () -> Unit = {
                FlowRow(Modifier.fillMaxWidth(), maxItemsInEachRow = if (scale >= 1.45f) 1 else 2) {
                    Choice("Details", focus.weight(1f),
                        context = item.title, prominent = true) { details(link) }
                    Choice(if (turned) "Show poster" else "Turn over", turnFocus.weight(1.3f)
                        .semantics { stateDescription = if (turned) "Expanded" else "Collapsed" },
                        context = item.title, icon = "convert", press = turn)
                }
            }
            // The cover shares a single keyboard and accessibility target with Turn over.
            val latestTurn by rememberUpdatedState(turn)
            val touch = Modifier.pointerInput(Unit) { detectTapGestures { latestTurn() } }
            if (pair) {
                Box(Modifier.fillMaxWidth().then(touch)) { Projection(item, turned, artwork) }
                Box(Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) { text(Colors.Muted) }
            } else {
                val inset = if (feature && !wide) 0.dp else 8.dp
                Column(Modifier.fillMaxWidth().padding(vertical = inset), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(if (feature) 22.dp else 14.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Poster(item, turned, artwork, Modifier.width(item.posterWidth(wide, scale)).then(touch))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(item.title, style = if (feature) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.Bold)
                            if (item.subtitle.isNotBlank()) Text(item.subtitle,
                                style = MaterialTheme.typography.bodyMedium, color = Colors.Muted)
                            if (!captionsBelow) item.reasons.forEach { Evidence(it, Colors.Text, item) }
                            if (feature) {
                                Spacer(Modifier.height(4.dp))
                                controls()
                            }
                        }
                    }
                    if (captionsBelow) item.reasons.forEach { Evidence(it, Colors.Text, item) }
                }
            }
            if (!feature) controls()
        } else {
            val primary = item.actions.firstOrNull()?.takeIf { link == null }
            val content: @Composable (Color) -> Unit = { ink ->
                Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    if (link != null) Poster(item, false, artwork, Modifier.width(76.dp))
                    else Monogram(item)
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                        text(ink)
                        val label = if (link != null) "Details" else primary?.label
                        if (label != null) Text(label, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold)
                    }
                    if (link != null || primary != null) BrowseIcon("forward", tint = ink)
                }
            }
            if (link != null || primary != null) {
                Control(focus.fillMaxWidth(), press = {
                    if (link != null) details(link) else primary?.let { read(it.request) }
                }, content = content)
            } else content(Colors.Text)
            val secondary = if (primary == null) item.actions else item.actions.drop(1)
            if (secondary.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    secondary.forEach { action ->
                        Choice(action.caption(item), context = item.title.takeUnless { action.startsFrom(item) }) { read(action.request) }
                    }
                }
            }
        }
    }
}

/** Endpoints and the credit that joins them should read as a single sequence on a TV. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CreditStep(
    item: ConnectionCard,
    artwork: ConnectionArtwork,
    focus: Modifier,
    read: (JsonObject) -> Unit,
    details: (ConnectionLink) -> Unit,
) {
    val link = item.open
    val compact = link == null && item.actions.size <= 1
    val controls: @Composable () -> Unit = {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            if (link != null) Choice("Details", focus, context = item.title, prominent = true) { details(link) }
            item.actions.forEachIndexed { index, action ->
                Choice(action.caption(item), if (link == null && index == 0) focus else Modifier,
                    context = item.title.takeUnless { action.startsFrom(item) }) {
                    read(action.request)
                }
            }
        }
    }
    Row(Modifier.fillMaxWidth().padding(10.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        if (link != null) Poster(item, false, artwork, Modifier.width(74.dp)) else Monogram(item)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(item.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
            if (item.subtitle.isNotBlank()) Text(item.subtitle, style = MaterialTheme.typography.bodyMedium,
                color = if (link == null) Colors.Teal else Colors.Muted)
            item.reasons.forEach { Evidence(it, Colors.Text, item) }
            if (!compact) controls()
        }
        if (compact && item.actions.isNotEmpty()) controls()
    }
}

@Composable
private fun Monogram(item: ConnectionCard) {
    val work = item.actions.any { (it.request["other"] as? JsonObject)?.containsKey("work") == true }
    Box(Modifier.size(44.dp).background(Colors.DetailsAction, if (work) Round else CircleShape)
        .clearAndSetSemantics { }, contentAlignment = Alignment.Center) {
        if (work) BrowseIcon("channels", tint = Colors.Teal)
        else Text(initials(item.title), color = Colors.Teal, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.labelLarge)
    }
}

private fun initials(title: String) = title.split(' ').filter(String::isNotBlank).take(2)
    .joinToString("") { it.substring(0, it.offsetByCodePoints(0, 1)) }.uppercase()

@Composable
internal fun OriginPoster(title: String, key: ImageRequestKey, ready: ImageResolution.Ready?, loader: ImageLoader) {
    val landscape = key.category != BrowseImageCategory.Poster
    Box(Modifier.width(if (landscape) 86.dp else 52.dp)
        .aspectRatio(if (landscape) 16f / 9f else 2f / 3f).clip(RoundedCornerShape(6.dp))
        .background(Colors.Drawer).clearAndSetSemantics { }, contentAlignment = Alignment.Center) {
        Text(initials(title), maxLines = 1, color = Colors.Muted,
            style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
        if (ready != null) {
            AsyncImage(model = ready.url, imageLoader = loader, contentDescription = null,
                contentScale = ContentScale.Crop, modifier = Modifier.matchParentSize())
        }
    }
}

internal class ConnectionArtwork(
    val images: Map<ImageRequestKey, ImageResolution>,
    val loader: ImageLoader?,
) {
    fun resolve(item: ConnectionCard) = item.open?.art()?.let { images[it] as? ImageResolution.Ready }
}

/** A single image belongs to the starting title, across both panes.
 * The scrim stays in place while the image loads or a cover turns. */
@Composable
internal fun ConnectionBackground(
    scope: ServerCacheScope,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    backdrop: ImageRequestKey?,
    cover: ImageRequestKey?,
) {
    val scene = backdrop?.let { images[it] as? ImageResolution.Ready }
    val poster = cover?.let { images[it] as? ImageResolution.Ready }
    Box(Modifier.fillMaxWidth().fillMaxHeight(.76f).background(Brush.verticalGradient(
        listOf(Colors.DetailsAction, Colors.Drawer, Colors.Canvas),
    ))) {
        if (loader == null) return@Box
        if (scene != null) {
            AsyncImage(model = scene.url, imageLoader = loader, contentDescription = null, contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize(), alpha = .54f)
        } else if (poster != null) {
            // A poster can have lettering as tall as the whole heading. Use
            // the same palette as Home, never the enlarged text. Discard the
            // earlier analysis as soon as its image or authority changes.
            key(scope, loader, poster) {
                val state = rememberTheaterPlateResolvedBackdropState(
                    scope, HomeBackdropStageState(HomeBackdropStageStatus.Ready, null, poster),
                    loader, TheaterPlateSourceContext.missingBackdrop(),
                )
                val color = state.analysis.palette.accent
                Box(Modifier.matchParentSize().background(Brush.linearGradient(listOf(
                    Color(color.r, color.g, color.b).copy(alpha = .38f), Color.Transparent,
                ))))
            }
        }
        if (scene != null || poster != null) {
            Box(Modifier.matchParentSize().background(Brush.verticalGradient(listOf(
                Colors.Canvas.copy(alpha = .77f), Colors.Canvas.copy(alpha = .46f), Colors.Canvas,
            ))))
        }
    }
}

@Composable
private fun Projection(item: ConnectionCard, turned: Boolean, artwork: ConnectionArtwork) {
    val episode = item.open?.art()?.category == BrowseImageCategory.Episode
    Box(Modifier.fillMaxWidth().height(174.dp), contentAlignment = Alignment.Center) {
        Poster(item, turned, artwork, Modifier.width(if (episode) 212.dp else 116.dp))
    }
}

@Composable
private fun Poster(
    item: ConnectionCard,
    turned: Boolean,
    artwork: ConnectionArtwork,
    modifier: Modifier,
) {
    val art = item.open?.art()
    val ready = artwork.resolve(item)
    val loader = artwork.loader
    val angle by animateFloatAsState(if (turned) 180f else 0f, tween(300), label = "Poster turn")
    Box(modifier.aspectRatio(if (art?.category == BrowseImageCategory.Episode) 16f / 9f else 2f / 3f)
        .graphicsLayer {
            rotationY = if (angle < 90) angle else angle - 180f
            cameraDistance = 12 * density
        }.clip(RoundedCornerShape(6.dp))
        .background(Brush.linearGradient(listOf(Colors.DetailsAction, Colors.Canvas)))
        .clearAndSetSemantics { }, contentAlignment = Alignment.Center) {
        // Keep the same loaded image through the flip. Darken the lower edge
        // where the poster meets the line leading to its credit.
        if (angle < 90) {
            Text(initials(item.title), textAlign = TextAlign.Center, fontWeight = FontWeight.Bold,
                style = MaterialTheme.typography.headlineSmall, color = Colors.Muted)
        }
        if (ready != null && loader != null) {
            AsyncImage(model = ready.url, imageLoader = loader, contentDescription = null,
                contentScale = ContentScale.Crop, modifier = Modifier.matchParentSize())
        }
        if (angle >= 90) {
            val tall = art?.category != BrowseImageCategory.Episode
            val showCover = ready != null && loader != null
            if (showCover) {
                Box(Modifier.matchParentSize().background(Brush.verticalGradient(
                    0f to Colors.Canvas.copy(alpha = if (tall) .28f else .66f),
                    .7f to Colors.Canvas.copy(alpha = .92f),
                    1f to Colors.Canvas,
                )))
            }
            val mark = if (showCover && tall) Modifier.align(Alignment.BottomCenter).padding(bottom = 10.dp)
                else Modifier
            BrowseIcon("connections", modifier = mark, size = 30.dp, tint = Colors.Teal)
        }
    }
}

internal fun ConnectionCoverage.episodeCredits(): String {
    val unit = if (episodes == 1) "episode" else "episodes"
    return "$episodesWithCredits/$episodes $unit · $guests with guest credits"
}

@Composable
internal fun Coverage(data: ConnectionCoverage) {
    Column(Modifier.fillMaxWidth().padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        HorizontalDivider(color = Outline, modifier = Modifier.padding(bottom = 8.dp))
        Text("Credits in your library", style = MaterialTheme.typography.labelLarge, color = Colors.Muted)
        with(data) {
            val totals = listOfNotNull(
                if (movies > 0) "$filmsWithCredits/$movies ${if (movies == 1) "film" else "films"}" else null,
                if (series > 0) "$seriesWithCredits/$series series" else null,
                if (episodes > 0) episodeCredits() else null,
            )
            Text(totals.joinToString("   ·   ").ifEmpty { "No titles with recorded credits" },
                style = MaterialTheme.typography.bodySmall, color = Colors.Muted)
        }
    }
}
