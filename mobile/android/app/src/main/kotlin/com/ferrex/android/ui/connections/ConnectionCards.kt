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
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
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
private val Outline get() = Colors.Muted.copy(alpha = .18f)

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
internal fun GroupLink(group: ConnectionGroup, index: Int, current: Boolean, modifier: Modifier, press: () -> Unit) {
    val primary = group.shared.firstOrNull()
    Control(modifier.fillMaxWidth().semantics {
        selected = current
        if (primary != null) {
            contentDescription = primary.facts.joinToString(", ") { "${it.label}, ${it.value}" }
        }
    }, selected = current, press = press) { ink ->
        Row(Modifier.padding(10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(number(index), color = ink, style = MaterialTheme.typography.labelMedium)
            if (primary != null) {
                Box(Modifier.weight(1f)) { Facts(primary, showScope = false, ink = ink, compact = true) }
            } else {
                Text(group.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
            }
            if (current) BrowseIcon("forward", size = 16.dp, tint = ink)
        }
    }
}

private fun number(index: Int) = (index + 1).toString().padStart(2, '0')

internal enum class CardPart { Full, PairPoster, PairCaption, PairActions }

/** Keep the connection in sight when Details takes focus. Measure the
 * actual text and actions first, including wrapped names and extra roles.
 * Below the minimum poster size the page can still scroll normally. */
@Composable
private fun FilmPair(
    height: Dp,
    modifier: Modifier,
    heading: @Composable () -> Unit,
    line: @Composable (CardPart) -> Unit,
) {
    Layout(modifier = modifier, content = {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) { heading() }
        line(CardPart.PairPoster)
        Column {
            line(CardPart.PairCaption)
            line(CardPart.PairActions)
        }
    }) { children, constraints ->
        val top = children[0].measure(constraints)
        val below = children[2].measure(constraints)
        val lead = top.height + if (top.height > 0) 10.dp.roundToPx() else 0
        val space = (height.roundToPx() - lead - below.height)
            .coerceIn(104.dp.roundToPx(), 174.dp.roundToPx())
        val art = children[1].measure(constraints.copy(maxHeight = space))
        layout(constraints.maxWidth, lead + art.height + below.height) {
            top.placeRelative(0, 0)
            art.placeRelative(0, lead)
            below.placeRelative(0, lead + art.height)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
internal fun Chapter(
    group: ConnectionGroup,
    index: Int,
    count: Int,
    wide: Boolean,
    pairHeight: Dp,
    source: String,
    turned: Int?,
    remoteScroll: ScrollState?,
    read: (JsonObject) -> Unit,
    change: (ConnectionInterest) -> Unit,
    card: @Composable (Int, ConnectionCard, CardPart, FocusRequester) -> Unit,
) {
    val path = group.kind == "path"
    val singlePath = path && wide && count == 1
    val displayHeading = group.creditHeading()
    val selected = group.shared.firstOrNull()
    val kind = when (group.kind) {
        "credits" -> "Credits"
        "shared" -> "In common"
        "path" -> "Credit path"
        "choice" -> "Choices"
        "interest" -> "Following"
        else -> "Suggestions"
    }
    val headingBlock: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (selected != null) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (count > 1) Eyebrow(number(index))
                    Text(selected.scope, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold)
                }
                Facts(selected, primary = true, showScope = false)
                group.shared.drop(1).forEach { Facts(it) }
                if (group.detail.isNotBlank() && group.detail !in setOf("Shared credit", "Shared subject",
                    "Other titles with this connection", "Shared genre and other details",
                    "A theme suggested by keywords or the synopsis")) {
                    Text(group.detail, color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
                }
            } else {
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
        }
    }
    val pair = wide && !path && group.items.size > 1 &&
        group.items.all { it.open != null && it.actions.isNotEmpty() }
    // Compact touch screens can show both films under one continuous mark.
    // Repeat the credit when it would otherwise scroll out of view.
    val joinTwo = !pair && remoteScroll == null && LocalDensity.current.fontScale < 1.3f &&
        group.items.size == 2 && turned != 0
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (!pair) headingBlock()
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
            if (!pair && !joinTwo && selected != null && start > 0) Facts(selected)
            val link = if (selected != null && !pair) Modifier.drawBehind {
                val x = if (layoutDirection == androidx.compose.ui.unit.LayoutDirection.Ltr) 0f else size.width
                val bottom = size.height + if (joinTwo && start == 0) 10.dp.toPx() else 0f
                drawLine(Colors.Teal, Offset(x, 0f), Offset(x, bottom), 3.dp.toPx())
                if (joinTwo) drawCircle(Colors.Teal, 3.dp.toPx(), Offset(x, 18.dp.toPx()))
            }.padding(start = 10.dp) else Modifier
            // Measure the poster captions together. Extra credits on one
            // film must not push its controls out of line with the other.
            val line: @Composable (CardPart) -> Unit = { part ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (path) Step(start, group.items.size)
                    for (i in start until end) {
                        Box(Modifier.weight(1f)) { card(i, group.items[i], part, focus[i - start]) }
                    }
                    if (pair && end - start == 1) Spacer(Modifier.weight(1f))
                }
            }
            val target = Modifier.fillMaxWidth().bringIntoViewRequester(row).then(pathLine).then(link)
            if (pair) {
                FilmPair(pairHeight, target, heading = {
                    if (start == 0) headingBlock() else if (selected != null) Facts(selected)
                    if (selected != null && end - start == 2) SharedBranches()
                }, line = line)
            } else {
                Column(target) { line(CardPart.Full) }
            }
            if (slot != null) {
                val item = group.items[slot]
                key(slot) {
                    Reveal(item, source, group.title, selected, wide, pair, slot - start, remoteScroll != null, read)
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
    selected: ConnectionEvidence?,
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
            if (selected != null) {
                Facts(selected)
            } else {
                if (source != reason) Text(source, style = MaterialTheme.typography.bodyMedium, color = Colors.Muted)
                Evidence(reason, Colors.Teal)
            }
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

/** A block represents one set of titles. Keep the role with its value
 * when the layout stacks for a long label or enlarged text. */
@Composable
internal fun Facts(
    block: ConnectionEvidence,
    primary: Boolean = false,
    showScope: Boolean = true,
    ink: Color = Colors.Text,
    compact: Boolean = false,
) {
    val accent = if (ink == Colors.Canvas || compact) ink else Colors.Teal
    val role = if (primary || compact || ink == Colors.Canvas) accent else Colors.Muted
    val value = if (compact || ink == Colors.Canvas) ink else Colors.Text
    val spoken = if (compact) Modifier.clearAndSetSemantics { } else Modifier.semantics(mergeDescendants = true) { }
    Column(Modifier.fillMaxWidth().then(spoken),
        verticalArrangement = Arrangement.spacedBy(3.dp)) {
        if (showScope && block.scope.isNotBlank()) {
            Text(block.scope, color = accent, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
        }
        for (fact in block.facts) {
            val valueStyle = when {
                primary -> MaterialTheme.typography.titleLarge
                compact -> MaterialTheme.typography.bodyMedium
                else -> MaterialTheme.typography.bodyLarge
            }
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val available = maxWidth
                val large = LocalDensity.current.fontScale
                if (available < (if (compact) 204 else 218).dp * large || fact.label.length > 18) {
                    Column {
                        Text(fact.label, color = role, style = MaterialTheme.typography.labelMedium)
                        Text(fact.value, color = value, style = valueStyle, fontWeight = FontWeight.SemiBold)
                    }
                } else {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Text(fact.label, Modifier.widthIn(min = 64.dp, max = available * .38f),
                            color = role, style = MaterialTheme.typography.bodyMedium)
                        Text(fact.value, Modifier.weight(1f), color = value, style = valueStyle, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
    }
}

@Composable
private fun Reasons(item: ConnectionCard, ink: Color, hasSharedFacts: Boolean = false) {
    if (!hasSharedFacts && item.evidence.isEmpty()) {
        item.reasons.forEach { Evidence(it, ink, item) }
    } else {
        item.evidence.forEach { Facts(it, ink = ink) }
    }
}

@Composable
private fun SharedBranches() {
    Canvas(Modifier.fillMaxWidth().height(15.dp)) {
        val stroke = 1.5.dp.toPx()
        val middle = center.y
        val x = (size.width - 10.dp.toPx()) / 4
        drawLine(Colors.Teal, Offset(center.x, 0f), center, stroke)
        drawLine(Colors.Teal, Offset(x, middle), Offset(size.width - x, middle), stroke)
        for (at in listOf(x, size.width - x)) {
            drawLine(Colors.Teal, Offset(at, middle), Offset(at, size.height), stroke)
        }
    }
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
    scale >= 1.45f || (!wide && (evidence.isNotEmpty() || reasons.any { evidenceSource(it) != null }))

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
    part: CardPart,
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
            Reasons(item, ink, group.shared.isNotEmpty())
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
            if (part == CardPart.PairPoster) {
                Box(Modifier.fillMaxWidth().then(touch)) { Projection(item, turned, artwork) }
            } else if (part == CardPart.PairCaption) {
                Box(Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) { text(Colors.Muted) }
            } else if (part == CardPart.Full) {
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
                            if (!captionsBelow) Reasons(item, Colors.Text, group.shared.isNotEmpty())
                            if (feature) {
                                Spacer(Modifier.height(4.dp))
                                controls()
                            }
                        }
                    }
                    if (captionsBelow) Reasons(item, Colors.Text, group.shared.isNotEmpty())
                }
            }
            if (!feature && (part == CardPart.Full || part == CardPart.PairActions)) controls()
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
            Reasons(item, Colors.Text)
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

internal fun initials(title: String) = title.split(' ').filter(String::isNotBlank).take(2)
    .joinToString("") { it.substring(0, it.offsetByCodePoints(0, 1)) }.uppercase()

@Composable
internal fun DetailFilmPoster(film: DetailFilm, artwork: ConnectionArtwork, modifier: Modifier) {
    val still = film.route.mediaType == com.ferrex.android.core.browse.BrowseMediaType.Episode
    Box(modifier.aspectRatio(if (still) 16f / 9f else 2f / 3f).clip(RoundedCornerShape(5.dp))
        .background(Colors.Drawer), contentAlignment = Alignment.Center) {
        Text(initials(film.title), maxLines = 1, color = Colors.Muted,
            style = MaterialTheme.typography.titleLarge, modifier = Modifier.clearAndSetSemantics { })
        val ready = film.art?.let { artwork.images[it] as? ImageResolution.Ready }
        if (ready != null && artwork.loader != null) {
            AsyncImage(model = ready.url, imageLoader = artwork.loader, contentDescription = null,
                contentScale = ContentScale.Crop, modifier = Modifier.matchParentSize())
        }
    }
}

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
        Poster(item, turned, artwork, Modifier.widthIn(max = if (episode) 212.dp else 116.dp))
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
