package com.ferrex.android.ui.connections

import android.view.KeyEvent
import android.view.ViewConfiguration
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

@Composable
internal fun ConnectionCorner(modifier: Modifier = Modifier, turned: Boolean = false) {
    Box(modifier.size(30.dp).background(Colors.Canvas.copy(alpha = .90f), CircleShape),
        contentAlignment = Alignment.Center) {
        BrowseIcon(if (turned) "close" else "connections", size = 18.dp, tint = Colors.Teal)
    }
}

/**
 * Home and Browse keep ownership of the front face and all its actions. A small corner
 * control turns the card on touch. TV keeps the real card focused throughout the turn,
 * so directional navigation and return from a dialog still use its original requester.
 */
@Composable
internal fun TurnablePoster(
    title: String,
    onConnections: (() -> Unit)?,
    tv: Boolean = false,
    identity: String = title,
    content: @Composable () -> Unit,
) {
    if (onConnections == null) {
        content()
        return
    }
    var turned by remember(identity) { mutableStateOf(false) }
    var focused by remember { mutableStateOf(false) }
    val angle by animateFloatAsState(if (turned) 180f else 0f, tween(270), label = "Poster actions")
    fun open() {
        if (!turned) return
        turned = false
        onConnections()
    }
    val remote = if (!tv) Modifier else Modifier.onFocusChanged {
        focused = it.hasFocus
        if (!it.hasFocus) turned = false
    }.onPreviewKeyEvent { event ->
        val key = event.nativeKeyEvent
        val up = key.action == KeyEvent.ACTION_UP
        when (key.keyCode) {
            KeyEvent.KEYCODE_MENU -> {
                if (up && !key.isCanceled) turned = !turned
                true
            }
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                if (turned) {
                    if (up && !key.isCanceled) open()
                    true
                } else if (up && !key.isCanceled && key.eventTime - key.downTime >= ViewConfiguration.getLongPressTimeout()) {
                    turned = true
                    true
                } else false
            }
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> {
                turned = false
                false
            }
            else -> false
        }
    }.semantics {
        onLongClick("Turn over $title") { turned = true; true }
    }.focusGroup()

    if (turned) BackHandler { turned = false }
    Box(remote) {
        Box(Modifier.graphicsLayer {
            rotationY = angle.coerceAtMost(90f)
            cameraDistance = 12 * density
            alpha = if (angle >= 90f) 0f else 1f
        }.then(if (turned) Modifier.clearAndSetSemantics { } else Modifier)) { content() }
        if (angle >= 90f || turned) {
            // Keep the original D-pad target. A pointer on the reverse must never
            // reach Play or Details on the face underneath.
            val latestOpen by rememberUpdatedState(::open)
            val face = if (tv) Modifier.pointerInput(identity) {
                detectTapGestures { latestOpen() }
            }.semantics {
                liveRegion = LiveRegionMode.Polite
                contentDescription = "Connections for $title"
                onClick("Connections") { open(); true }
            } else Modifier.clickable(role = Role.Button, onClickLabel = "Connections for $title", onClick = ::open)
            val shape = RoundedCornerShape(8.dp)
            BoxWithConstraints(Modifier.matchParentSize().graphicsLayer {
                rotationY = (angle - 180f).coerceAtLeast(-90f)
                cameraDistance = 12 * density
            }.background(Brush.linearGradient(listOf(Colors.DetailsAction, Colors.Canvas)), shape)
                .then(if (focused) Modifier.border(2.dp, Colors.Teal, shape) else Modifier)
                .then(face).padding(4.dp), contentAlignment = Alignment.Center) {
                val width = with(LocalDensity.current) { maxWidth.toSp() }
                val roomy = width >= 86.sp
                val caption = if (width >= 68.sp) "Connections" else "Explore"
                val showTitle = maxHeight >= with(LocalDensity.current) { (if (roomy) 108.sp else 92.sp).toDp() }
                Column(horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    BrowseIcon("connections", size = if (roomy) 28.dp else 21.dp, tint = Colors.Teal)
                    Text(caption, style = MaterialTheme.typography.labelMedium, color = Colors.Teal,
                        fontSize = if (roomy) 13.sp else 11.sp, letterSpacing = 0.sp,
                        fontWeight = FontWeight.Bold, maxLines = 1, textAlign = TextAlign.Center)
                    if (showTitle) {
                        Box(Modifier.width(22.dp).height(1.dp).background(Colors.Teal))
                        Text(title, style = MaterialTheme.typography.labelMedium, color = Colors.Text,
                            fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis,
                            textAlign = TextAlign.Center)
                    }
                }
            }
        }
        if (!tv) {
            IconButton(onClick = { turned = !turned },
                modifier = Modifier.align(Alignment.TopEnd).size(48.dp).semantics {
                    contentDescription = if (turned) "Show poster, $title" else "Turn over, $title"
                    if (!turned) onClick(label = "Show Connections", action = null)
                }) {
                ConnectionCorner(turned = turned)
            }
        } else if (focused && !turned) {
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
