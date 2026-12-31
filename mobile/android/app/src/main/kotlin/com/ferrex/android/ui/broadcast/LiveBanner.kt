package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.*
import com.ferrex.android.ui.channels.LocalChannelBackInShell
import com.ferrex.android.ui.channels.channelFocus

/** Decoder-independent so the same header can be measured with a remote or a touch screen. */
internal data class LiveReadout(
    val title: String,
    val air: OnAir?,
    val at: Long?,
    val liveAiring: AirTime?,
    val lag: Long,
    val ended: Boolean,
    val growing: Boolean,
    val tuning: String? = null,
    val message: String? = null,
) {
    val behind
        get() = lag > 6L

    val status
        get() =
            when {
                tuning != null -> "Tuning"
                ended -> if (growing) "Recording finished" else "Buffered video"
                behind -> durationClock(lag * 1000L) + " behind live"
                growing -> "Recording now"
                else -> "LIVE"
            }
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun LiveBanner(
    info: LiveReadout,
    busy: Boolean,
    recordEnabled: Boolean,
    retry: Boolean,
    jump: () -> Unit,
    beginning: () -> Unit,
    switch: ((Int) -> Unit)?,
    record: (() -> Unit)?,
    dismiss: () -> Unit,
    onFocus: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    video: LiveVideoView? = null,
) {
    // The full-screen player has a separate window. Its Material controls
    // need D-pad input even when the guide already switched to remote mode.
    val remote = LocalChannelBackInShell.current
    if (remote) {
        val input = LocalInputModeManager.current
        LaunchedEffect(input) { input.requestInputMode(InputMode.Keyboard) }
    }
    val actions = remember { FocusRequester() }
    val close = remember { FocusRequester() }
    val transport = if (remote) video else null
    val hasActions =
        (!info.ended && info.behind) ||
            info.growing ||
            (switch != null && (!busy || info.tuning != null)) ||
            (record != null && recordEnabled)
    val entry = if (hasActions) actions else close
    DisposableEffect(transport, entry) {
        transport?.enterHeader = { entry.requestFocus() }
        onDispose { transport?.enterHeader = null }
    }
    val returnToLive: () -> Unit = {
        jump()
        // Jump disappears at the live edge. Keep focus in the player.
        transport?.focusTransport()
    }
    val air = info.air
    val position = info.at ?: air?.now
    val current = position?.let { air?.playing(it) }
    val next = position?.let { air?.following(it) }
    val station =
        if (air == null) info.title
        else listOf(air.number, air.station).filter { it.isNotBlank() }.joinToString("  ")
    val tint = MaterialTheme.colorScheme.primary
    BoxWithConstraints(
        modifier
            .fillMaxWidth()
            .background(
                Brush.verticalGradient(
                    0f to Color.Black.copy(.94f),
                    .76f to Color.Black.copy(.78f),
                    1f to Color.Transparent,
                )
            )
            .safeDrawingPadding()
            .padding(horizontal = if (remote) 36.dp else 16.dp)
            .onFocusChanged { onFocus(it.hasFocus) }
            .focusGroup()
    ) {
        // The Media3 pause and seek buttons occupy the middle of the picture.
        // Keep the action row above them even in a short landscape window.
        val font = LocalDensity.current.fontScale.coerceAtLeast(1f)
        val short = maxHeight / font < 432.dp
        val width = maxWidth / font
        val compact = width < 600.dp
        val largeTV = remote && width >= 720.dp && !short
        val controlText =
            if (largeTV) MaterialTheme.typography.titleMedium
            else MaterialTheme.typography.labelLarge
        val iconRecord = width < 362.dp
        val iconJump = width < 270.dp
        val split = iconJump && maxHeight >= 500.dp
        val location =
            listOfNotNull(
                    position?.takeIf { info.tuning == null }?.let { clock(it, "HH:mm") },
                    station.takeIf { info.tuning == null && current != null },
                )
                .joinToString("   ·   ")
        val status =
            listOfNotNull(
                    info.status,
                    location.takeIf { it.isNotBlank() },
                    "Recording now".takeIf { info.tuning == null && air?.own_recording == true },
                )
                .joinToString("   ·   ")
        val title = info.tuning ?: current?.title ?: station
        val fullTitle = info.tuning ?: current?.label ?: station
        Column(
            Modifier.fillMaxWidth()
                .padding(top = if (short) 2.dp else if (largeTV) 24.dp else 10.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(if (short) 0.dp else 4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(
                        if (iconJump) info.status else status,
                        modifier = Modifier.clearAndSetSemantics { contentDescription = status },
                        color = tint,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = controlText,
                    )
                    Text(
                        if (iconJump) title else fullTitle,
                        modifier = Modifier.clearAndSetSemantics { contentDescription = fullTitle },
                        color = Color.White,
                        style =
                            if (short) MaterialTheme.typography.titleMedium
                            else if (largeTV) MaterialTheme.typography.headlineSmall
                            else MaterialTheme.typography.titleLarge,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                IconButton(
                    dismiss,
                    Modifier.focusRequester(close)
                        .onPreviewKeyEvent {
                            if (
                                transport == null ||
                                    it.type != KeyEventType.KeyDown ||
                                    it.key != Key.DirectionDown
                            )
                                false
                            else if (hasActions) {
                                actions.requestFocus()
                                true
                            } else transport.focusTransport()
                        }
                        .channelFocus()
                        .size(48.dp),
                ) {
                    Icon(Icons.Default.Close, "Close", tint = Color.White)
                }
            }
            if (split && location.isNotBlank()) {
                Text(
                    location,
                    Modifier.clearAndSetSemantics {},
                    color = Color.White.copy(.86f),
                    style =
                        if (largeTV) MaterialTheme.typography.bodyLarge
                        else MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (!short && info.tuning == null && next != null) {
                Text(
                    (if (!info.ended && next == info.liveAiring) "Live now   " else "Next   ") +
                        clock(next.start, "HH:mm") +
                        "   " +
                        next.title,
                    color = Color.White.copy(.85f),
                    style =
                        if (largeTV) MaterialTheme.typography.bodyLarge
                        else MaterialTheme.typography.bodyMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            val pad = PaddingValues(horizontal = if (compact) 12.dp else 20.dp)
            Row(
                modifier =
                    Modifier.focusRequester(actions)
                        .onPreviewKeyEvent {
                            it.type == KeyEventType.KeyDown &&
                                it.key == Key.DirectionDown &&
                                transport?.focusTransport() == true
                        }
                        .focusGroup(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(if (compact) 6.dp else 10.dp),
            ) {
                if (!info.ended && info.behind) {
                    if (iconJump) {
                        FilledIconButton(
                            returnToLive,
                            Modifier.channelFocus().size(48.dp).semantics {
                                contentDescription = "Jump to live"
                            },
                        ) {
                            val ink = LocalContentColor.current
                            Canvas(Modifier.size(22.dp)) {
                                drawPath(
                                    Path().apply {
                                        moveTo(size.width * .14f, size.height * .1f)
                                        lineTo(size.width * .74f, size.height / 2f)
                                        lineTo(size.width * .14f, size.height * .9f)
                                        close()
                                    },
                                    ink,
                                )
                                drawLine(
                                    ink,
                                    Offset(size.width * .86f, size.height * .1f),
                                    Offset(size.width * .86f, size.height * .9f),
                                    2.dp.toPx(),
                                )
                            }
                        }
                    } else
                        Button(returnToLive, Modifier.channelFocus(), contentPadding = pad) {
                            Text("Jump to live", maxLines = 1, style = controlText)
                        }
                }
                if (info.growing) {
                    FilledTonalButton(beginning, Modifier.channelFocus(), contentPadding = pad) {
                        Text("Beginning", maxLines = 1, style = controlText)
                    }
                }
                if (switch != null) {
                    for (direction in listOf(-1, 1)) {
                        val description = if (direction < 0) "Previous channel" else "Next channel"
                        FilledTonalButton(
                            { switch(direction) },
                            Modifier.channelFocus().semantics { contentDescription = description },
                            enabled = !busy || info.tuning != null,
                            contentPadding = if (compact) PaddingValues(horizontal = 6.dp) else pad,
                        ) {
                            Text(
                                (if (compact) "CH" else "Channel") +
                                    (if (direction < 0) " −" else " +"),
                                maxLines = 1,
                                style = controlText,
                            )
                        }
                    }
                }
                if (record != null) {
                    val text = if (retry) "Retry recording" else "Record now"
                    if (iconRecord || (retry && width < 430.dp)) {
                        FilledTonalIconButton(
                            record,
                            Modifier.channelFocus().size(48.dp).semantics {
                                contentDescription = text
                            },
                            enabled = recordEnabled,
                        ) {
                            if (retry) Icon(Icons.Default.Refresh, null)
                            else {
                                val ink = LocalContentColor.current
                                Canvas(Modifier.size(22.dp)) {
                                    drawCircle(ink, 10.dp.toPx(), style = Stroke(1.5.dp.toPx()))
                                    drawCircle(
                                        if (!recordEnabled) ink else Color(0xffff796d),
                                        6.dp.toPx(),
                                    )
                                }
                            }
                        }
                    } else
                        FilledTonalButton(
                            record,
                            Modifier.channelFocus(),
                            enabled = recordEnabled,
                            contentPadding = pad,
                        ) {
                            Text(text, maxLines = 1, style = controlText)
                        }
                }
            }
            if (info.tuning != null) LinearProgressIndicator(Modifier.fillMaxWidth())
            else
                info.message?.let {
                    Text(
                        it,
                        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        color = Color.White,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
        }
    }
}
