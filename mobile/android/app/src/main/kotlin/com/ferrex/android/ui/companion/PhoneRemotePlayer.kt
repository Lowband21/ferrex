package com.ferrex.android.ui.companion

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.remote.DeviceKey
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import kotlin.math.roundToInt

/** A followed session rendering on another device; all facts come from the pushed roster. */
internal data class RemotePlayingUi(val title: String, val subtitle: String?, val device: String, val deviceIcon: String,
    val playing: Boolean, val positionUs: Long?, val durationUs: Long?, val volume: Float?, val hasNext: Boolean)

internal data class RemoteDeviceUi(val key: DeviceKey, val name: String, val icon: String, val status: String?,
    val renderingHere: Boolean, val selected: Boolean, val enabled: Boolean,
    val self: Boolean = false, val offline: Boolean = false, val primaryAction: String? = null)

/**
 * What the persistent remote player shows. `playing` drives the mini-player and Now
 * Playing; without it, `target` names where Play goes (null: nothing to show).
 */
internal data class RemotePlayerUi(val playing: RemotePlayingUi?, val target: String?, val targetIcon: String,
    val devices: List<RemoteDeviceUi>, val notice: String?, val pending: Boolean = false)

internal class RemotePlayerActions(val toggle: () -> Unit, val seekTo: (Long) -> Unit, val skip: (Long) -> Unit,
    val next: () -> Unit, val volume: (Float) -> Unit, val chooseDevice: (RemoteDeviceUi) -> Unit, val openTargets: () -> Unit,
    val cancel: () -> Unit = {})

internal fun deviceIcon(platform: String) = when (platform) {
    "android-tv" -> "tv"
    "android-phone" -> "phone"
    else -> "desktop"
}
internal fun platformLabel(platform: String) = when (platform) {
    "android-tv" -> "TV"
    "android-phone" -> "Phone"
    else -> "Desktop"
}

/**
 * Persistent remote player for every app surface. The bar takes the bottom of the
 * screen (and its gesture inset) so surfaces above it are never covered; dragging it
 * up, or tapping it, opens the expanded Now Playing over everything.
 */
@Composable internal fun PhoneRemotePlayerHost(bar: (@Composable () -> Unit)?, expanded: Boolean,
    panel: @Composable () -> Unit, content: @Composable () -> Unit) {
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            // The bar owns the navigation inset; surfaces above it must not reserve it again.
            Box(Modifier.weight(1f).then(if (bar != null) Modifier.consumeWindowInsets(WindowInsets.navigationBars) else Modifier)) {
                content()
            }
            bar?.invoke()
        }
        AnimatedVisibility(expanded, enter = slideInVertically { it } + fadeIn(), exit = slideOutVertically { it } + fadeOut()) {
            panel()
        }
    }
}

@Composable private fun rememberVerticalDrag(limitPx: Float, onRelease: (Float, Float) -> Unit): Pair<Float, Modifier> {
    var offset by remember { mutableFloatStateOf(0f) }
    val modifier = Modifier.draggable(orientation = Orientation.Vertical,
        state = rememberDraggableState { delta -> offset = (offset + delta).coerceIn(-limitPx, limitPx) },
        onDragStopped = { velocity -> onRelease(offset, velocity); offset = 0f })
    return offset to modifier
}

/** Mini-player while another device plays; a slim target bar otherwise. */
@Composable internal fun PhoneRemoteBar(ui: RemotePlayerUi, onExpand: () -> Unit, actions: RemotePlayerActions) {
    val playing = ui.playing
    val threshold = with(LocalDensity.current) { 40.dp.toPx() }
    val (offset, drag) = rememberVerticalDrag(threshold * 2) { moved, velocity ->
        if (playing != null && (moved < -threshold || velocity < -900f)) onExpand()
    }
    CompanionTheme {
        Column(Modifier.fillMaxWidth().offset { IntOffset(0, offset.coerceAtMost(0f).roundToInt()) }
            .background(T.Drawer).testTag("remote-bar")) {
            if (playing != null) {
                val progress = playing.positionUs?.let { position -> playing.durationUs?.takeIf { it > 0 }?.let { (position.toFloat() / it).coerceIn(0f, 1f) } }
                if (progress != null) LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth().height(2.dp),
                    color = T.Teal, trackColor = T.Muted.copy(alpha = .18f), drawStopIndicator = {})
                else HorizontalDivider(color = T.Teal.copy(alpha = .25f))
                Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).then(drag).clickable(role = Role.Button, onClick = onExpand)
                    .semantics { contentDescription = "Now Playing on ${playing.device}: ${playing.title}. Swipe up for controls" }
                    .padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    CompanionIcon(playing.deviceIcon, tint = T.Teal)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                        Text(playing.title, fontSize = 14.sp, lineHeight = 19.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(ui.notice ?: "On ${playing.device}", color = if (ui.notice != null) T.Muted else T.Teal, fontSize = 12.sp,
                            lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    if (ui.pending) TextButton(onClick = actions.cancel) { Text("Cancel") }
                    CompanionIconButton(if (playing.playing) "pause" else "play",
                        if (playing.playing) "Pause on ${playing.device}" else "Play on ${playing.device}",
                        modifier = Modifier.size(48.dp).testTag("remote-bar-toggle"), onClick = actions.toggle)
                }
            } else if (ui.target != null) {
                HorizontalDivider(color = T.Muted.copy(alpha = .14f))
                Row(Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable(role = Role.Button, onClick = actions.openTargets)
                    .semantics { contentDescription = "Play on ${ui.target}. Choose device" }.testTag("remote-target")
                    .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    CompanionIcon(ui.targetIcon, tint = T.Muted)
                    Spacer(Modifier.width(10.dp))
                    Text(ui.target, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    if (ui.pending) TextButton(onClick = actions.cancel) { Text("Cancel") }
                    CompanionIcon("down", tint = T.Muted)
                }
            }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
    }
}

/** Expanded, remote-focused Now Playing. Choosing a device moves playback there. */
@Composable internal fun PhoneRemoteNowPlayingPanel(ui: RemotePlayerUi, actions: RemotePlayerActions, onCollapse: () -> Unit,
    artwork: (@Composable (Modifier) -> Unit)? = null,
    queue: com.ferrex.presentation.core.Queue? = null, onOpenQueue: (() -> Unit)? = null) {
    val playing = ui.playing
    val threshold = with(LocalDensity.current) { 72.dp.toPx() }
    val (offset, drag) = rememberVerticalDrag(threshold * 4) { moved, velocity -> if (moved > threshold || velocity > 900f) onCollapse() }
    CompanionTheme {
        Box(Modifier.fillMaxSize().offset { IntOffset(0, offset.coerceAtLeast(0f).roundToInt()) }.background(T.Canvas)
            .windowInsetsPadding(WindowInsets.safeDrawing).testTag("remote-now-playing"), contentAlignment = Alignment.TopCenter) {
            Column(Modifier.widthIn(max = 640.dp).fillMaxSize()) {
                // Header: the drag handle collapses back to the bar.
                Column(Modifier.fillMaxWidth().then(drag).padding(top = 6.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Box(Modifier.width(36.dp).height(4.dp).clip(RoundedCornerShape(2.dp)).background(T.Muted.copy(alpha = .4f)))
                    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                        CompanionIconButton("down", "Collapse Now Playing", modifier = Modifier.size(48.dp).testTag("remote-collapse"), onClick = onCollapse)
                        Text("Now Playing", fontSize = 16.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    }
                }
                Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    if (playing == null) {
                        Text("Nothing is playing on another device.", color = T.Muted)
                    } else {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            CompanionIcon(playing.deviceIcon, tint = T.Teal)
                            Spacer(Modifier.width(8.dp))
                            Text("Playing on ${playing.device}", color = T.Teal, fontSize = 14.sp)
                        }
                        val art = Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(RoundedCornerShape(6.dp))
                        if (artwork != null) artwork(art)
                        else Box(art.background(T.Drawer), contentAlignment = Alignment.Center) { CompanionIcon(playing.deviceIcon, tint = T.Muted) }
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(playing.title, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, maxLines = 3, overflow = TextOverflow.Ellipsis)
                            playing.subtitle?.let { Text(it, color = T.Muted, fontSize = 14.sp) }
                        }
                        RemoteScrubber(playing, actions)
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly, verticalAlignment = Alignment.CenterVertically) {
                            CompanionIconButton("back", "Back 10 seconds", modifier = Modifier.size(56.dp).testTag("remote-back")) { actions.skip(-10_000_000) }
                            CompanionIconButton(if (playing.playing) "pause" else "play", if (playing.playing) "Pause" else "Play",
                                modifier = Modifier.size(72.dp).testTag("remote-toggle"), onClick = actions.toggle)
                            CompanionIconButton("forward", "Forward 30 seconds", modifier = Modifier.size(56.dp).testTag("remote-forward")) { actions.skip(30_000_000) }
                            if (playing.hasNext) CompanionIconButton("next", "Next", modifier = Modifier.size(56.dp), onClick = actions.next)
                        }
                        playing.volume?.let { RemoteVolume(it, playing.device, actions) }
                        if (queue != null && onOpenQueue != null) {
                            Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(role = Role.Button, onClick = onOpenQueue)
                                .padding(vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text(queue.upNextLabel, modifier = Modifier.weight(1f), fontSize = 15.sp,
                                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                                Text("Queue", color = T.Teal, fontSize = 14.sp)
                            }
                        }
                    }
                    ui.notice?.let { Text(it, color = T.Muted, fontSize = 14.sp) }
                    if (ui.pending) TextButton(onClick = actions.cancel) { Text("Cancel") }
                    Text(if (playing != null) "Devices" else "Play on", color = T.Muted, fontSize = 12.sp)
                    Column(Modifier.testTag("remote-devices")) {
                        RemoteDeviceList(ui.devices, moving = playing != null, onChoose = actions.chooseDevice)
                        if (ui.devices.isEmpty()) Text("No other devices are running Ferrex.", color = T.Muted, fontSize = 14.sp)
                    }
                    Spacer(Modifier.height(12.dp))
                }
            }
        }
    }
}

@Composable private fun RemoteScrubber(playing: RemotePlayingUi, actions: RemotePlayerActions) {
    val duration = playing.durationUs?.takeIf { it > 0 }
    val position = playing.positionUs
    var dragging by remember(playing.device, playing.title) { mutableStateOf<Float?>(null) }
    Column {
        if (duration != null && position != null) CompanionSlider(
            value = dragging ?: (position.toDouble() / duration).toFloat().coerceIn(0f, 1f), onValueChange = { dragging = it },
            enabled = true, onValueChangeFinished = { dragging?.let { actions.seekTo((it.toDouble() * duration).toLong()) }; dragging = null },
            modifier = Modifier.testTag("remote-seek").semantics { contentDescription = "Seek on ${playing.device}" })
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            val shown = dragging?.let { d -> duration?.let { (d.toDouble() * it).toLong() } } ?: position
            Text(shown.remoteTime(), color = if (dragging != null) T.Teal else T.Muted, fontSize = 12.sp)
            Text(duration.remoteTime(), color = T.Muted, fontSize = 12.sp)
        }
    }
}

@Composable private fun RemoteVolume(volume: Float, device: String, actions: RemotePlayerActions) {
    var dragging by remember(device) { mutableStateOf<Float?>(null) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        CompanionIcon("volume", tint = T.Muted)
        Spacer(Modifier.width(8.dp))
        CompanionSlider(value = dragging ?: volume, onValueChange = { dragging = it }, enabled = true,
            onValueChangeFinished = { dragging?.let(actions.volume); dragging = null },
            modifier = Modifier.weight(1f).testTag("remote-volume").semantics { contentDescription = "Volume on $device" })
        Text("${((dragging ?: volume) * 100).roundToInt()}%", color = T.Muted, fontSize = 12.sp, modifier = Modifier.padding(start = 8.dp))
    }
}

@Composable internal fun RemoteDeviceList(devices: List<RemoteDeviceUi>, moving: Boolean, onChoose: (RemoteDeviceUi) -> Unit) {
    var offlineExpanded by remember { mutableStateOf(false) }
    devices.filterNot { it.offline }.forEach { device -> RemoteDeviceRow(device,moving) { onChoose(device) } }
    val offline=devices.filter { it.offline }
    if(offline.isNotEmpty()) {
        TextButton(onClick={offlineExpanded=!offlineExpanded},modifier=Modifier.fillMaxWidth().heightIn(min=48.dp)) {
            Text("Offline (${offline.size})${if(offlineExpanded) " · Hide" else " · Show"}")
        }
        if(offlineExpanded) offline.forEach { device -> RemoteDeviceRow(device,moving) { onChoose(device) } }
    }
}

@Composable internal fun RemoteDeviceRow(device: RemoteDeviceUi, moving: Boolean, onClick: () -> Unit) {
    val enabled=device.enabled && !device.renderingHere
    val action=device.primaryAction ?: if(moving) "Move here" else "Play here"
    Row(Modifier.fillMaxWidth().padding(vertical=4.dp).clip(RoundedCornerShape(12.dp)).background(T.Drawer)
        .clickable(enabled=enabled,role=Role.Button,onClick=onClick)
        .semantics { contentDescription="$action on ${device.name}"; device.status?.let { stateDescription=it } }
        .testTag("remote-device:${device.key.client_device_id.value}").padding(12.dp),verticalAlignment=Alignment.CenterVertically) {
        CompanionIcon(device.icon,tint=if(device.renderingHere) T.Teal else T.Muted)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(device.name,fontSize=15.sp,maxLines=2,overflow=TextOverflow.Ellipsis)
            if(device.self) Text("This device",fontSize=12.sp,color=T.Teal)
            device.status?.let { Text(it,color=T.Muted,fontSize=12.sp) }
        }
        Spacer(Modifier.width(8.dp))
        Box(Modifier.width(112.dp),contentAlignment=Alignment.CenterEnd) {
            if(device.renderingHere) CompanionIcon("check",tint=T.Teal)
            else TextButton(enabled=enabled,onClick=onClick,modifier=Modifier.heightIn(min=48.dp)) { Text(action) }
        }
    }
}

private fun Long?.remoteTime(): String {
    val seconds = (this ?: return "--:--") / 1_000_000
    val hours = seconds / 3600
    val minutes = (seconds % 3600) / 60
    val rest = (seconds % 60).toString().padStart(2, '0')
    return if (hours > 0) "$hours:${minutes.toString().padStart(2, '0')}:$rest" else "$minutes:$rest"
}
