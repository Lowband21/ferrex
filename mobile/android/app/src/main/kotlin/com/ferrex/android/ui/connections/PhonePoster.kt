package com.ferrex.android.ui.connections

import android.view.KeyEvent
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

internal enum class PosterShape { Portrait, Landscape, Full, Wide }

internal enum class PosterAction(val label: String, val icon: String) {
    Details("Details", "status"),
    Save("Save", "bookmark"),
    Select("Select", "select"),
    Connections("Connections", "connections"),
}

internal data class PosterMenu(val shape: PosterShape, val rows: List<PosterAction>) {
    fun height(width: Float, height: Float, minRow: Float): Float {
        val art = when (shape) {
            PosterShape.Portrait -> width * 1.5f
            PosterShape.Landscape -> width * 9 / 16
            PosterShape.Full, PosterShape.Wide -> height
        }
        return art.coerceAtLeast(minRow * rows.size).coerceAtMost(height)
    }

    fun heading(height: Float, minRow: Float): Float {
        if (shape != PosterShape.Wide) return 0f
        val space = minOf(height / 3, height - minRow * rows.size)
        return if (space >= minRow) space else 0f
    }

    fun at(y: Float, height: Float, heading: Float = 0f): PosterAction? {
        if (y < heading || y >= height || rows.isEmpty()) return null
        return rows[((y - heading) / (height - heading) * rows.size).toInt().coerceAtMost(rows.lastIndex)]
    }
}

/** Ignore horizontal travel after a hold. A reader can move a thumb off the
 * film to see the rows. Leaving the menu vertically clears the choice. */
internal class PosterHold(
    private val menu: PosterMenu,
    private val height: Float,
    private val origin: Offset,
    private val slop: Float,
    private val heading: Float = 0f,
) {
    private var engaged = false
    var selected: PosterAction? = null
        private set

    fun move(point: Offset) {
        if (!engaged && (point - origin).getDistance() < slop) return
        engaged = true
        selected = menu.at(point.y, height, heading)
    }

    fun release(point: Offset): PosterAction? = selected?.takeIf { it == menu.at(point.y, height, heading) }
}

@Composable
internal fun PhonePoster(
    title: String,
    identity: Any,
    onConnections: (() -> Unit)?,
    onDetails: (() -> Unit)? = null,
    onSave: (() -> Unit)? = null,
    onSelect: (() -> Unit)? = null,
    shape: PosterShape = PosterShape.Portrait,
    content: @Composable (Modifier) -> Unit,
) {
    if (onConnections == null) {
        content(Modifier)
        return
    }
    val rows = buildList {
        if (onDetails != null) add(PosterAction.Details)
        if (onSave != null) add(PosterAction.Save)
        if (onSelect != null) add(PosterAction.Select)
        add(PosterAction.Connections)
    }
    val menu = PosterMenu(shape, rows)
    var held by remember(identity, menu) { mutableStateOf(false) }
    var pinned by remember(identity, menu) { mutableStateOf(false) }
    var choice by remember(identity, menu) { mutableStateOf<PosterAction?>(null) }
    val turned = held || pinned
    val haptic = LocalHapticFeedback.current
    val angle by animateFloatAsState(if (turned) 180f else 0f, tween(255), label = "Poster actions")
    fun close() {
        held = false
        pinned = false
        choice = null
    }
    fun perform(action: PosterAction) {
        close()
        when (action) {
            PosterAction.Details -> onDetails?.invoke()
            PosterAction.Save -> onSave?.invoke()
            PosterAction.Select -> onSelect?.invoke()
            PosterAction.Connections -> onConnections()
        }
    }
    val latestPerform by rememberUpdatedState(::perform)
    if (turned) BackHandler { close() }

    // Let the front and the containing rail own taps and scrolling up to
    // the system timeout. Then take the rest of this one pointer stream,
    // including the release, before a button or neighbouring rail can act.
    val gestures = Modifier.pointerInput(identity, menu, pinned) {
        if (pinned) return@pointerInput
        awaitEachGesture {
            val first = awaitFirstDown(requireUnconsumed = false)
            val interrupted = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                do {
                    val event = awaitPointerEvent()
                    val finger = event.changes.singleOrNull()
                    if (finger == null || finger.id != first.id || finger.isConsumed || !finger.pressed ||
                        (finger.position - first.position).getDistance() > viewConfiguration.touchSlop) break
                } while (true)
                true
            }
            if (interrupted == true) return@awaitEachGesture
            val initial = size
            val height = menu.height(size.width.toFloat(), size.height.toFloat(), 48.dp.toPx())
            val drag = PosterHold(menu, height, currentEvent.changes.first().position, 8.dp.toPx(),
                menu.heading(height, 48.dp.toPx()))
            held = true
            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
            var release: PosterAction? = null
            try {
                do {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    val finger = event.changes.singleOrNull()
                    if (finger == null || finger.id != first.id || finger.isConsumed || size != initial) close()
                    if (held && finger != null) {
                        if (finger.pressed) {
                            drag.move(finger.position)
                            if (drag.selected != null && drag.selected != choice) {
                                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            }
                            choice = drag.selected
                        } else release = drag.release(finger.position)
                    }
                    event.changes.forEach { it.consume() }
                } while (event.changes.any { it.pressed })
            } finally {
                close()
            }
            release?.let(latestPerform)
        }
    }
    val shortcuts = Modifier.semantics {
        onLongClick("Turn over, $title") { pinned = true; true }
        customActions = rows.filter { it != PosterAction.Details }.map { action ->
            val label = if (action == PosterAction.Save) "Save to collection" else action.label
            CustomAccessibilityAction(label) { perform(action); true }
        }
    }
    // Keep keyboard focus on the actual card or its Play control. While
    // the menu is open, Enter must never activate that control underneath.
    Box(gestures.onPreviewKeyEvent { event ->
        val key = event.nativeKeyEvent
        val up = key.action == KeyEvent.ACTION_UP
        if (key.keyCode == KeyEvent.KEYCODE_MENU && !held) {
            if (up && !key.isCanceled) {
                if (pinned) close() else {
                    pinned = true
                    choice = PosterAction.Connections
                }
            }
            return@onPreviewKeyEvent true
        }
        if (!pinned) return@onPreviewKeyEvent false
        when (key.keyCode) {
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> {
                if (!up && !key.isCanceled) {
                    val step = if (key.keyCode == KeyEvent.KEYCODE_DPAD_UP) -1 else 1
                    val index = rows.indexOf(choice ?: PosterAction.Connections)
                    choice = rows[(index + step).coerceIn(rows.indices)]
                }
            }
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_SPACE ->
                if (up && !key.isCanceled) perform(choice ?: PosterAction.Connections)
            KeyEvent.KEYCODE_ESCAPE -> if (up && !key.isCanceled) close()
            else -> {
                if (key.keyCode == KeyEvent.KEYCODE_TAB || key.keyCode == KeyEvent.KEYCODE_DPAD_LEFT ||
                    key.keyCode == KeyEvent.KEYCODE_DPAD_RIGHT) close()
                return@onPreviewKeyEvent false
            }
        }
        true
    }) {
        Box(Modifier.graphicsLayer {
            rotationY = if (angle < 90f) angle else angle - 180f
            cameraDistance = 12 * density
        }.then(if (turned) Modifier.clearAndSetSemantics { } else Modifier)) {
            content(shortcuts)
        }
        if (turned || angle >= 90f) {
            BoxWithConstraints(Modifier.matchParentSize().graphicsLayer {
                rotationY = (angle - 180f).coerceAtLeast(-90f)
                cameraDistance = 12 * density
                alpha = if (angle < 90f) 0f else 1f
            }.then(if (pinned) Modifier.semantics { dismiss { close(); true } }
                .pointerInput(identity) { detectTapGestures { close() } }
            else Modifier.clearAndSetSemantics { })) {
                val width = maxWidth.value
                PosterMenuFace(menu, title, width, maxHeight.value, tv = false) {
                    rows.forEachIndexed { i, action ->
                        Box(Modifier.fillMaxWidth().weight(1f)) {
                            if (i > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(Colors.Muted.copy(alpha = .27f)))
                            val press = choice == action
                            val face = if (pinned) Modifier.semantics { selected = press }.clickable(role = Role.Button, onClickLabel = "${action.label}, $title") {
                                perform(action)
                            } else Modifier
                            PosterActionRow(action, press, width, face.matchParentSize())
                        }
                    }
                }
            }
        }
    }
}

// Reuse the cover's space and keep its caption in place. A wide row
// also contains its title and playback buttons, so carry the title onto
// the backdrop and cover the old controls completely.
@Composable
internal fun PosterMenuFace(
    menu: PosterMenu,
    title: String,
    width: Float,
    availableHeight: Float,
    tv: Boolean,
    content: @Composable ColumnScope.(Float) -> Unit,
) {
    val minRow = if (tv) 32f else 48f
    val height = menu.height(width, availableHeight, minRow)
    val heading = menu.heading(height, minRow)
    val edge = RoundedCornerShape(if (tv) 6.dp else 5.dp)
    Column(Modifier.fillMaxWidth().height(height.dp).clip(edge)
        .border(1.dp, Colors.Muted.copy(alpha = .45f), edge)) {
        if (heading > 0f) {
            Box(Modifier.fillMaxWidth().height(heading.dp)
                .background(Brush.verticalGradient(listOf(Colors.Canvas.copy(alpha = .32f), Colors.Drawer)))
                .padding(horizontal = 12.dp, vertical = 4.dp), contentAlignment = Alignment.BottomStart) {
                Text(title, color = Colors.Text, fontWeight = FontWeight.SemiBold,
                    fontSize = if (tv) 18.sp else 16.sp, maxLines = if (heading >= 70) 2 else 1,
                    overflow = TextOverflow.Ellipsis)
            }
        }
        Column(Modifier.weight(1f).fillMaxWidth()
            .background(Brush.linearGradient(listOf(Colors.Drawer, Colors.Canvas)))) {
            content((height - heading) / menu.rows.size)
        }
    }
}

@Composable
internal fun PosterActionRow(
    action: PosterAction, selected: Boolean, width: Float, modifier: Modifier, tvRow: Float? = null,
) {
    // Touch presses the row in. Remote focus keeps the type at its full size.
    val scale by animateFloatAsState(if (selected && tvRow == null) .95f else 1f, tween(90), label = "Press action")
    val active = if (selected) Modifier.background(Colors.Teal.copy(alpha = .17f)).border(1.5.dp, Colors.Teal) else Modifier
    val narrow = width < 132
    val inset = if (width < 94) 3f else if (narrow) 6f else 12f
    val textSpace = width - 2 * inset
    val density = LocalDensity.current
    val font = when {
        tvRow != null && width > 188 -> 17.sp
        narrow -> 13.sp
        else -> 15.sp
    }
    val withIcon = textSpace >= with(density) { font.toDp().value * 5.4f } + 22
    val room = textSpace - if (withIcon) (if (narrow) 20 else 28) else 0
    val fitted = minOf(font.value, with(density) { (room / 6.2f).dp.toSp().value }).sp
    val face = modifier.then(active).graphicsLayer { scaleX = scale; scaleY = scale }.padding(horizontal = inset.dp)
    if (!withIcon && tvRow != null) {
        Column(face, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
            if (tvRow >= 38) BrowseIcon(action.icon, size = 16.dp, tint = if (selected) Colors.Teal else Colors.Text)
            Text(action.label, fontSize = fitted, lineHeight = fitted * 1.35f, fontWeight = FontWeight.SemiBold,
                maxLines = 1, letterSpacing = 0.sp, color = if (selected) Colors.Teal else Colors.Text)
        }
        return
    }
    Row(face,
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(if (narrow) 5.dp else 9.dp)) {
        if (withIcon) BrowseIcon(action.icon, size = if (narrow) 15.dp else 19.dp,
            tint = if (action == PosterAction.Connections || selected) Colors.Teal else Colors.Text)
        Text(action.label, fontSize = fitted, fontWeight = FontWeight.SemiBold, maxLines = 1,
            letterSpacing = 0.sp, color = if (selected) Colors.Teal else Colors.Text)
    }
}
