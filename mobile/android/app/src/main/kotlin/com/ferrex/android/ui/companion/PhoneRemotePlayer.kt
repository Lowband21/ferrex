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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.BuildConfig
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.remote.core.Rendering
import kotlin.math.roundToInt

/** A followed session rendering on another device; all facts come from the pushed roster. */
internal data class RemotePlayingUi(val title: String, val subtitle: String?, val device: String, val deviceIcon: String,
    val rendering: Rendering, val positionUs: Long?, val durationUs: Long?, val volume: Float?, val hasNext: Boolean, val controlOnly: Boolean = false) {
    val playing get() = rendering == Rendering.PLAYING
}

/** Transport commands never take over the device list or scroll it into view. */
internal data class RemotePlayerUi(
    val playing: RemotePlayingUi?,
    val devices: List<RemoteDeviceUi> = emptyList(),
    val transfer: String? = null,
    val targetIcon: String = "desktop",
    val connected: Boolean = true,
) {
    val transferring get() = transfer != null
}

internal class RemotePlayerActions(val toggle: () -> Unit, val seekTo: (Long) -> Unit, val skip: (Long) -> Unit,
    val next: () -> Unit, val volume: (Float) -> Unit, val chooseDevice: (RemoteDeviceUi) -> Unit,
    val cancel: () -> Unit = {})

internal fun deviceIcon(platform: String) = when (platform) {
    "android-tv" -> "tv"
    "android-phone", "ios" -> "phone"
    else -> "desktop"
}
internal fun platformLabel(platform: String) = when (platform) {
    "android-tv" -> "TV"
    "android-phone" -> "Phone"
    "ios" -> "iPhone or iPad"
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
                        Text(ui.transfer ?: "On ${playing.device}", color = if (ui.transferring) T.Muted else T.Teal, fontSize = 12.sp,
                            lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    if (ui.transferring) TextButton(onClick = actions.cancel) { Text("Cancel") }
                    CompanionIconButton(if (playing.playing) "pause" else "play",
                        if (playing.playing) "Pause on ${playing.device}" else "Play on ${playing.device}",
                        enabled = !ui.transferring, modifier = Modifier.size(48.dp).testTag("remote-bar-toggle"), onClick = actions.toggle)
                }
            } else if (ui.transfer != null) {
                HorizontalDivider(color = T.Muted.copy(alpha = .14f))
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button, onClick = onExpand)
                    .semantics { contentDescription = "${ui.transfer} Open Now Playing" }.testTag("remote-target")
                    .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    CompanionIcon(ui.targetIcon, tint = T.Muted)
                    Spacer(Modifier.width(10.dp))
                    Text(ui.transfer, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    TextButton(onClick = actions.cancel) { Text("Cancel") }
                    CompanionIcon("down", tint = T.Muted)
                }
            }
            Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
        }
    }
}

/** Remote playback shares the local sheet's hierarchy, with remote seek, volume and queue controls. */
@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun PhoneRemoteNowPlayingPanel(ui: RemotePlayerUi, actions: RemotePlayerActions, onCollapse: () -> Unit,
    artwork: (@Composable (Modifier) -> Unit)? = null,
    queue: com.ferrex.presentation.core.Queue? = null, onOpenQueue: (() -> Unit)? = null,
    watchParty: com.ferrex.android.core.remote.WatchParty? = null) {
    val playing = ui.playing
    val threshold = with(LocalDensity.current) { 72.dp.toPx() }
    val (offset, drag) = rememberVerticalDrag(threshold * 4) { moved, velocity ->
        if (moved > threshold || velocity > 900f) onCollapse()
    }
    CompanionTheme {
        // Cover the browser even below a short device list so taps stay in Now Playing.
        Surface(Modifier.fillMaxSize().offset { IntOffset(0, offset.coerceAtLeast(0f).roundToInt()) }
            .semantics { testTagsAsResourceId = BuildConfig.DEBUG }.testTag("remote-now-playing"), color = T.Canvas) {
            Box(Modifier.windowInsetsPadding(WindowInsets.safeDrawing), contentAlignment = Alignment.TopCenter) {
                PhoneNowPlayingLayout(
                    onCollapse = onCollapse,
                    headerDrag = drag,
                    destinations = {
                        if (playing?.controlOnly != true) watchParty?.let { WatchPartyEntry(it) }
                        if (playing?.controlOnly == true) Text("Playback stays on the current device.", color = T.Muted)
                        else PlaybackDestinations(ui.devices, if (playing != null) DeviceAction.Move else DeviceAction.Show,
                            actions.chooseDevice, notice = ui.transfer, onCancel = actions.cancel.takeIf { ui.transferring },
                            unavailable = if (!ui.connected) "Devices are unavailable. Check your connection." else null)
                    },
                ) {
                    if (playing == null) {
                        Text(if (ui.transferring) "Playback controls will appear here when the device is ready."
                            else if (ui.devices.any { it.enabled }) "Choose a device to see its playback controls."
                            else "Nothing is playing on another device.", color = T.Muted, fontSize = 15.sp)
                    } else {
                        Column(Modifier.fillMaxWidth()) {
                            NowPlayingIdentity(playing.title, playing.subtitle, "${playing.rendering.label()} on ${playing.device}",
                                playing.deviceIcon, artwork)
                            key(playing.device, playing.title) {
                                NowPlayingProgress(playing.positionUs?.div(1000), playing.durationUs?.div(1000),
                                    "Seek on ${playing.device}", !ui.transferring, Modifier.testTag("remote-seek")) {
                                    actions.seekTo(it * 1000)
                                }
                            }
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly,
                                verticalAlignment = Alignment.CenterVertically) {
                                NowPlayingSkip(-10, !ui.transferring && playing.positionUs != null,
                                    Modifier.testTag("remote-back")) { actions.skip(-10_000_000) }
                                NowPlayingToggle(playing.playing, !ui.transferring, Modifier.testTag("remote-toggle"), actions.toggle)
                                NowPlayingSkip(30, !ui.transferring && playing.positionUs != null,
                                    Modifier.testTag("remote-forward")) { actions.skip(30_000_000) }
                                val blockedChannel = queue?.facts?.source == com.ferrex.presentation.core.QueueSource.CHANNEL &&
                                    (queue.facts.currentKey == null || !queue.canNext)
                                if (playing.hasNext && !blockedChannel) CompanionIconButton("next", queue?.nextLabel ?: "Next",
                                    enabled = !ui.transferring, modifier = Modifier.size(48.dp), onClick = actions.next)
                            }
                            playing.volume?.let { RemoteVolume(it, playing.device, actions, !ui.transferring) }
                            if (queue != null && onOpenQueue != null) NowPlayingQueue(queue, onOpenQueue)
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun RemoteVolume(volume: Float, device: String, actions: RemotePlayerActions, enabled: Boolean) {
    var dragging by remember(device, enabled) { mutableStateOf<Float?>(null) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        CompanionIcon("volume", tint = T.Muted)
        Spacer(Modifier.width(8.dp))
        CompanionSlider(value = dragging ?: volume, onValueChange = { dragging = it }, enabled = enabled,
            onValueChangeFinished = { dragging?.let(actions.volume); dragging = null },
            modifier = Modifier.weight(1f).testTag("remote-volume").semantics { contentDescription = "Volume on $device" })
        Text("${((dragging ?: volume) * 100).roundToInt()}%", color = T.Muted, fontSize = 12.sp, modifier = Modifier.padding(start = 8.dp))
    }
}
