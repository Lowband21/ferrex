package com.ferrex.android.ui.connections

import android.view.KeyEvent
import android.view.ViewConfiguration
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

/** Keep the real TV card focused through the turn and the return from a dialog.
 * Up and Down choose a row. Left and Right still reach the adjacent poster. */
@Composable
internal fun TurnablePoster(
    title: String,
    onConnections: (() -> Unit)?,
    onDetails: () -> Unit,
    identity: Any,
    shape: PosterShape = PosterShape.Portrait,
    content: @Composable () -> Unit,
) {
    if (onConnections == null) {
        content()
        return
    }
    var choice by remember(identity) { mutableStateOf<PosterAction?>(null) }
    val turned = choice != null
    var focused by remember { mutableStateOf(false) }
    val angle by animateFloatAsState(if (turned) 180f else 0f, tween(255), label = "Poster actions")
    fun open(row: PosterAction) {
        if (choice == null) return
        choice = null
        if (row == PosterAction.Details) onDetails() else onConnections()
    }
    val remote = Modifier.onFocusChanged {
        focused = it.hasFocus
        if (!it.hasFocus) choice = null
    }.onPreviewKeyEvent { event ->
        val key = event.nativeKeyEvent
        val up = key.action == KeyEvent.ACTION_UP
        when (key.keyCode) {
            KeyEvent.KEYCODE_MENU -> {
                if (up && !key.isCanceled) choice = if (turned) null else PosterAction.Connections
                true
            }
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                if (turned) {
                    if (up && !key.isCanceled) choice?.let(::open)
                    true
                } else if (up && !key.isCanceled && key.eventTime - key.downTime >= ViewConfiguration.getLongPressTimeout()) {
                    choice = PosterAction.Connections
                    true
                } else false
            }
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> {
                if (turned && !up && !key.isCanceled) {
                    choice = if (key.keyCode == KeyEvent.KEYCODE_DPAD_UP) PosterAction.Details else PosterAction.Connections
                }
                turned
            }
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT -> {
                choice = null
                false
            }
            else -> false
        }
    }.semantics {
        onLongClick("Turn over $title") { choice = PosterAction.Connections; true }
    }.focusGroup()

    if (turned) BackHandler { choice = null }
    Box(remote) {
        Box(Modifier.graphicsLayer {
            rotationY = if (angle < 90f) angle else angle - 180f
            cameraDistance = 12 * density
        }.then(if (turned) Modifier.clearAndSetSemantics { } else Modifier)) { content() }
        if (angle >= 90f || turned) {
            val latestOpen by rememberUpdatedState(::open)
            val menu = PosterMenu(shape, listOf(PosterAction.Details, PosterAction.Connections))
            BoxWithConstraints(Modifier.matchParentSize().graphicsLayer {
                rotationY = (angle - 180f).coerceAtLeast(-90f)
                cameraDistance = 12 * density
                alpha = if (angle < 90f) 0f else 1f
            }.pointerInput(identity, shape) {
                detectTapGestures { point ->
                    val height = menu.height(size.width.toFloat(), size.height.toFloat(), 32.dp.toPx())
                    menu.at(point.y, height, menu.heading(height, 32.dp.toPx()))?.let(latestOpen) ?: run { choice = null }
                }
            }) {
                val width = maxWidth.value
                PosterMenuFace(menu, title, width, maxHeight.value, tv = true) { rowHeight ->
                    menu.rows.forEach { action ->
                        val active = choice == action
                        val control = Modifier.fillMaxWidth().weight(1f).semantics {
                            if (active) liveRegion = LiveRegionMode.Polite
                            selected = active
                            role = Role.Button
                            contentDescription = "${action.label} for $title"
                            onClick(action.label) { open(action); true }
                        }
                        PosterActionRow(action, active, width, control, tvRow = rowHeight)
                    }
                }
            }
        }
        if (focused && !turned) {
            // Rails measure children at their natural width. A focus hint must
            // never widen a narrow poster or move the next film sideways.
            BoxWithConstraints(Modifier.matchParentSize().padding(4.dp), contentAlignment = Alignment.TopEnd) {
                val room = with(LocalDensity.current) { maxWidth.toSp() }
                Row(Modifier.background(Colors.Canvas.copy(alpha = .90f), RoundedCornerShape(4.dp))
                    .padding(4.dp).clearAndSetSemantics { contentDescription = "Hold OK for Connections" },
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (room >= 74.sp || room < 48.sp) {
                        BrowseIcon("connections", size = 14.dp, tint = Colors.Teal)
                    }
                    if (room >= 48.sp) {
                        Text("Hold OK", color = Colors.Text, style = MaterialTheme.typography.labelSmall,
                            fontSize = if (room >= 74.sp) 12.sp else 10.sp, letterSpacing = 0.sp, maxLines = 1)
                    }
                }
            }
        }
    }
}
