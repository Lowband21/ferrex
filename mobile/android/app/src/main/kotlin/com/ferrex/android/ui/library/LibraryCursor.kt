package com.ferrex.android.ui.library

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.LibraryGroups
import com.ferrex.android.core.browse.ResolvedLibraryQueryIndex
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlin.math.abs
import kotlin.math.roundToInt

/** Bound to one admitted order. An explicit jump owns the
 * selection even when several groups land in the same (or final) row. */
@Stable
internal class LibraryCursor(val groups: LibraryGroups) {
    val active get() = groups.ordinal(stop)
    var stop by mutableIntStateOf(0)
        private set
    private enum class Display { Idle, Scrolling, Choosing }
    private var display by mutableStateOf(Display.Idle)
    val expanded get() = display == Display.Choosing
    val toolbarLabel get() = if (display == Display.Scrolling) groups.label(active) else null
    var remote by mutableStateOf(false)
    var dragging by mutableStateOf(false)
    // A row can contain multiple groups. Keep the exact jump across
    // phone layout changes, even after the panel has retracted.
    var landing by mutableStateOf<Int?>(null)
        private set
    private var pinned = false
    var activity by mutableIntStateOf(0)
        private set
    var pulse by mutableIntStateOf(0)
        private set
    val sweep = Animatable(1f)

    // Viewport movement on TV shows the group choices. Phone swipes and flings
    // update the same stop without starting a picker or a card animation.
    fun follow(target: Int, moving: Boolean, showPicker: Boolean = true) {
        if (remote || dragging) return
        if (!moving) {
            if (!pinned) stop = target
            return
        }
        pinned = false
        landing = null
        if (showPicker) reveal(target) else {
            stop = target
            display = Display.Scrolling
        }
    }

    fun restore(target: Int) {
        pinned = true
        landing = target
        stop = target
    }

    fun choose(target: Int) {
        pinned = true
        landing = target
        reveal(target, replay = !dragging && !(remote && groups.last == 0))
    }

    // A single long group uses row stops on TV. Don't move horizontally
    // within the top or bottom row when there's no next row to reveal.
    fun adjacent(columns: Int, forward: Boolean): Int {
        val step = if (groups.last == 0) columns else 1
        if (!forward) return if (stop >= step) stop - step else stop
        val last = groups.lastStop
        return if (stop / step == last / step) stop else (stop + step).coerceAtMost(last)
    }

    private fun reveal(target: Int, replay: Boolean = false) {
        if (!expanded || groups.ordinal(target) != active || replay) pulse++
        stop = target
        display = Display.Choosing
        activity++
    }

    fun close() {
        if (remote || dragging) return
        pinned = false
        display = Display.Idle
    }

    fun member(position: Int): State<Float>? =
        if (expanded && position in groups.members(active)) sweep.asState() else null
}

@Composable
internal fun rememberLibraryCursor(
    order: ResolvedLibraryQueryIndex?, cells: Int, grid: LazyGridState? = null, layout: Any? = null,
): LibraryCursor? =
    remember(order?.binding, order?.library?.id, order?.generation, order?.query, cells, grid, layout) {
        order?.let { LibraryGroups.from(it, cells) }?.let(::LibraryCursor)
    }

/** Read phase only during drawing. One clock for the visible members, with no
 * new focus nodes, layout changes or hit targets on the cards. */
internal val LocalLibrarySweep = compositionLocalOf<State<Float>?> { null }

@Composable
internal fun Modifier.librarySweep(underline: Boolean = false): Modifier {
    val sweep = LocalLibrarySweep.current ?: return this
    return drawWithContent {
        drawContent()
        val t = sweep.value
        if (t >= 1f || size.minDimension <= 0f) return@drawWithContent
        val x = size.width * (1.7f * t - .35f)
        val tint = ModernBrowseTheme.Teal
        val brush = Brush.linearGradient(
            listOf(tint.copy(alpha = .62f), tint, ModernBrowseTheme.Text, tint, tint.copy(alpha = .62f)),
            Offset(x - size.width * .28f, size.height * .45f),
            Offset(x + size.width * .28f, size.height * .55f),
        )
        val alpha = ((1 - t) * 2.7f).coerceIn(0f, 1f)
        if (underline) {
            val y = size.height - 1.dp.toPx()
            drawLine(brush, Offset(0f, y), Offset(size.width, y), 2.dp.toPx(), alpha = alpha)
        } else {
            val inset = 3.dp.toPx()
            if (size.minDimension > 2 * inset) drawRoundRect(
                brush, Offset(inset, inset), Size(size.width - 2 * inset, size.height - 2 * inset),
                CornerRadius(2.dp.toPx()), alpha, Stroke(2.dp.toPx()),
            )
        }
    }
}

internal val LibraryGripWidth = 48.dp
private val GripHeight = 56.dp

private data class Position(val first: Int, val end: Boolean, val moving: Boolean)

@Composable
internal fun PhoneLibraryCursor(cursor: LibraryCursor, grid: LazyGridState, headerCount: Int, columns: Int) {
    fun jump(target: Int) {
        cursor.choose(target)
        grid.requestScrollToItem(cursor.groups.memberAt(target) + headerCount)
    }
    LaunchedEffect(cursor, grid, columns, headerCount) {
        val target = cursor.landing ?: return@LaunchedEffect
        // A replacement LazyGridState has not necessarily been positioned
        // yet. Wait for its layout and force the first measurement at the
        // chosen member. Reflow is not a new visit to the picker.
        grid.scrollToItem(cursor.groups.memberAt(target) + headerCount)
        cursor.restore(target)
    }
    val scrollable by remember(grid) { derivedStateOf { grid.canScrollBackward || grid.canScrollForward } }
    if (!scrollable) return
    FollowPhoneScroll(cursor, grid, headerCount)
    // The full gutter stays usable alongside the back-to-top shortcut.
    LibraryCursorRail(cursor, Modifier.fillMaxSize().offset(x = 14.dp), jump = ::jump)
}

@Composable
private fun FollowPhoneScroll(cursor: LibraryCursor, grid: LazyGridState, headerCount: Int) {
    LaunchedEffect(cursor, grid, headerCount) {
        snapshotFlow {
            Position(grid.firstVisibleItemIndex, !grid.canScrollForward && grid.canScrollBackward, grid.isScrollInProgress)
        }.collectLatest { position ->
            val stop = cursor.groups.leading(position.first, headerCount, position.end)
            cursor.follow(stop, position.moving, showPicker = false)
            if (!position.moving && cursor.toolbarLabel != null) {
                // Wait for inertia to finish. A new swipe cancels this delay.
                delay(650)
                if (cursor.toolbarLabel != null) cursor.close()
            }
        }
    }
}

@Composable
internal fun LibraryCursorRail(cursor: LibraryCursor, modifier: Modifier,
                              trackModifier: Modifier = Modifier, tvColumns: Int? = null, jump: (Int) -> Unit) {
    val tv = tvColumns != null
    DisposableEffect(cursor) {
        onDispose {
            cursor.remote = false
            cursor.dragging = false
            cursor.close()
        }
    }
    val groups = cursor.groups
    val active = cursor.active
    val latestJump by rememberUpdatedState(jump)
    LaunchedEffect(cursor, cursor.expanded, cursor.activity, cursor.remote, cursor.dragging) {
        if (cursor.expanded && !cursor.remote && !cursor.dragging) {
            delay(1250)
            cursor.close()
        }
    }
    LaunchedEffect(cursor, cursor.pulse, cursor.expanded) {
        if (!cursor.expanded || cursor.pulse == 0) return@LaunchedEffect
        if (coroutineContext[MotionDurationScale]?.scaleFactor == 0f) {
            cursor.sweep.snapTo(.5f)
            delay(720)
            cursor.sweep.snapTo(1f)
        } else {
            cursor.sweep.snapTo(0f)
            cursor.sweep.animateTo(1f, tween(720, easing = LinearEasing))
        }
    }
    BoxWithConstraints(modifier, contentAlignment = Alignment.TopEnd) {
        val scale = LocalDensity.current.fontScale.coerceIn(1f, 1.45f)
        var dragFraction by remember(cursor) { mutableStateOf<Float?>(null) }
        val fraction = dragFraction ?: (cursor.stop.toFloat() / maxOf(groups.lastStop, 1))
        val y = 14.dp + (maxHeight - 28.dp).coerceAtLeast(1.dp) * fraction
        val lane = Modifier.width(14.dp).fillMaxHeight()
        // The open wings replace the dense ticks with one mark per label.
        // Keep the ruler behind them and the draggable grip in front.
        if (tv || cursor.expanded) Canvas(lane) {
            val x = size.width - 7.dp.toPx()
            val margin = 14.dp.toPx()
            val track = (size.height - 2 * margin).coerceAtLeast(1f)
            val ticks = minOf(groups.lastStop + 1, maxOf(2, (track / 7.dp.toPx()).toInt()))
            val muted = ModernBrowseTheme.Muted
            val tint = ModernBrowseTheme.Teal
            val cy = y.toPx()
            drawLine(muted.copy(alpha = .32f), Offset(x, margin), Offset(x, margin + track), 1.dp.toPx())
            if (!tv && cy > margin) {
                drawLine(tint.copy(alpha = .65f), Offset(x, margin), Offset(x, cy), 1.5.dp.toPx())
            }
            repeat(ticks) {
                val ty = margin + it * track / maxOf(ticks - 1, 1)
                val major = it % 5 == 0 || it == ticks - 1
                val length = if (major) 6.dp else 3.dp
                drawLine(muted.copy(alpha = if (major) .84f else .56f),
                    Offset(x - length.toPx(), ty), Offset(x, ty), 1.dp.toPx())
            }
        }
        if (tv) {
            TvCursorChoices(cursor, active, groups, y, scale, jump)
        } else {
            PhoneCursorThumb(cursor, y, scale, fraction, jump)
        }
        val height = constraints.maxHeight
        val gripTop = (y - GripHeight / 2).coerceIn(0.dp, (maxHeight - GripHeight).coerceAtLeast(0.dp))
        val currentTop by rememberUpdatedState(gripTop)
        fun touch(grip: Boolean): Modifier = Modifier.pointerInput(cursor, height) {
            val margin = 14.dp.toPx()
            val travel = (height - 2 * margin).coerceAtLeast(1f)
            awaitEachGesture {
                val down = awaitFirstDown()
                if (cursor.dragging) return@awaitEachGesture
                val press = down.position.y + if (grip) currentTop.roundToPx() else 0
                val start = if (grip) margin + travel * (cursor.stop.toFloat() / maxOf(groups.lastStop, 1)) else press
                fun seek(position: Float, begin: Boolean = false) {
                    val at = ((position - margin) / travel).coerceIn(0f, 1f)
                    dragFraction = at
                    val target = groups.destination(at)
                    if (begin || cursor.stop != target) latestJump(target)
                }
                down.consume()
                seek(start, begin = true)
                cursor.dragging = true
                try {
                    var delta = 0f
                    while (true) {
                        val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                        change.consume()
                        if (!change.pressed) break
                        // Both points use the same local coordinates, even after the
                        // grip moved under the finger between frames.
                        delta += change.position.y - change.previousPosition.y
                        // Preserve the grab offset. Stretch only if that offset
                        // would put the last stop outside the viewport.
                        val room = if (delta < 0) press else height - press
                        val distance = if (delta < 0) start - margin else margin + travel - start
                        seek(start + delta * maxOf(1f, distance / (room - 1f).coerceAtLeast(1f)))
                    }
                } finally {
                    dragFraction = null
                    cursor.dragging = false
                }
            }
        }
        // Keep direct jumps in the gutter. Only the moving grip reaches into the grid.
        Canvas(trackModifier.then(lane).then(if (tv) Modifier else touch(grip = false))
            .testTag("library-group-cursor").semantics {
                contentDescription = "Jump by " + groups.field.phoneLabel()
                stateDescription = groups.label(active) + ", " + groups.countLabel(active) +
                    (if (groups.last == 0) ", title ${cursor.stop + 1}" else "")
                if (groups.lastStop > 0) {
                    progressBarRangeInfo = ProgressBarRangeInfo(cursor.stop.toFloat(), 0f..groups.lastStop.toFloat(), groups.lastStop - 1)
                    setProgress { value ->
                        if (!value.isFinite()) return@setProgress false
                        jump(value.roundToInt().coerceIn(0, groups.lastStop))
                        true
                    }
                }
            }) {
            val x = size.width - 7.dp.toPx()
            val tint = ModernBrowseTheme.Teal
            val cy = y.toPx()
            val half = if (cursor.expanded) 10.dp.toPx() else 8.dp.toPx()
            val a = Offset(x, cy - half)
            val b = Offset(x, cy + half)
            val width = if (cursor.expanded) 6.dp else 4.dp
            if (cursor.expanded) drawLine(tint.copy(alpha = .18f), a, b, 12.dp.toPx(), cap = StrokeCap.Round)
            if (cursor.remote && tvColumns != null) {
                // Keep the arrows inside the grip, even at the ends of the ruler.
                val ink = ModernBrowseTheme.Text
                drawLine(ink, Offset(x, cy - 2.dp.toPx()), Offset(x, cy + 2.dp.toPx()),
                    5.dp.toPx(), cap = StrokeCap.Round)
                fun arrow(direction: Float) {
                    val tip = Offset(x, cy + direction * 12.dp.toPx())
                    val base = cy + direction * 8.dp.toPx()
                    drawLine(ink, Offset(x - 4.dp.toPx(), base), tip, 2.dp.toPx(), cap = StrokeCap.Round)
                    drawLine(ink, Offset(x + 4.dp.toPx(), base), tip, 2.dp.toPx(), cap = StrokeCap.Round)
                }
                if (cursor.adjacent(tvColumns, forward = false) != cursor.stop) arrow(-1f)
                if (cursor.adjacent(tvColumns, forward = true) != cursor.stop) arrow(1f)
            } else drawLine(tint, a, b, width.toPx(), cap = StrokeCap.Round)
        }
        if (!tv) {
            // The visible lane ends 2dp before the edge. Keep all 56dp
            // inside the viewport even at the first and last groups.
            Spacer(Modifier.offset(x = 2.dp, y = gripTop)
                .size(LibraryGripWidth, GripHeight)
                .systemGestureExclusion() // Back stays available everywhere else along this edge.
                .then(touch(grip = true)))
        }
    }
}

@Composable
private fun BoxWithConstraintsScope.TvCursorChoices(
    cursor: LibraryCursor, active: Int, groups: LibraryGroups, y: Dp, scale: Float, jump: (Int) -> Unit,
) {
    val selectedHeight = 70.dp * scale
    val spacing = 42.dp * scale
    val room = maxHeight - selectedHeight - 10.dp
    val radius = when {
        room >= spacing * 4 -> 2
        room >= spacing * 2 -> 1
        else -> 0
    }
    val shown = maxOf(0, active - radius)..minOf(groups.last, active + radius)
    val h = selectedHeight + 10.dp + spacing * (shown.last - shown.first)
    val anchor = 5.dp + selectedHeight / 2 + spacing * (active - shown.first)
    val top = (y - anchor).coerceIn(0.dp, (maxHeight - h).coerceAtLeast(0.dp))
    val shape = RoundedCornerShape(17.dp)
    val tint = ModernBrowseTheme.Teal
    val origin = TransformOrigin(1f, (anchor / h).coerceIn(0f, 1f))
    AnimatedVisibility(
        visible = cursor.expanded, modifier = Modifier.padding(end = 19.dp).offset(y = top),
        enter = fadeIn(tween(120)) + scaleIn(tween(160), initialScale = .82f, transformOrigin = origin),
        exit = fadeOut(tween(135)) + scaleOut(tween(135), targetScale = .9f, transformOrigin = origin),
    ) {
        Column(
            // AnimatedVisibility retains the children for its exit.
            // Remove them from accessibility as soon as taps stop.
            Modifier.then(if (cursor.expanded) Modifier else Modifier.clearAndSetSemantics { })
                .width(groups.field.panelWidth * scale).shadow(10.dp, shape)
                .background(Brush.verticalGradient(listOf(
                    ModernBrowseTheme.Drawer.copy(alpha = .97f),
                    ModernBrowseTheme.Canvas.copy(alpha = .94f),
                )), shape)
                .border(if (cursor.remote) 2.dp else 1.dp,
                    if (cursor.remote) tint else ModernBrowseTheme.Muted.copy(alpha = .36f), shape)
                .padding(5.dp)
        ) {
            for (ordinal in shown) {
                key(ordinal) {
                    CursorLabel(groups, ordinal, abs(ordinal - active),
                        if (active == ordinal) selectedHeight else spacing,
                        scale, false, jump, tile = true)
                }
            }
        }
    }
}

/** Keep a steady width as the selected unit changes. Portrait layouts only
 * pay for the icon and digits that the current sort can actually display. */
internal val BrowseSortField.panelWidth get() = when (this) {
    BrowseSortField.Title -> 96.dp
    BrowseSortField.ReleaseDate, BrowseSortField.Resolution, BrowseSortField.ContentRating -> 122.dp
    BrowseSortField.DateAdded, BrowseSortField.CreatedAt, BrowseSortField.LastWatched -> 138.dp
    BrowseSortField.Rating, BrowseSortField.Popularity -> 134.dp
    BrowseSortField.FileSize, BrowseSortField.Runtime, BrowseSortField.Bitrate -> 156.dp
}

@Composable
internal fun CursorLabel(
    groups: LibraryGroups, ordinal: Int, distance: Int, height: Dp, scale: Float,
    interactive: Boolean, jump: (Int) -> Unit, tile: Boolean = false,
) {
    val active = distance == 0
    val label = groups.label(ordinal)
    val initial = groups.field == BrowseSortField.Title && label.length <= 3
    val size = when {
        distance == 2 -> if (initial) 16 else 13
        distance == 1 -> if (initial) 21 else 15
        initial -> 31
        label.length <= 5 -> 22
        label.length <= 8 -> 18
        else -> 16
    }
    val fontScale = LocalDensity.current.fontScale.coerceAtLeast(.5f)
    val style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = "tnum", letterSpacing = 0.sp)
    val shape = RoundedCornerShape(12.dp)
    val tint = ModernBrowseTheme.Teal
    val selection = if (!active || !tile) Modifier else Modifier
        .background(Brush.horizontalGradient(listOf(tint.copy(alpha = .11f), tint.copy(alpha = .24f))), shape)
        .border(1.dp, tint.copy(alpha = .42f), shape)
    val action = if (interactive) Modifier.clickable(role = Role.Button) { jump(ordinal) } else Modifier
    Column(
        Modifier.fillMaxWidth().height(height).clip(shape).then(selection).then(action)
            .testTag("library-group-$ordinal").semantics(mergeDescendants = true) { selected = active },
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            if (active) groups.field.marker()?.let { BrowseIcon(it, size = 16.dp * scale, tint = tint) }
            Text(label, style = style, fontSize = (size * scale / fontScale).sp,
                lineHeight = ((size + 4) * scale / fontScale).sp,
                fontWeight = if (active) FontWeight.Bold else FontWeight.Medium,
                color = when (distance) {
                    0 -> ModernBrowseTheme.Text
                    1 -> ModernBrowseTheme.Text.copy(alpha = .89f)
                    else -> ModernBrowseTheme.Muted
                }, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (active) Text(groups.countLabel(ordinal), style = style,
            fontSize = (12 * scale / fontScale).sp, lineHeight = (16 * scale / fontScale).sp,
            fontWeight = FontWeight.Medium, color = tint, maxLines = 1)
    }
}

private fun LibraryGroups.countLabel(index: Int): String {
    val range = members(index)
    val count = range.last - range.first + 1
    return if (count == 1) "1 title" else "$count titles"
}

private fun BrowseSortField.marker(): String? = when (this) {
    BrowseSortField.Title -> null
    BrowseSortField.DateAdded -> "added"
    BrowseSortField.CreatedAt -> "created"
    BrowseSortField.ReleaseDate -> "calendar"
    BrowseSortField.LastWatched -> "story"
    BrowseSortField.Rating -> "rating"
    BrowseSortField.Runtime -> "clock"
    BrowseSortField.Popularity -> "trend"
    BrowseSortField.Bitrate -> "wave"
    BrowseSortField.FileSize -> "drive"
    BrowseSortField.ContentRating -> "shield"
    BrowseSortField.Resolution -> "display"
}
