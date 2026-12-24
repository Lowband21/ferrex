package com.ferrex.android.ui.companion

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.remote.*
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.Presence
import com.ferrex.remote.core.Rendering
import com.ferrex.remote.core.Role as PlaybackRole
import com.ferrex.remote.core.Session

internal data class RemoteDeviceUi(
    val key: DeviceKey,
    val name: String,
    val icon: String,
    val status: String,
    val enabled: Boolean,
    val offline: Boolean,
)

internal fun Rendering.label() = when (this) {
    Rendering.PLAYING -> "Playing"
    Rendering.PAUSED -> "Paused"
    Rendering.LOADING -> "Loading"
    Rendering.BUFFERING -> "Buffering"
}

/** The local player can be showing a different session from the one followed by the mini-player. */
internal fun RosterSnapshot.localMoveSource(you: DeviceKey?, local: Session?, mediaId: String?): Session? {
    if (local == null || local.item.id != mediaId || local.role != PlaybackRole.LEADER || local.channel != null) return null
    val owner = followedLeader(local.id) ?: return null
    val reported = owner.state.session ?: return null
    return local.takeIf {
        owner.key == you && owner.presence == Presence.ONLINE && local.rendering != Rendering.LOADING &&
            reported.rendering != Rendering.LOADING &&
            reported.item == local.item && reported.ownerRev == local.ownerRev
    }
}

/** A fresh Play on request has no existing playback to group or move. */
internal fun RosterSnapshot.playDestinations(
    you: DeviceKey?, kind: Kind, title: (Item) -> String?,
): List<RemoteDeviceUi> = devices.sortedForChooser(you).map { device ->
    val session = device.state.session
    val self = device.key == you
    val offline = device.presence == Presence.OFFLINE
    val enabled = device.eligibleFor(kind)
    val status = when {
        offline -> offlineStatus(device.lastSeenUnixMs)
        device.presence == Presence.RECONNECTING -> "Reconnecting…"
        device.routing?.group != null -> "Watching together"
        session?.controlOnly == true -> session.rendering.label()
        !device.state.acceptsRemoteStart && device.platform == "ios" -> "Join from this device"
        !device.state.acceptsRemoteStart -> "Open Ferrex to enable playback"
        !device.eligibleFor(kind) -> "Can't play ${kind.name.lowercase()}"
        session != null -> listOfNotNull(session.rendering.label(), title(session.item)?.takeIf { it.isNotBlank() })
            .joinToString(" · ")
        else -> "Ready"
    }
    val type = if (self) device.shownName else platformLabel(device.platform)
    RemoteDeviceUi(device.key, if (self) "This phone" else device.shownName, deviceIcon(device.platform),
        "$type · $status", enabled, offline)
}

internal fun offlineStatus(lastSeen: ULong?): String {
    val days = lastSeen?.let { (System.currentTimeMillis() - it.toLong()).coerceAtLeast(0) / 86_400_000L }
    return if (days != null && days > 0) "Offline · last seen $days d ago" else "Offline"
}

/** A row in a newly expanded group may be composed during a later measure pass. */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
internal fun Modifier.revealWhenPlaced(): Modifier {
    val requester = remember { BringIntoViewRequester() }
    var placed by remember { mutableStateOf(false) }
    LaunchedEffect(placed) { if (placed) requester.bringIntoView() }
    return bringIntoViewRequester(requester).onPlaced { placed = true }
}

@Composable
private fun DeviceHint(message: String) {
    Text(message, color = T.Muted, fontSize = 14.sp, lineHeight = 20.sp,
        modifier = Modifier.fillMaxWidth().background(T.Drawer, RoundedCornerShape(14.dp)).padding(16.dp))
}

@Composable
internal fun PlayDestinationList(devices: List<RemoteDeviceUi>, onChoose: (RemoteDeviceUi) -> Unit) {
    var offlineExpanded by remember { mutableStateOf(false) }
    val (offline, online) = devices.partition { it.offline }
    if (online.isNotEmpty()) PlayDestinations(online, onChoose)
    else DeviceHint("Open Ferrex on another device to play there.")
    if (offline.isNotEmpty()) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(8.dp))
            .clickable(role = Role.Button, onClick = { offlineExpanded = !offlineExpanded })
            .semantics { stateDescription = if (offlineExpanded) "Expanded" else "Collapsed" }
            .padding(horizontal = 4.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("Offline devices (${offline.size})", modifier = Modifier.weight(1f), color = T.Muted,
                fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium)
            CompanionIcon(if (offlineExpanded) "up" else "down", tint = T.Muted)
        }
        if (offlineExpanded) {
            // When the disclosure is at the foot of the viewport, show the first result too.
            PlayDestinations(offline, onChoose, firstRow = Modifier.revealWhenPlaced())
        }
    }
}

@Composable
private fun PlayDestinations(devices: List<RemoteDeviceUi>,
    onChoose: (RemoteDeviceUi) -> Unit, firstRow: Modifier = Modifier) {
    BoxWithConstraints(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(T.Drawer)) {
        val compact = maxWidth < 270.dp || LocalDensity.current.fontScale > 1.3f
        Column {
            devices.forEachIndexed { index, device ->
                key(device.key) {
                    if (index != 0) HorizontalDivider(Modifier.padding(start = 50.dp), color = T.Muted.copy(alpha = .13f))
                    PlayDestinationRow(device, compact, if (index == 0) firstRow else Modifier) { onChoose(device) }
                }
            }
        }
    }
}

@Composable
private fun PlayDestinationRow(device: RemoteDeviceUi, compact: Boolean,
    modifier: Modifier, onClick: () -> Unit) {
    val enabled = device.enabled
    val name = device.name
    val label = "Play on $name"
    // A single action for the entire row, including its visual affordance.
    Row(modifier.fillMaxWidth().heightIn(min = 68.dp).testTag("remote-device:${device.key.clientDeviceId}")
        .then(if (enabled) Modifier.clickable(role = Role.Button, onClickLabel = label, onClick = onClick)
            else Modifier.semantics(mergeDescendants = true) { disabled() })
        .padding(horizontal = 14.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        CompanionIcon(device.icon, Modifier.size(24.dp), tint = if (enabled) T.Teal else T.Muted)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(name, fontSize = 15.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold,
                color = if (enabled) T.Text else T.Muted, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(device.status, color = T.Muted, fontSize = 13.sp, lineHeight = 18.sp,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        if (enabled) {
            val tint = T.Teal
            if (compact) {
                CompanionIcon("play", tint = tint)
            } else {
                Text("Play here", color = tint, fontWeight = FontWeight.SemiBold, fontSize = 13.sp, lineHeight = 18.sp,
                    modifier = Modifier.clearAndSetSemantics {}.background(T.DetailsAction, RoundedCornerShape(10.dp))
                        .padding(horizontal = 10.dp, vertical = 8.dp))
            }
        }
    }
}
