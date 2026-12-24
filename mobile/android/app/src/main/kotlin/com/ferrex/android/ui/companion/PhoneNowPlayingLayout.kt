package com.ferrex.android.ui.companion

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.presentation.core.Queue

/** Scroll as one sheet on a narrow phone. On a wide screen the controls stay put as devices scroll. */
@Composable
internal fun PhoneNowPlayingLayout(
    onCollapse: () -> Unit,
    destinations: (@Composable () -> Unit)?,
    modifier: Modifier = Modifier,
    headerDrag: Modifier = Modifier,
    title: String = "Now Playing",
    playback: @Composable () -> Unit,
) {
    Column(modifier.widthIn(max = 920.dp).fillMaxWidth().semantics { paneTitle = title }) {
        Column(Modifier.fillMaxWidth().then(headerDrag).padding(top = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.size(36.dp, 4.dp).background(T.Muted.copy(alpha = .45f), CircleShape))
            Row(Modifier.fillMaxWidth().padding(start = 8.dp, end = 20.dp),
                verticalAlignment = Alignment.CenterVertically) {
                CompanionIconButton("down", "Collapse $title",
                    modifier = Modifier.size(48.dp).testTag("remote-collapse"), onClick = onCollapse)
                Text(title, modifier = Modifier.semantics { heading() },
                    color = T.Text, fontSize = 17.sp, lineHeight = 23.sp, fontWeight = FontWeight.SemiBold)
            }
        }
        BoxWithConstraints(Modifier.fillMaxWidth().weight(1f, fill = false)) {
            // A cutout and a side navigation bar can reduce a landscape phone below 600 dp.
            val sideBySide = maxWidth >= 600.dp || (maxWidth >= 520.dp && maxHeight < 440.dp)
            val inset = if (maxWidth < 360.dp || (sideBySide && maxWidth < 600.dp)) 16.dp else 20.dp
            if (sideBySide && destinations != null) {
                Row(Modifier.fillMaxWidth().padding(horizontal = inset), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
                    Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 4.dp, bottom = 16.dp)) {
                        playback()
                    }
                    Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 4.dp, bottom = 16.dp)) {
                        destinations()
                    }
                }
            } else {
                Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
                    .padding(start = inset, end = inset, top = 4.dp, bottom = 20.dp)) {
                    playback()
                    if (destinations != null) {
                        HorizontalDivider(Modifier.padding(top = 12.dp, bottom = 16.dp), color = T.Muted.copy(alpha = .16f))
                        destinations()
                    }
                }
            }
        }
    }
}

@Composable
internal fun NowPlayingIdentity(title: String, subtitle: String?, output: String, deviceIcon: String,
    artwork: (@Composable (Modifier) -> Unit)? = null) {
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        if (LocalDensity.current.fontScale <= 1.4f) {
            artwork?.invoke(Modifier.width(56.dp).aspectRatio(2f / 3f).clip(RoundedCornerShape(6.dp)))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                CompanionIcon(deviceIcon, Modifier.size(17.dp), T.Teal)
                Text(output, color = T.Teal, fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Text(title, color = T.Text, fontSize = 21.sp, lineHeight = 26.sp, fontWeight = FontWeight.SemiBold,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
            subtitle?.takeIf { it.isNotBlank() && it != title }?.let {
                Text(it, color = T.Muted, fontSize = 14.sp, lineHeight = 19.sp, maxLines = 2,
                    overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
internal fun NowPlayingSkip(seconds: Long, enabled: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val back = seconds < 0
    val amount = kotlin.math.abs(seconds)
    val label = if (back) "Back $amount seconds" else "Forward $amount seconds"
    val tint = if (enabled) T.Text else T.Muted.copy(alpha = .4f)
    IconButton(onClick, modifier.size(48.dp).semantics { contentDescription = label }, enabled = enabled) {
        Box(Modifier.size(30.dp).clearAndSetSemantics {}, contentAlignment = Alignment.Center) {
            CompanionIcon(if (back) "back" else "forward", Modifier.fillMaxSize(), tint)
            // The number is part of the glyph. The full action is available to TalkBack.
            Text(amount.toString(), color = tint, modifier = Modifier.offset(y = 2.dp),
                fontSize = with(LocalDensity.current) { 10.dp.toSp() },
                lineHeight = with(LocalDensity.current) { 12.dp.toSp() }, fontWeight = FontWeight.Bold)
        }
    }
}

@Composable
internal fun NowPlayingToggle(playing: Boolean, enabled: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val label = if (playing) "Pause" else "Play"
    Box(modifier.size(60.dp).clip(CircleShape).background(if (enabled) T.PlayAction else T.DetailsAction)
        .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) {
        CompanionIcon(if (playing) "pauseSolid" else "playSolid", Modifier.size(30.dp), if (enabled) T.Canvas else T.Muted)
    }
}

@Composable
internal fun NowPlayingQueue(queue: Queue, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(top = 10.dp).heightIn(min = 52.dp)
        .clip(RoundedCornerShape(12.dp)).background(T.Drawer).testTag("now-playing-queue")
        .clickable(role = Role.Button, onClickLabel = "Open play queue", onClick = onClick)
        .padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        CompanionIcon("queue", tint = T.Teal)
        Text(queue.upNextLabel, modifier = Modifier.weight(1f), color = T.Text,
            fontSize = 14.sp, lineHeight = 19.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        CompanionIcon("right", Modifier.size(18.dp), T.Muted)
    }
}

/** Keep a full-width scrubber for larger type. Only commit a seek on release. */
@Composable
internal fun NowPlayingProgress(positionMs: Long?, durationMs: Long?, label: String, enabled: Boolean,
    modifier: Modifier = Modifier, onSeek: (Long) -> Unit) {
    val duration = durationMs?.takeIf { it > 0 }
    val position = positionMs?.takeIf { it >= 0 }
    if (position == null || duration == null) {
        val knownTime = position?.let { "${it.timeLabel()} elapsed" } ?: duration?.let { "${it.timeLabel()} total" }
        if (knownTime == null) Spacer(Modifier.height(16.dp))
        else Text(knownTime, color = T.Muted, fontSize = 12.sp, lineHeight = 17.sp,
            modifier = Modifier.padding(vertical = 8.dp))
        return
    }
    var dragging by remember(enabled) { mutableStateOf<Float?>(null) }
    val shown = dragging?.let { (it.toDouble() * duration).toLong() } ?: position.coerceAtMost(duration)
    val elapsed = shown.timeLabel()
    val total = duration.timeLabel()
    @Composable fun track(trackModifier: Modifier) {
        CompanionSlider(value = dragging ?: (shown.toDouble() / duration).toFloat(), enabled = enabled,
            onValueChange = { dragging = it },
            onValueChangeFinished = {
                val candidate = dragging
                dragging = null
                if (enabled && candidate != null) onSeek((candidate.toDouble() * duration).toLong().coerceIn(0, duration))
            },
            modifier = trackModifier.then(modifier).semantics {
                contentDescription = label
                stateDescription = "$elapsed of $total"
            })
    }
    @Composable fun time(text: String, highlighted: Boolean = false) {
        Text(text, color = if (highlighted) T.Teal else T.Muted, fontSize = 12.sp, lineHeight = 17.sp,
            maxLines = 1, modifier = Modifier.clearAndSetSemantics {})
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        if (maxWidth < 260.dp * LocalDensity.current.fontScale) {
            Column(Modifier.padding(bottom = 8.dp)) {
                track(Modifier.fillMaxWidth())
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    time(elapsed, dragging != null)
                    time(total)
                }
            }
        } else {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                time(elapsed, dragging != null)
                track(Modifier.weight(1f))
                time(total)
            }
        }
    }
}

private fun Long.timeLabel(): String {
    val seconds = this / 1000
    val hours = seconds / 3600
    val minutes = (seconds % 3600) / 60
    val rest = (seconds % 60).toString().padStart(2, '0')
    return if (hours > 0) "$hours:${minutes.toString().padStart(2, '0')}:$rest" else "$minutes:$rest"
}
