package com.ferrex.android.ui.companion

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.remote.RosterSnapshot
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.remote.core.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.withTimeoutOrNull

/** A pin belongs to one account, server boot and playback. A screen can
 * start a different room without inheriting a remote controller. */
internal data class PlaybackPin(
    val boot: Uuid,
    val player: DeviceKey,
    val source: PlaybackSourceId,
    val screen: DeviceKey,
)

internal fun RosterSnapshot.pinned(you: DeviceKey, pin: PlaybackPin?,
    choices: List<PlaybackChoice> = playbacks(you)): Device? {
    if (pin == null || pin.boot != bootId || pin.player != you) return null
    val choice = choices.firstOrNull { it.id == pin.source } ?: return null
    val exact = devices.firstOrNull { it.key == pin.screen && it.key in choice.devices && it.presence == Presence.ONLINE }
    return exact ?: devices.firstOrNull { it.key == choice.source }
}

/** During a decoder change a selected solo output may report an
 * empty frame. Retain only this account's exact rendering session. */
internal fun RosterSnapshot.reopening(you: DeviceKey, pin: PlaybackPin?,
    choices: List<PlaybackChoice> = playbacks(you)): Boolean =
    pin != null && pin.player == you && pin.boot == bootId && pin.source is PlaybackSourceId.Session &&
        devices.any { it.key == pin.screen && it.presence != Presence.OFFLINE } &&
        choices.none { it.id == pin.source || pin.screen in it.devices }

/** These paths deliberately don't start, stop or route playback. */
internal fun DeviceConnection.pick(you: DeviceKey, boot: Uuid,
    choice: PlaybackChoice, seat: DeviceKey = choice.source): Boolean {
    val latest = roster.value ?: return false
    if (this.you.value != you || latest.bootId != boot || seat.accountId != you.accountId ||
        party.state.value.run { joining || reconnecting || routing != null }) return false
    if (latest.playbacks(you).none { it.id == choice.id && seat in it.devices }) return false
    choosePlayback(PlaybackPin(boot, you, choice.id, seat))
    return true
}

internal fun DeviceConnection.resolve(you: DeviceKey, snapshot: RosterSnapshot, local: Boolean,
    choices: List<PlaybackChoice> = snapshot.playbacks(you),
    room: PartySnapshot? = party.state.value.current, session: Session? = state.value?.session,
    following: SessionId? = followed.value): Device? {
    if (snapshot.reopening(you, pin, choices)) return null
    val pinned = snapshot.pinned(you, pin, choices)
    if (pinned != null && (pinned.key != you || !local || pinned.routing?.group != null)) return pinned
    return snapshot.sourceDevice(you, room, local, session, activeMedia(), following)
        ?: if (!local && room == null) choices.firstOrNull()?.let { first ->
            snapshot.devices.firstOrNull { it.key == first.source }
        } else null
}

internal fun DeviceConnection.current(device: Device): Boolean {
    val you = this.you.value ?: return false
    val latest = roster.value ?: return false
    val target = resolve(you, latest, false) ?: return false
    if (target.key != device.key || target.presence != Presence.ONLINE) return false
    val group = device.routing?.group
    if (group != null) return target.routing?.group?.let {
        it.member == group.member && it.room == group.room && it.occurrence == group.occurrence &&
            it.transport?.revision == group.transport?.revision
    } == true
    val session = device.state.session ?: return false
    return target.routing?.group == null && target.state.session?.let {
        it.id == session.id && it.ownerRev == session.ownerRev && it.item == session.item
    } == true
}

@Composable
internal fun ObservePlaybackSelection(connection: DeviceConnection, you: DeviceKey?,
    snapshot: RosterSnapshot?, choices: List<PlaybackChoice>) {
    val pin = connection.pin
    val reopening = snapshot != null && you != null && snapshot.reopening(you, pin, choices)
    val missing = snapshot != null && you != null && pin != null && snapshot.pinned(you, pin, choices) == null
    LaunchedEffect(connection, you, snapshot?.bootId, missing, reopening, pin) {
        if (!missing || pin == null || you == null) return@LaunchedEffect
        if (reopening) kotlinx.coroutines.delay(4_000)
        if (connection.roster.value?.pinned(you, pin) == null) connection.expire(pin)
    }
    LaunchedEffect(connection, you, snapshot?.bootId) {
        if (you == null) return@LaunchedEffect
        val boot = snapshot?.bootId ?: return@LaunchedEffect
        connection.party.routedDevice.collectLatest { (key, room) ->
            if (key.accountId != you.accountId) return@collectLatest
            val original = connection.selectionVersion
            // The hub can acknowledge Move before the destination joins the roster.
            val latest = withTimeoutOrNull(4_000) {
                connection.roster.first { it?.bootId == boot && it.devices.any { d ->
                    d.key == key && d.presence == Presence.ONLINE &&
                        d.routing?.group?.let { group -> room == null || group.room == room } == true
                } == true }
            } ?: return@collectLatest
            val choice = latest.playbacks(you).firstOrNull { key in it.devices } ?: return@collectLatest
            if (connection.selectionVersion == original) connection.pick(you, latest.bootId, choice, key)
        }
    }
}

@Composable
internal fun PlaybackPicker(
    runtime: DeviceConnection, me: DeviceKey, roster: RosterSnapshot,
    choices: List<PlaybackChoice>, selected: Device?, enabled: Boolean,
    compact: Boolean = false, tv: Boolean = false, current: () -> Boolean = { true },
    changed: () -> Unit = {},
) {
    if (choices.size < 2) return
    val selectedChoice = choices.firstOrNull { selected != null && selected.key in it.devices }
    var expanded by remember(runtime, me, roster.bootId) { mutableStateOf(false) }
    val label = selectedChoice?.name ?: "Choose playback"
    fun pick(item: PlaybackChoice) {
        expanded = false
        if (enabled && current() && runtime.pick(me, roster.bootId, item)) changed()
    }
    if (tv) {
        androidx.activity.compose.BackHandler(enabled = expanded) { expanded = false }
        // The existing TV dialog already owns a scrolling focus container.
        // Keep the choices in that container for D-pad and Back.
        Column(Modifier.fillMaxWidth()) {
            DeviceButton(label, if (expanded) "up" else "down",
                Modifier.testTag("remote-switch").semantics { contentDescription = "Switch playback, $label" },
                tv = true) { expanded = !expanded && enabled }
            if (expanded && enabled) for (item in choices) {
                DeviceButton(item.name, if (item.id == selectedChoice?.id) "check" else "devices",
                    Modifier.testTag("playback-source:${item.source.clientDeviceId}"), tv = true) { pick(item) }
            }
        }
    } else Box {
        if (compact) {
            CompanionIconButton("down", "Switch playback, $label", enabled = enabled,
                modifier = Modifier.size(48.dp).testTag("remote-bar-switch")) { expanded = true }
        } else {
            TextButton(enabled = enabled, onClick = { expanded = true },
                modifier = Modifier.testTag("remote-switch").semantics { contentDescription = "Switch playback, $label" }) {
                Text(label, Modifier.weight(1f, fill = false), color = T.Teal, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.width(6.dp))
                CompanionIcon("down", tint = T.Teal)
            }
        }
        DropdownMenu(expanded = expanded && enabled, onDismissRequest = { expanded = false },
            containerColor = T.Drawer, modifier = Modifier.widthIn(min = 212.dp, max = 332.dp)) {
            choices.forEach { item ->
                val chosen = item.id == selectedChoice?.id
                val screen = roster.devices.firstOrNull { it.key == item.source }
                val session = screen?.state?.session
                val detail = screen?.routing?.group?.let { it.title ?: "Playback group" }
                    ?: session?.takeUnless { it.controlOnly }?.let { it.channel?.title ?: runtime.title(it.item) }
                DropdownMenuItem(
                    modifier = Modifier.testTag("playback-source:${item.source.clientDeviceId}")
                        .semantics { this.selected = chosen },
                    leadingIcon = { CompanionIcon(if (chosen) "check" else "devices", tint = T.Teal) },
                    text = {
                        Column {
                            Text(if (me in item.devices) "This device · ${item.name}" else item.name,
                                maxLines = 2, overflow = TextOverflow.Ellipsis, color = T.Text)
                            if (detail != null) Text(detail, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                color = T.Muted, style = MaterialTheme.typography.bodySmall)
                        }
                    }, onClick = { pick(item) })
            }
        }
    }
}
